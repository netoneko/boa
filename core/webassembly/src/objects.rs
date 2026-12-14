//! The classes of the `WebAssembly` namespace: `Module`, `Instance`, `Memory`, `Table`, `Global`.
//!
//! AI-generated (Claude Opus 5.5, Anthropic).

use std::rc::Rc;

use boa_engine::{
    Context, JsArgs, JsBigInt, JsData, JsNativeError, JsObject, JsResult, JsString, JsValue,
    js_string,
    object::{IntegrityLevel, builtins::JsArray, builtins::JsArrayBuffer},
};
use boa_gc::{Finalize, Trace};
use wasmtime::{
    Extern, ExternType, Global, GlobalType, Memory, MemoryType, Module, Mutability, RefType, Table,
    TableType, Val, ValType,
};

use crate::store::{
    Shared, Wasm, default_val, func_to_js, js_to_func, make_error, to_js, to_ref, to_wasm,
};

/// A compiled module, with its bytes for `customSections`.
#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct WasmModule {
    #[unsafe_ignore_trace]
    pub(crate) module: Module,
    #[unsafe_ignore_trace]
    pub(crate) bytes: Rc<[u8]>,
}

#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct WasmInstance {
    pub(crate) exports: JsObject,
}

#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct WasmMemory {
    pub(crate) wasm: Shared,
    #[unsafe_ignore_trace]
    pub(crate) memory: Memory,
}

#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct WasmTable {
    pub(crate) wasm: Shared,
    #[unsafe_ignore_trace]
    pub(crate) table: Table,
}

#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct WasmGlobal {
    pub(crate) wasm: Shared,
    #[unsafe_ignore_trace]
    pub(crate) global: Global,
}

fn this_data<T: boa_engine::NativeObject + Clone>(this: &JsValue, what: &str) -> JsResult<T> {
    this.as_object()
        .and_then(|o| o.downcast_ref::<T>().map(|d| d.clone()))
        .ok_or_else(|| {
            JsNativeError::typ()
                .with_message(format!("not a WebAssembly.{what}"))
                .into()
        })
}

/// The bytes of a `BufferSource` argument, copied.
pub(crate) fn buffer_source(v: &JsValue, context: &mut Context) -> JsResult<Vec<u8>> {
    use boa_engine::object::builtins::{JsDataView, JsTypedArray};
    use boa_engine::value::TryFromJs;
    let (buffer, range) = if let Ok(b) = JsArrayBuffer::try_from_js(v, context) {
        (b, None)
    } else if let Ok(t) = JsTypedArray::try_from_js(v, context) {
        let obj = t
            .buffer(context)?
            .as_object()
            .ok_or_else(|| JsNativeError::typ().with_message("no buffer"))?;
        let offset = t.byte_offset(context)?;
        (
            JsArrayBuffer::from_object(obj)?,
            Some(offset..offset + t.byte_length(context)?),
        )
    } else if let Ok(d) = JsDataView::try_from_js(v, context) {
        let obj = d
            .buffer(context)?
            .as_object()
            .ok_or_else(|| JsNativeError::typ().with_message("no buffer"))?;
        let offset = usize::try_from(d.byte_offset(context)?).unwrap_or(usize::MAX);
        let len = usize::try_from(d.byte_length(context)?).unwrap_or(usize::MAX);
        (
            JsArrayBuffer::from_object(obj)?,
            Some(offset..offset.saturating_add(len)),
        )
    } else {
        return Err(JsNativeError::typ()
            .with_message("expected an ArrayBuffer, a TypedArray or a DataView")
            .into());
    };
    let data = buffer
        .data()
        .ok_or_else(|| JsNativeError::typ().with_message("the buffer is detached"))?;
    let bytes = match range {
        Some(r) => data
            .get(r)
            .ok_or_else(|| JsNativeError::range().with_message("view out of range"))?,
        None => &data[..],
    };
    Ok(bytes.to_vec())
}

