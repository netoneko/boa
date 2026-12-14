//! The [Wasm JavaScript API][spec] for Boa, backed by [wasmtime].
//!
//! AI-generated (Claude Opus 5.5, Anthropic), for boa-dev/boa#4379.
//!
//! [`register`] defines the `WebAssembly` namespace in a context's realm: `validate`, `compile`,
//! `instantiate`, and the `Module`, `Instance`, `Memory`, `Table` and `Global` classes with the
//! `CompileError`, `LinkError` and `RuntimeError` error classes. 64-bit memories and tables
//! (memory64) are supported: their sizes and indices are `BigInt`s, as are `i64` values.
//!
//! A memory's `buffer` is an `ArrayBuffer` over wasmtime's linear memory itself
//! ([`JsArrayBuffer::from_external`](boa_engine::object::builtins::JsArrayBuffer::from_external)),
//! so writes on either side are seen by the other without copying. It is detached when the memory
//! grows or moves, at the next crossing from Wasm to JavaScript.
//!
//! Not implemented: `compileStreaming`/`instantiateStreaming`, exception handling (`Tag`,
//! `Exception`), shared memories, and `v128` at the boundary. `Table` and `Global` objects for
//! the same table or global reached through two exports are two objects.
//!
//! [spec]: https://webassembly.github.io/spec/js-api/

#![allow(clippy::module_name_repetitions)]

mod objects;
mod store;

#[cfg(test)]
mod tests;

use boa_engine::{
    Context, JsArgs, JsNativeError, JsObject, JsResult, JsValue, NativeFunction, Source, js_string,
    object::{FunctionObjectBuilder, ObjectInitializer, builtins::JsPromise},
    property::{Attribute, PropertyDescriptor},
};
use objects::{WasmModule, buffer_source, compile, instantiate};
use store::{Protos, Shared, Wasm};

pub use wasmtime::{Config, Engine};

/// The wasmtime configuration [`register`] uses: the proposals the JavaScript API exposes, with
/// memory64 on.
#[must_use]
pub fn default_config() -> Config {
    let mut c = Config::new();
    c.wasm_memory64(true)
        .wasm_multi_memory(true)
        .wasm_reference_types(true);
    c
}

/// Defines the `WebAssembly` namespace in `context`'s realm, on an engine made from
/// [`default_config`].
///
/// # Errors
///
/// Fails if wasmtime cannot make an engine on this machine or a property cannot be defined.
pub fn register(context: &mut Context) -> JsResult<()> {
    let engine = Engine::new(&default_config())
        .map_err(|e| JsNativeError::error().with_message(format!("wasmtime: {e:#}")))?;
    register_with_engine(engine, context)
}

type Method = fn(&JsValue, &[JsValue], &Shared, &mut Context) -> JsResult<JsValue>;

fn native(f: Method, wasm: &Shared) -> NativeFunction {
    NativeFunction::from_copy_closure_with_captures(f, wasm.clone())
}

fn function(name: &str, len: usize, f: Method, wasm: &Shared, context: &mut Context) -> JsObject {
    FunctionObjectBuilder::new(context.realm(), native(f, wasm))
        .name(js_string!(name))
        .length(len)
        .build()
        .into()
}

