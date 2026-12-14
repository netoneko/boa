//! One wasmtime [`Store`] per realm, and the crossings between JavaScript and Wasm.
//!
//! AI-generated (Claude Opus 5.5, Anthropic).
//!
//! Every module instantiated in a realm lives in the same store, so instances can share memories,
//! tables and functions the way JavaScript expects. A call can nest either way: JavaScript calls an
//! exported function, whose Wasm calls an imported JavaScript function, which calls
//! Wasm again. wasmtime hands each host call a [`Caller`] that is the only valid way into the
//! store while Wasm is on the stack, so the innermost one is kept in [`Wasm::caller`]; the
//! `&mut Context` of the JavaScript call that entered Wasm is kept in [`Wasm::context`] for the
//! imports to run on.

use std::{
    cell::{Cell, OnceCell, RefCell, UnsafeCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use boa_engine::{
    Context, JsArgs, JsError, JsNativeError, JsObject, JsResult, JsValue, js_string,
    object::{FunctionObjectBuilder, builtins::JsArrayBuffer},
};
use boa_engine::{JsBigInt, NativeFunction};
use boa_gc::{Finalize, Trace};
use wasmtime::{
    AsContextMut, Caller, Engine, ExternRef, Func, FuncType, HeapType, Memory, Ref, Rooted, Store,
    StoreContextMut, Val, ValType,
};

/// The store's data: a way back from a [`Caller`] to the realm's [`Wasm`].
pub(crate) struct Host {
    wasm: Weak<Wasm>,
}

/// The prototypes and error constructors of the namespace, made once at registration.
#[derive(Debug)]
pub(crate) struct Protos {
    pub(crate) module: JsObject,
    pub(crate) instance: JsObject,
    pub(crate) memory: JsObject,
    pub(crate) table: JsObject,
    pub(crate) global: JsObject,
    pub(crate) compile_error: JsObject,
    pub(crate) link_error: JsObject,
    pub(crate) runtime_error: JsObject,
}

/// An `ArrayBuffer` handed out as a memory's `buffer`, valid while the memory keeps this base and size.
struct Buffer {
    memory: Memory,
    ptr: usize,
    len: usize,
    array: JsArrayBuffer,
    key: JsValue,
}

/// The Wasm state of one realm.
///
/// The JavaScript objects it holds are not traced, so they stay alive as long as the realm's store.
pub(crate) struct Wasm {
    pub(crate) engine: Engine,
    store: UnsafeCell<Store<Host>>,
    /// The innermost Wasm frame that called out to JavaScript, or null.
    caller: Cell<*mut Caller<'static, Host>>,
    /// The context of the innermost JavaScript call into Wasm, or null.
    context: Cell<*mut Context>,
    /// A JavaScript exception unwinding through Wasm frames.
    pending: RefCell<Option<JsError>>,
    /// Imported JavaScript functions, by the index their host function was made with.
    callables: RefCell<Vec<JsObject>>,
    /// The JavaScript values carried by `externref`s, by the index stored in the reference.
    externs: RefCell<Vec<JsValue>>,
    /// The function object for each exported Wasm function, by [`Func::to_raw`].
    exported: RefCell<HashMap<usize, JsObject>>,
    /// The Wasm function behind each function object that has one.
    funcs: RefCell<HashMap<JsObject, Func>>,
    /// The `WebAssembly.Memory` object for each memory that has one.
    memories: RefCell<Vec<(Memory, JsObject)>>,
    buffers: RefCell<Vec<Buffer>>,
    pub(crate) protos: OnceCell<Protos>,
}

impl std::fmt::Debug for Wasm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wasm").finish_non_exhaustive()
    }
}