/// Compiles `bytes`, throwing a `CompileError`.
pub(crate) fn compile(
    wasm: &Rc<Wasm>,
    bytes: Vec<u8>,
    context: &mut Context,
) -> JsResult<JsObject> {
    let module = Module::new(&wasm.engine, &bytes)
        .map_err(|e| make_error(&wasm.protos().compile_error, &format!("{e:#}"), context))?;
    Ok(JsObject::from_proto_and_data(
        Some(wasm.protos().module.clone()),
        WasmModule {
            module,
            bytes: bytes.into(),
        },
    )
    .upcast())
}

// ---- Module ----

pub(crate) fn module_ctor(
    _: &JsValue,
    args: &[JsValue],
    wasm: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let bytes = buffer_source(args.get_or_undefined(0), context)?;
    Ok(compile(wasm, bytes, context)?.into())
}

fn module_arg(v: &JsValue) -> JsResult<WasmModule> {
    this_data::<WasmModule>(v, "Module")
}

fn kind(ty: &ExternType) -> JsString {
    match ty {
        ExternType::Func(_) => js_string!("function"),
        ExternType::Memory(_) => js_string!("memory"),
        ExternType::Table(_) => js_string!("table"),
        ExternType::Global(_) => js_string!("global"),
        ExternType::Tag(_) => js_string!("tag"),
    }
}

fn record(pairs: &[(&str, JsValue)], context: &mut Context) -> JsResult<JsValue> {
    let o = JsObject::with_object_proto(context.intrinsics());
    for (k, v) in pairs {
        o.create_data_property_or_throw(js_string!(*k), v.clone(), context)?;
    }
    Ok(o.into())
}

pub(crate) fn module_exports(
    _: &JsValue,
    args: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let m = module_arg(args.get_or_undefined(0))?;
    let mut out = Vec::new();
    for e in m.module.exports() {
        out.push(record(
            &[
                ("name", js_string!(e.name()).into()),
                ("kind", kind(&e.ty()).into()),
            ],
            context,
        )?);
    }
    Ok(JsArray::from_iter(out, context).into())
}

pub(crate) fn module_imports(
    _: &JsValue,
    args: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let m = module_arg(args.get_or_undefined(0))?;
    let mut out = Vec::new();
    for i in m.module.imports() {
        out.push(record(
            &[
                ("module", js_string!(i.module()).into()),
                ("name", js_string!(i.name()).into()),
                ("kind", kind(&i.ty()).into()),
            ],
            context,
        )?);
    }
    Ok(JsArray::from_iter(out, context).into())
}

pub(crate) fn module_custom_sections(
    _: &JsValue,
    args: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let m = module_arg(args.get_or_undefined(0))?;
    let name = args
        .get_or_undefined(1)
        .to_string(context)?
        .to_std_string_lossy();
    let mut out = Vec::new();
    for payload in wasmparser::Parser::new(0).parse_all(&m.bytes) {
        if let Ok(wasmparser::Payload::CustomSection(s)) = payload
            && s.name() == name
        {
            let block = boa_engine::object::builtins::AlignedVec::from_slice(64, s.data());
            out.push(JsArrayBuffer::from_byte_block(block, context)?.into());
        }
    }
    Ok(JsArray::from_iter(out, context).into())
}

// ---- Instance ----

pub(crate) fn instance_ctor(
    _: &JsValue,
    args: &[JsValue],
    wasm: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let m = module_arg(args.get_or_undefined(0))?;
    Ok(instantiate(wasm, &m.module, args.get_or_undefined(1), context)?.into())
}