/// A class: `ctor` as its constructor, a prototype with `methods` and `getters` (name, getter,
/// optional setter).
fn class(
    name: &str,
    ctor: Method,
    methods: &[(&str, usize, Method)],
    getters: &[(&str, Method, Option<Method>)],
    wasm: &Shared,
    context: &mut Context,
) -> JsResult<(JsObject, JsObject)> {
    let fns: Vec<_> = getters
        .iter()
        .map(|(n, g, s)| {
            let g = FunctionObjectBuilder::new(context.realm(), native(*g, wasm))
                .name(js_string!(format!("get {n}")))
                .build();
            let s = s.map(|s| {
                FunctionObjectBuilder::new(context.realm(), native(s, wasm))
                    .name(js_string!(format!("set {n}")))
                    .length(1)
                    .build()
            });
            (*n, g, s)
        })
        .collect();
    let mut proto = ObjectInitializer::new(context);
    for (n, len, m) in methods {
        proto.function(native(*m, wasm), js_string!(*n), *len);
    }
    for (n, g, s) in fns {
        proto.accessor(
            js_string!(n),
            Some(g),
            s,
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        );
    }
    proto.property(
        boa_engine::JsSymbol::to_string_tag(),
        js_string!(format!("WebAssembly.{name}")),
        Attribute::CONFIGURABLE,
    );
    let proto = proto.build();
    let ctor: JsObject = FunctionObjectBuilder::new(context.realm(), native(ctor, wasm))
        .name(js_string!(name))
        .length(1)
        .constructor(true)
        .build()
        .into();
    ctor.define_property_or_throw(
        js_string!("prototype"),
        PropertyDescriptor::builder()
            .value(proto.clone())
            .writable(false)
            .enumerable(false)
            .configurable(false),
        context,
    )?;
    proto.define_property_or_throw(
        js_string!("constructor"),
        PropertyDescriptor::builder()
            .value(ctor.clone())
            .writable(true)
            .enumerable(false)
            .configurable(true),
        context,
    )?;
    Ok((ctor, proto))
}

/// The three error classes, as `Error` subclasses.
const ERRORS: &str = r"(() => {
  const make = (name) => {
    const C = class extends Error {};
    Object.defineProperty(C, 'name', { value: name });
    Object.defineProperty(C.prototype, 'name', { value: name, writable: true, configurable: true });
    return C;
  };
  return [make('CompileError'), make('LinkError'), make('RuntimeError')];
})()";

/// [`register`], on a given wasmtime engine (for another [`Config`], such as Pulley's).
///
/// # Errors
///
/// Fails if a property cannot be defined.
///
/// # Panics
///
/// Panics if Boa cannot evaluate the error classes' definition, which is a bug.
pub fn register_with_engine(engine: Engine, context: &mut Context) -> JsResult<()> {
    let wasm = Shared(Wasm::new(engine));

    let errors = context.eval(Source::from_bytes(ERRORS))?;
    let errors = errors.as_object().expect("an array");
    let error = |i: usize, context: &mut Context| -> JsResult<JsObject> {
        Ok(errors.get(i, context)?.as_object().expect("a class"))
    };
    let (compile_error, link_error, runtime_error) =
        (error(0, context)?, error(1, context)?, error(2, context)?);

    let (module, module_proto) = module_class(&wasm, context)?;
    let (instance, instance_proto) = class(
        "Instance",
        objects::instance_ctor,
        &[],
        &[("exports", objects::instance_exports, None)],
        &wasm,
        context,
    )?;
    let (memory, memory_proto) = class(
        "Memory",
        objects::memory_ctor,
        &[("grow", 1, objects::memory_grow)],
        &[("buffer", objects::memory_buffer, None)],
        &wasm,
        context,
    )?;
    let (table, table_proto) = class(
        "Table",
        objects::table_ctor,
        &[
            ("get", 1, objects::table_get),
            ("set", 1, objects::table_set),
            ("grow", 1, objects::table_grow),
        ],
        &[("length", objects::table_length, None)],
        &wasm,
        context,
    )?;
    let (global, global_proto) = class(
        "Global",
        objects::global_ctor,
        &[("valueOf", 0, objects::global_value)],
        &[(
            "value",
            objects::global_value,
            Some(objects::global_set_value),
        )],
        &wasm,
        context,
    )?;
    wasm.protos
        .set(Protos {
            module: module_proto,
            instance: instance_proto,
            memory: memory_proto,
            table: table_proto,
            global: global_proto,
            compile_error: compile_error.clone(),
            link_error: link_error.clone(),
            runtime_error: runtime_error.clone(),
        })
        .expect("set once");

    let ns = namespace(
        &wasm,
        [
            ("Module", module),
            ("Instance", instance),
            ("Memory", memory),
            ("Table", table),
            ("Global", global),
            ("CompileError", compile_error),
            ("LinkError", link_error),
            ("RuntimeError", runtime_error),
        ],
        context,
    );
    context.register_global_property(
        js_string!("WebAssembly"),
        ns,
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    )?;
    Ok(())
}