/// A handle to the realm's [`Wasm`], for native objects and closures to carry.
#[derive(Clone, Debug, Trace, Finalize)]
pub(crate) struct Shared(#[unsafe_ignore_trace] pub(crate) Rc<Wasm>);

impl std::ops::Deref for Shared {
    type Target = Rc<Wasm>;
    fn deref(&self) -> &Rc<Wasm> {
        &self.0
    }
}

impl Wasm {
    pub(crate) fn new(engine: Engine) -> Rc<Self> {
        Rc::new_cyclic(|weak| Self {
            store: UnsafeCell::new(Store::new(&engine, Host { wasm: weak.clone() })),
            engine,
            caller: Cell::new(std::ptr::null_mut()),
            context: Cell::new(std::ptr::null_mut()),
            pending: RefCell::default(),
            callables: RefCell::default(),
            externs: RefCell::default(),
            exported: RefCell::default(),
            funcs: RefCell::default(),
            memories: RefCell::default(),
            buffers: RefCell::default(),
            protos: OnceCell::new(),
        })
    }

    pub(crate) fn protos(&self) -> &Protos {
        self.protos.get().expect("registered")
    }

    /// The way into the store: the innermost [`Caller`] while Wasm is on the stack, the store
    /// itself otherwise.
    ///
    /// Callers keep the result only for the store operation at hand: it must be dropped before any
    /// JavaScript runs, since JavaScript can come back in here.
    #[allow(clippy::mut_from_ref)]
    pub(crate) fn cx(&self) -> StoreContextMut<'_, Host> {
        let caller = self.caller.get();
        if caller.is_null() {
            // SAFETY: no WebAssembly is running, so nothing else holds the store; the result is
            // dropped before control can come back here (see above).
            unsafe { (*self.store.get()).as_context_mut() }
        } else {
            // SAFETY: `caller` is the live `Caller` of the innermost host call (`host_call` clears it
            // before returning), and that frame does not touch it while JavaScript runs.
            unsafe { (*caller).as_context_mut() }
        }
    }

    /// Runs `f` (which enters Wasm) with `context` available to the imports it calls, then
    /// detaches any buffer whose memory grew or moved.
    pub(crate) fn enter<R>(
        &self,
        context: &mut Context,
        f: impl FnOnce(StoreContextMut<'_, Host>) -> R,
    ) -> R {
        let previous = self.context.replace(context);
        let r = f(self.cx());
        self.context.set(previous);
        self.refresh_buffers();
        r
    }

    /// Turns a failed call into the error JavaScript sees: the exception that unwound through
    /// Wasm, a `RuntimeError` for a trap, or `otherwise` (a `LinkError` when instantiating).
    pub(crate) fn error(
        &self,
        e: &wasmtime::Error,
        otherwise: &JsObject,
        context: &mut Context,
    ) -> JsError {
        if let Some(pending) = self.pending.borrow_mut().take() {
            return pending;
        }
        let ctor = if e.downcast_ref::<wasmtime::Trap>().is_some() {
            &self.protos().runtime_error
        } else {
            otherwise
        };
        make_error(ctor, &format!("{e:#}"), context)
    }

    /// Detaches every handed-out buffer whose memory no longer has the base and size it was made
    /// with: the memory grew (from JavaScript or from Wasm) or moved.
    pub(crate) fn refresh_buffers(&self) {
        let mut buffers = self.buffers.borrow_mut();
        if buffers.is_empty() {
            return;
        }
        let cx = self.cx();
        buffers.retain(|b| {
            let same = b.memory.data_ptr(&cx).addr() == b.ptr && b.memory.data_size(&cx) == b.len;
            if !same {
                // Only fails for a wrong key; the key is ours.
                drop(b.array.detach_external(&b.key));
            }
            same
        });
    }

    /// `memory.buffer`: the current `ArrayBuffer` over `memory`, made anew after it grows.
    pub(crate) fn buffer(
        self: &Rc<Self>,
        memory: Memory,
        context: &mut Context,
    ) -> JsResult<JsArrayBuffer> {
        self.refresh_buffers();
        let (ptr, len) = {
            let cx = self.cx();
            (memory.data_ptr(&cx), memory.data_size(&cx))
        };
        if let Some(b) = self.buffers.borrow().iter().find(|b| b.ptr == ptr.addr()) {
            return Ok(b.array.clone());
        }
        // Only the memory holds the key, so JavaScript cannot detach the buffer.
        let key: JsValue = JsObject::with_null_proto().into();
        let owner: Rc<dyn std::any::Any> = self.clone();
        // SAFETY: wasmtime keeps `len` bytes at `ptr` (page-aligned) while the store lives, which
        // `owner` guarantees, and until the memory moves; `refresh_buffers` detaches the buffer
        // before JavaScript can run after a move or growth. WebAssembly touches the bytes only while
        // it runs, which is never while Boa holds a borrow of them.
        let buffer =
            unsafe { JsArrayBuffer::from_external(ptr, len, owner, key.clone(), context)? };
        self.buffers.borrow_mut().push(Buffer {
            memory,
            ptr: ptr.addr(),
            len,
            array: buffer.clone(),
            key,
        });
        Ok(buffer)
    }

    /// The `WebAssembly.Memory` object for `memory`, made on first use.
    pub(crate) fn memory_object(
        self: &Rc<Self>,
        memory: Memory,
        make: impl FnOnce() -> JsObject,
    ) -> JsObject {
        let base = memory.data_ptr(self.cx()).addr();
        let mut memories = self.memories.borrow_mut();
        // A memory's reservation is its own, so its base identifies it among live memories.
        if let Some((_, o)) = memories
            .iter()
            .find(|(m, _)| m.data_ptr(self.cx()).addr() == base)
        {
            return o.clone();
        }
        let o = make();
        memories.push((memory, o.clone()));
        o
    }

    pub(crate) fn note_memory(&self, memory: Memory, object: JsObject) {
        self.memories.borrow_mut().push((memory, object));
    }
}

/// Makes an error with `ctor` (one of the namespace's error classes) and `message`.
pub(crate) fn make_error(ctor: &JsObject, message: &str, context: &mut Context) -> JsError {
    match ctor.construct(&[js_string!(message).into()], None, context) {
        Ok(e) => JsError::from_opaque(e.into()),
        Err(e) => e,
    }
}

/// Converts a JavaScript value to a Wasm value of type `ty` (`ToWebAssemblyValue`).
pub(crate) fn to_wasm(
    wasm: &Rc<Wasm>,
    v: &JsValue,
    ty: &ValType,
    context: &mut Context,
) -> JsResult<Val> {
    Ok(match ty {
        ValType::I32 => Val::I32(v.to_i32(context)?),
        ValType::I64 => Val::I64(v.to_big_int64(context)?),
        #[allow(clippy::cast_possible_truncation)]
        ValType::F32 => Val::F32((v.to_number(context)? as f32).to_bits()),
        ValType::F64 => Val::F64(v.to_number(context)?.to_bits()),
        ValType::V128 => {
            return Err(JsNativeError::typ()
                .with_message("v128 values cannot cross into JavaScript")
                .into());
        }
        ValType::Ref(r) => match r.heap_type() {
            HeapType::Func | HeapType::ConcreteFunc(_) | HeapType::NoFunc => {
                if v.is_null() {
                    Val::FuncRef(None)
                } else {
                    let f = v
                        .as_object()
                        .and_then(|o| wasm.funcs.borrow().get(&o).copied());
                    let Some(f) = f else {
                        return Err(JsNativeError::typ()
                            .with_message(
                                "a funcref must be null or an exported WebAssembly function",
                            )
                            .into());
                    };
                    Val::FuncRef(Some(f))
                }
            }
            HeapType::Extern | HeapType::NoExtern => {
                if v.is_null() {
                    Val::ExternRef(None)
                } else {
                    let index = {
                        let mut externs = wasm.externs.borrow_mut();
                        externs.push(v.clone());
                        externs.len() - 1
                    };
                    let r = ExternRef::new(wasm.cx(), index)
                        .map_err(|e| JsNativeError::range().with_message(format!("{e:#}")))?;
                    Val::ExternRef(Some(r))
                }
            }
            _ => {
                return Err(JsNativeError::typ()
                    .with_message(format!("values of type {ty} cannot cross into WebAssembly"))
                    .into());
            }
        },
    })
}

/// Converts a Wasm value to a JavaScript value (`ToJSValue`).
pub(crate) fn to_js(wasm: &Rc<Wasm>, v: &Val, context: &mut Context) -> JsResult<JsValue> {
    Ok(match v {
        Val::I32(i) => (*i).into(),
        Val::I64(i) => JsBigInt::from(*i).into(),
        Val::F32(bits) => f64::from(f32::from_bits(*bits)).into(),
        Val::F64(bits) => f64::from_bits(*bits).into(),
        Val::FuncRef(None)
        | Val::ExternRef(None)
        | Val::AnyRef(None)
        | Val::ExnRef(None)
        | Val::ContRef(None) => JsValue::null(),
        Val::FuncRef(Some(f)) => func_to_js(wasm, *f, context).into(),
        Val::ExternRef(Some(r)) => extern_to_js(wasm, *r),
        _ => {
            return Err(JsNativeError::typ()
                .with_message("this WebAssembly value cannot cross into JavaScript")
                .into());
        }
    })
}

fn extern_to_js(wasm: &Rc<Wasm>, r: Rooted<ExternRef>) -> JsValue {
    let index = r
        .data(wasm.cx())
        .ok()
        .flatten()
        .and_then(|d| d.downcast_ref::<usize>().copied());
    index
        .and_then(|i| wasm.externs.borrow().get(i).cloned())
        .unwrap_or_default()
}

/// The function object for an exported Wasm function: one per function, so that identity
/// holds across exports and table reads.
pub(crate) fn func_to_js(wasm: &Rc<Wasm>, func: Func, context: &mut Context) -> JsObject {
    let key = func.to_raw(wasm.cx()).addr();
    if let Some(o) = wasm.exported.borrow().get(&key) {
        return o.clone();
    }
    let arity = func.ty(wasm.cx()).params().len();
    let f = FunctionObjectBuilder::new(
        context.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_, args, (wasm, func), context| call(wasm, func.0, args, context),
            (Shared(wasm.clone()), FuncCapture(func)),
        ),
    )
    .name(js_string!(""))
    .length(arity)
    .build();
    let o: JsObject = f.into();
    wasm.exported.borrow_mut().insert(key, o.clone());
    wasm.funcs.borrow_mut().insert(o.clone(), func);
    o
}