/// Instantiates `module` with `imports` (`WebAssembly.Instance`'s steps).
pub(crate) fn instantiate(
    wasm: &Rc<Wasm>,
    module: &Module,
    imports: &JsValue,
    context: &mut Context,
) -> JsResult<JsObject> {
    let link_error = wasm.protos().link_error.clone();
    let import_types: Vec<_> = module
        .imports()
        .map(|i| (i.module().to_owned(), i.name().to_owned(), i.ty()))
        .collect();
    if !import_types.is_empty() && !imports.is_object() {
        return Err(JsNativeError::typ()
            .with_message("this module needs an import object")
            .into());
    }
    let mut externs = Vec::with_capacity(import_types.len());
    for (module_name, name, ty) in import_types {
        let ns = imports
            .as_object()
            .expect("checked")
            .get(js_string!(module_name.as_str()), context)?;
        let Some(ns) = ns.as_object() else {
            return Err(JsNativeError::typ()
                .with_message(format!("import module `{module_name}` is not an object"))
                .into());
        };
        let v = ns.get(js_string!(name.as_str()), context)?;
        let what = format!("import `{module_name}`.`{name}`");
        let e = link_import(wasm, &ty, &v, context)?
            .ok_or_else(|| link_failure(&ty, &what, &link_error, context))?;
        externs.push(e);
    }
    let instance = wasm
        .enter(context, |cx| wasmtime::Instance::new(cx, module, &externs))
        .map_err(|e| wasm.error(&e, &link_error, context))?;

    let exports = exports_object(wasm, &instance, context)?;
    exports.set_integrity_level(IntegrityLevel::Frozen, context)?;
    Ok(JsObject::from_proto_and_data(
        Some(wasm.protos().instance.clone()),
        WasmInstance { exports },
    )
    .upcast())
}

/// The `Extern` to link for one import, or `None` if `v` is the wrong kind of value.
fn link_import(
    wasm: &Rc<Wasm>,
    ty: &ExternType,
    v: &JsValue,
    context: &mut Context,
) -> JsResult<Option<Extern>> {
    let o = v.as_object();
    Ok(match ty {
        ExternType::Func(ft) => o
            .filter(JsObject::is_callable)
            .map(|f| js_to_func(wasm, &f, ft).into()),
        ExternType::Memory(_) => o
            .and_then(|o| o.downcast_ref::<WasmMemory>().map(|m| m.memory))
            .map(Into::into),
        ExternType::Table(_) => o
            .and_then(|o| o.downcast_ref::<WasmTable>().map(|t| t.table))
            .map(Into::into),
        ExternType::Global(gt) => {
            if let Some(g) = o.and_then(|o| o.downcast_ref::<WasmGlobal>().map(|g| g.global)) {
                Some(g.into())
            } else if gt.mutability() == Mutability::Const && (v.is_number() || v.is_bigint()) {
                let val = to_wasm(wasm, v, gt.content(), context)?;
                let g = Global::new(wasm.cx(), gt.clone(), val)
                    .map_err(|e| JsNativeError::typ().with_message(format!("{e:#}")))?;
                Some(g.into())
            } else {
                None
            }
        }
        ExternType::Tag(_) => None,
    })
}

/// The `LinkError` for an import whose value is not of the kind `ty` needs.
fn link_failure(
    ty: &ExternType,
    what: &str,
    link_error: &JsObject,
    context: &mut Context,
) -> boa_engine::JsError {
    let need = match ty {
        ExternType::Func(_) => "must be callable",
        ExternType::Memory(_) => "must be a WebAssembly.Memory",
        ExternType::Table(_) => "must be a WebAssembly.Table",
        ExternType::Global(_) => "must be a WebAssembly.Global or a number",
        ExternType::Tag(_) => "is a tag, which is not supported",
    };
    make_error(link_error, &format!("{what} {need}"), context)
}