/// `WebAssembly.Module`, with its static `exports`, `imports` and `customSections`.
fn module_class(wasm: &Shared, context: &mut Context) -> JsResult<(JsObject, JsObject)> {
    let (module, proto) = class("Module", objects::module_ctor, &[], &[], wasm, context)?;
    let statics: [(&str, usize, Method); 3] = [
        ("exports", 1, objects::module_exports),
        ("imports", 1, objects::module_imports),
        ("customSections", 2, objects::module_custom_sections),
    ];
    for (n, len, f) in statics {
        let f = function(n, len, f, wasm, context);
        module.define_property_or_throw(
            js_string!(n),
            PropertyDescriptor::builder()
                .value(f)
                .writable(true)
                .enumerable(true)
                .configurable(true),
            context,
        )?;
    }
    Ok((module, proto))
}

/// The `WebAssembly` object: the three functions and `classes`.
fn namespace(wasm: &Shared, classes: [(&str, JsObject); 8], context: &mut Context) -> JsObject {
    let mut ns = ObjectInitializer::new(context);
    ns.function(native(validate, wasm), js_string!("validate"), 1)
        .function(native(compile_fn, wasm), js_string!("compile"), 1)
        .function(native(instantiate_fn, wasm), js_string!("instantiate"), 1);
    for (n, v) in classes {
        ns.property(
            js_string!(n),
            v,
            Attribute::WRITABLE | Attribute::CONFIGURABLE,
        );
    }
    ns.property(
        boa_engine::JsSymbol::to_string_tag(),
        js_string!("WebAssembly"),
        Attribute::CONFIGURABLE,
    );
    ns.build()
}

fn validate(
    _: &JsValue,
    args: &[JsValue],
    wasm: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let bytes = buffer_source(args.get_or_undefined(0), context)?;
    Ok(wasmtime::Module::validate(&wasm.engine, &bytes)
        .is_ok()
        .into())
}

fn compile_fn(
    _: &JsValue,
    args: &[JsValue],
    wasm: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let r =
        buffer_source(args.get_or_undefined(0), context).and_then(|b| compile(wasm, b, context));
    Ok(JsPromise::from_result(r, context)?.into())
}

/// `instantiate(bytes, imports)` resolves to `{ module, instance }`; `instantiate(module, imports)`
/// to the instance.
fn instantiate_fn(
    _: &JsValue,
    args: &[JsValue],
    wasm: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let source = args.get_or_undefined(0);
    let imports = args.get_or_undefined(1);
    let r = (|| -> JsResult<JsValue> {
        if let Some(m) = source
            .as_object()
            .and_then(|o| o.downcast_ref::<WasmModule>().map(|m| m.module.clone()))
        {
            return Ok(instantiate(wasm, &m, imports, context)?.into());
        }
        let bytes = buffer_source(source, context)?;
        let module = compile(wasm, bytes, context)?;
        let m = module
            .downcast_ref::<WasmModule>()
            .expect("a module")
            .module
            .clone();
        let instance = instantiate(wasm, &m, imports, context)?;
        let out = JsObject::with_object_proto(context.intrinsics());
        out.create_data_property_or_throw(js_string!("module"), module, context)?;
        out.create_data_property_or_throw(js_string!("instance"), instance, context)?;
        Ok(out.into())
    })();
    Ok(JsPromise::from_result(r, context)?.into())
}