#[derive(Clone, Trace, Finalize)]
pub(crate) struct FuncCapture(#[unsafe_ignore_trace] pub(crate) Func);

/// Calls an exported Wasm function from JavaScript.
pub(crate) fn call(
    wasm: &Rc<Wasm>,
    func: Func,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ty = func.ty(wasm.cx());
    let params = ty
        .params()
        .enumerate()
        .map(|(i, t)| to_wasm(wasm, args.get_or_undefined(i), &t, context))
        .collect::<JsResult<Vec<_>>>()?;
    let mut results = vec![Val::I32(0); ty.results().len()];
    let r = wasm.enter(context, |cx| func.call(cx, &params, &mut results));
    if let Err(e) = r {
        let runtime_error = wasm.protos().runtime_error.clone();
        return Err(wasm.error(&e, &runtime_error, context));
    }
    match results.as_slice() {
        [] => Ok(JsValue::undefined()),
        [v] => to_js(wasm, v, context),
        vs => {
            let values = vs
                .iter()
                .map(|v| to_js(wasm, v, context))
                .collect::<JsResult<Vec<_>>>()?;
            Ok(boa_engine::object::builtins::JsArray::from_iter(values, context).into())
        }
    }
}

/// The Wasm function to import for `callable`: the function itself if it is an exported
/// Wasm function, otherwise a host function that calls it.
pub(crate) fn js_to_func(wasm: &Rc<Wasm>, callable: &JsObject, ty: &FuncType) -> Func {
    if let Some(f) = wasm.funcs.borrow().get(callable) {
        return *f;
    }
    let index = {
        let mut callables = wasm.callables.borrow_mut();
        callables.push(callable.clone());
        callables.len() - 1
    };
    let results: Vec<ValType> = ty.results().collect();
    Func::new(wasm.cx(), ty.clone(), move |mut caller, params, out| {
        host_call(index, &results, &mut caller, params, out)
    })
}

fn host_call(
    index: usize,
    result_types: &[ValType],
    caller: &mut Caller<'_, Host>,
    params: &[Val],
    out: &mut [Val],
) -> wasmtime::Result<()> {
    let Some(wasm) = caller.data().wasm.upgrade() else {
        return Err(wasmtime::Error::msg(
            "the realm's WebAssembly state is gone",
        ));
    };
    let previous = wasm.caller.replace(std::ptr::from_mut(caller).cast());
    let r = host_call_js(&wasm, index, result_types, params, out);
    wasm.caller.set(previous);
    r.map_err(|e| {
        *wasm.pending.borrow_mut() = Some(e);
        wasmtime::Error::msg("a JavaScript exception unwound through WebAssembly")
    })
}

fn host_call_js(
    wasm: &Rc<Wasm>,
    index: usize,
    result_types: &[ValType],
    params: &[Val],
    out: &mut [Val],
) -> JsResult<()> {
    wasm.refresh_buffers();
    let context = wasm.context.get();
    if context.is_null() {
        return Err(JsNativeError::error()
            .with_message("WebAssembly called JavaScript with no context")
            .into());
    }
    // SAFETY: `enter` set this from the `&mut Context` of the JavaScript call that is running the
    // WebAssembly that called us; that call does not use it until WebAssembly returns.
    let context = unsafe { &mut *context };
    let callable = wasm.callables.borrow()[index].clone();
    let args = params
        .iter()
        .map(|v| to_js(wasm, v, context))
        .collect::<JsResult<Vec<_>>>()?;
    let ret = callable.call(&JsValue::undefined(), &args, context)?;
    match result_types {
        [] => {}
        [t] => out[0] = to_wasm(wasm, &ret, t, context)?,
        ts => {
            let Some(o) = ret.as_object() else {
                return Err(JsNativeError::typ()
                    .with_message("a multi-value import must return an array")
                    .into());
            };
            for (i, t) in ts.iter().enumerate() {
                let v = o.get(i, context)?;
                out[i] = to_wasm(wasm, &v, t, context)?;
            }
        }
    }
    Ok(())
}

/// The default value of a reference or numeric type, for `Table.grow`/`Global` without a value.
pub(crate) fn default_val(ty: &ValType) -> Val {
    match ty {
        ValType::I32 => Val::I32(0),
        ValType::I64 => Val::I64(0),
        ValType::F32 => Val::F32(0),
        ValType::F64 => Val::F64(0),
        ValType::V128 => Val::V128(0u128.into()),
        ValType::Ref(r) => match r.heap_type() {
            HeapType::Extern | HeapType::NoExtern => Val::ExternRef(None),
            _ => Val::FuncRef(None),
        },
    }
}

/// A table element from a JavaScript value.
pub(crate) fn to_ref(
    wasm: &Rc<Wasm>,
    v: &JsValue,
    ty: &ValType,
    context: &mut Context,
) -> JsResult<Ref> {
    to_wasm(wasm, v, ty, context)?
        .ref_()
        .ok_or_else(|| JsNativeError::typ().with_message("not a reference").into())
}