/// An instance's `exports`: a null-prototype object of its exports, not yet frozen.
fn exports_object(
    wasm: &Rc<Wasm>,
    instance: &wasmtime::Instance,
    context: &mut Context,
) -> JsResult<JsObject> {
    let exports = JsObject::with_null_proto();
    let list: Vec<_> = instance
        .exports(wasm.cx())
        .map(|e| (e.name().to_owned(), e.into_extern()))
        .collect();
    for (name, e) in list {
        let v: JsValue = match e {
            Extern::Func(f) => func_to_js(wasm, f, context).into(),
            Extern::Memory(m) => memory_object(wasm, m).into(),
            Extern::Table(t) => JsObject::from_proto_and_data(
                Some(wasm.protos().table.clone()),
                WasmTable {
                    wasm: Shared(wasm.clone()),
                    table: t,
                },
            )
            .upcast()
            .into(),
            Extern::Global(g) => JsObject::from_proto_and_data(
                Some(wasm.protos().global.clone()),
                WasmGlobal {
                    wasm: Shared(wasm.clone()),
                    global: g,
                },
            )
            .upcast()
            .into(),
            _ => JsValue::undefined(),
        };
        exports.create_data_property_or_throw(js_string!(name.as_str()), v, context)?;
    }
    Ok(exports)
}

pub(crate) fn instance_exports(
    this: &JsValue,
    _: &[JsValue],
    _: &Shared,
    _: &mut Context,
) -> JsResult<JsValue> {
    Ok(this_data::<WasmInstance>(this, "Instance")?
        .exports
        .clone()
        .into())
}

// ---- descriptors ----

/// A size or index: a `BigInt` for 64-bit memories and tables, a number otherwise.
fn address(v: &JsValue, is64: bool, context: &mut Context) -> JsResult<u64> {
    if is64 && v.is_bigint() {
        let b = v.to_big_uint64(context)?;
        Ok(b)
    } else {
        v.to_index(context)
    }
}

fn address_value(n: u64, is64: bool) -> JsValue {
    if is64 {
        JsBigInt::from(i64::try_from(n).unwrap_or(i64::MAX)).into()
    } else {
        n.into()
    }
}

/// Reads `initial`/`minimum`, `maximum` and `address`/`index` from a memory or table descriptor.
fn limits(desc: &JsValue, context: &mut Context) -> JsResult<(u64, Option<u64>, bool)> {
    let Some(d) = desc.as_object() else {
        return Err(JsNativeError::typ()
            .with_message("the descriptor must be an object")
            .into());
    };
    let mut at = d.get(js_string!("address"), context)?;
    if at.is_undefined() {
        at = d.get(js_string!("index"), context)?;
    }
    let is64 = !at.is_undefined() && at.to_string(context)?.to_std_string_lossy() == "i64";
    let mut initial = d.get(js_string!("initial"), context)?;
    if initial.is_undefined() {
        initial = d.get(js_string!("minimum"), context)?;
    }
    if initial.is_undefined() {
        return Err(JsNativeError::typ()
            .with_message("the descriptor needs `initial`")
            .into());
    }
    let initial = address(&initial, is64, context)?;
    let max = d.get(js_string!("maximum"), context)?;
    let max = if max.is_undefined() {
        None
    } else {
        Some(address(&max, is64, context)?)
    };
    if max.is_some_and(|m| m < initial) {
        return Err(JsNativeError::range()
            .with_message("`maximum` is below `initial`")
            .into());
    }
    Ok((initial, max, is64))
}

fn val_type(name: &str) -> Option<ValType> {
    Some(match name {
        "i32" => ValType::I32,
        "i64" => ValType::I64,
        "f32" => ValType::F32,
        "f64" => ValType::F64,
        "anyfunc" | "funcref" => ValType::Ref(RefType::FUNCREF),
        "externref" => ValType::Ref(RefType::EXTERNREF),
        _ => return None,
    })
}

// ---- Memory ----

pub(crate) fn memory_object(wasm: &Rc<Wasm>, memory: Memory) -> JsObject {
    wasm.memory_object(memory, || {
        JsObject::from_proto_and_data(
            Some(wasm.protos().memory.clone()),
            WasmMemory {
                wasm: Shared(wasm.clone()),
                memory,
            },
        )
        .upcast()
    })
}

pub(crate) fn memory_ctor(
    _: &JsValue,
    args: &[JsValue],
    wasm: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let (initial, max, is64) = limits(args.get_or_undefined(0), context)?;
    let ty = if is64 {
        MemoryType::new64(initial, max)
    } else {
        let (Ok(i), Ok(m)) = (u32::try_from(initial), max.map(u32::try_from).transpose()) else {
            return Err(JsNativeError::range()
                .with_message("memory size out of range")
                .into());
        };
        MemoryType::new(i, m)
    };
    let memory = Memory::new(wasm.cx(), ty)
        .map_err(|e| JsNativeError::range().with_message(format!("{e:#}")))?;
    let o = JsObject::from_proto_and_data(
        Some(wasm.protos().memory.clone()),
        WasmMemory {
            wasm: wasm.clone(),
            memory,
        },
    )
    .upcast();
    wasm.note_memory(memory, o.clone());
    Ok(o.into())
}

pub(crate) fn memory_buffer(
    this: &JsValue,
    _: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let m = this_data::<WasmMemory>(this, "Memory")?;
    Ok(m.wasm.buffer(m.memory, context)?.into())
}

pub(crate) fn memory_grow(
    this: &JsValue,
    args: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let m = this_data::<WasmMemory>(this, "Memory")?;
    let is64 = m.memory.ty(m.wasm.cx()).is_64();
    let delta = address(args.get_or_undefined(0), is64, context)?;
    let old = m
        .memory
        .grow(m.wasm.cx(), delta)
        .map_err(|e| JsNativeError::range().with_message(format!("{e:#}")))?;
    m.wasm.refresh_buffers();
    Ok(address_value(old, is64))
}

// ---- Table ----

pub(crate) fn table_ctor(
    _: &JsValue,
    args: &[JsValue],
    wasm: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let desc = args.get_or_undefined(0);
    let (initial, max, is64) = limits(desc, context)?;
    let element = desc
        .as_object()
        .expect("checked by limits")
        .get(js_string!("element"), context)?;
    let element = element.to_string(context)?.to_std_string_lossy();
    let Some(ValType::Ref(rt)) = val_type(&element) else {
        return Err(JsNativeError::typ()
            .with_message("`element` must be \"anyfunc\" or \"externref\"")
            .into());
    };
    let ty = if is64 {
        TableType::new64(rt.clone(), initial, max)
    } else {
        let (Ok(i), Ok(m)) = (u32::try_from(initial), max.map(u32::try_from).transpose()) else {
            return Err(JsNativeError::range()
                .with_message("table size out of range")
                .into());
        };
        TableType::new(rt.clone(), i, m)
    };
    let vt = ValType::Ref(rt);
    let init = match args.get(1) {
        Some(v) if !v.is_undefined() => to_ref(wasm, v, &vt, context)?,
        _ => default_val(&vt).ref_().expect("a reference type"),
    };
    let table = Table::new(wasm.cx(), ty, init)
        .map_err(|e| JsNativeError::range().with_message(format!("{e:#}")))?;
    Ok(JsObject::from_proto_and_data(
        Some(wasm.protos().table.clone()),
        WasmTable {
            wasm: wasm.clone(),
            table,
        },
    )
    .upcast()
    .into())
}

fn table_elem(t: &WasmTable) -> (ValType, bool) {
    let ty = t.table.ty(t.wasm.cx());
    (ValType::Ref(ty.element().clone()), ty.is_64())
}

pub(crate) fn table_length(
    this: &JsValue,
    _: &[JsValue],
    _: &Shared,
    _: &mut Context,
) -> JsResult<JsValue> {
    let t = this_data::<WasmTable>(this, "Table")?;
    let is64 = table_elem(&t).1;
    Ok(address_value(t.table.size(t.wasm.cx()), is64))
}

pub(crate) fn table_get(
    this: &JsValue,
    args: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let t = this_data::<WasmTable>(this, "Table")?;
    let is64 = table_elem(&t).1;
    let i = address(args.get_or_undefined(0), is64, context)?;
    let r = t
        .table
        .get(t.wasm.cx(), i)
        .ok_or_else(|| JsNativeError::range().with_message("table index out of bounds"))?;
    let v: Val = r.into();
    to_js(&t.wasm, &v, context)
}

pub(crate) fn table_set(
    this: &JsValue,
    args: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let t = this_data::<WasmTable>(this, "Table")?;
    let (vt, is64) = table_elem(&t);
    let i = address(args.get_or_undefined(0), is64, context)?;
    let r = match args.get(1) {
        Some(v) if !v.is_undefined() => to_ref(&t.wasm, v, &vt, context)?,
        _ => default_val(&vt).ref_().expect("a reference type"),
    };
    t.table
        .set(t.wasm.cx(), i, r)
        .map_err(|e| JsNativeError::range().with_message(format!("{e:#}")))?;
    Ok(JsValue::undefined())
}

pub(crate) fn table_grow(
    this: &JsValue,
    args: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let t = this_data::<WasmTable>(this, "Table")?;
    let (vt, is64) = table_elem(&t);
    let delta = address(args.get_or_undefined(0), is64, context)?;
    let r = match args.get(1) {
        Some(v) if !v.is_undefined() => to_ref(&t.wasm, v, &vt, context)?,
        _ => default_val(&vt).ref_().expect("a reference type"),
    };
    let old = t
        .table
        .grow(t.wasm.cx(), delta, r)
        .map_err(|e| JsNativeError::range().with_message(format!("{e:#}")))?;
    Ok(address_value(old, is64))
}

// ---- Global ----

pub(crate) fn global_ctor(
    _: &JsValue,
    args: &[JsValue],
    wasm: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let Some(d) = args.get_or_undefined(0).as_object() else {
        return Err(JsNativeError::typ()
            .with_message("the descriptor must be an object")
            .into());
    };
    let mutable = d.get(js_string!("mutable"), context)?.to_boolean();
    let name = d
        .get(js_string!("value"), context)?
        .to_string(context)?
        .to_std_string_lossy();
    let Some(vt) = val_type(&name) else {
        return Err(JsNativeError::typ()
            .with_message(format!("unsupported global type `{name}`"))
            .into());
    };
    let val = match args.get(1) {
        Some(v) if !v.is_undefined() => to_wasm(wasm, v, &vt, context)?,
        _ => default_val(&vt),
    };
    let ty = GlobalType::new(
        vt,
        if mutable {
            Mutability::Var
        } else {
            Mutability::Const
        },
    );
    let global = Global::new(wasm.cx(), ty, val)
        .map_err(|e| JsNativeError::typ().with_message(format!("{e:#}")))?;
    Ok(JsObject::from_proto_and_data(
        Some(wasm.protos().global.clone()),
        WasmGlobal {
            wasm: wasm.clone(),
            global,
        },
    )
    .upcast()
    .into())
}

pub(crate) fn global_value(
    this: &JsValue,
    _: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let g = this_data::<WasmGlobal>(this, "Global")?;
    let v = g.global.get(g.wasm.cx());
    to_js(&g.wasm, &v, context)
}

pub(crate) fn global_set_value(
    this: &JsValue,
    args: &[JsValue],
    _: &Shared,
    context: &mut Context,
) -> JsResult<JsValue> {
    let g = this_data::<WasmGlobal>(this, "Global")?;
    let ty = g.global.ty(g.wasm.cx());
    if ty.mutability() == Mutability::Const {
        return Err(JsNativeError::typ()
            .with_message("the global is immutable")
            .into());
    }
    let v = to_wasm(&g.wasm, args.get_or_undefined(0), ty.content(), context)?;
    g.global
        .set(g.wasm.cx(), v)
        .map_err(|e| JsNativeError::typ().with_message(format!("{e:#}")))?;
    Ok(JsValue::undefined())
}
