//! AI-generated (Claude Opus 5.5, Anthropic).

use boa_engine::{Context, JsValue, Source, js_string};

fn context() -> Context {
    let mut context = Context::default();
    crate::register(&mut context).expect("register");
    context
}

/// Runs `code` with `bytes` (the module in `wat`) as the global `bytes`, draining the job queue.
fn run(context: &mut Context, wat: &str, code: &str) -> JsValue {
    let bytes = wat::parse_str(wat).expect("wat");
    let block = boa_engine::object::builtins::AlignedVec::from_slice(64, &bytes);
    let buf = boa_engine::object::builtins::JsArrayBuffer::from_byte_block(block, context)
        .expect("buffer");
    context
        .global_object()
        .set(js_string!("bytes"), buf, false, context)
        .expect("set");
    let v = context
        .eval(Source::from_bytes(code))
        .unwrap_or_else(|e| panic!("{code}: {e}"));
    context.run_jobs().expect("jobs");
    v
}

fn eval(context: &mut Context, code: &str) -> String {
    context
        .eval(Source::from_bytes(code))
        .unwrap_or_else(|e| panic!("{code}: {e}"))
        .display()
        .to_string()
}

#[test]
fn add_i32_and_i64() {
    let c = &mut context();
    run(
        c,
        r#"(module
             (func (export "add") (param i32 i32) (result i32) local.get 0 local.get 1 i32.add)
             (func (export "add64") (param i64 i64) (result i64) local.get 0 local.get 1 i64.add))"#,
        "globalThis.x = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;",
    );
    assert_eq!(eval(c, "x.add(2, 3)"), "5");
    assert_eq!(eval(c, "x.add64(2n, -3n)"), "-1n");
    assert_eq!(eval(c, "x.add.length"), "2");
    assert_eq!(eval(c, "x.add === x.add"), "true");
    assert_eq!(eval(c, "Object.isFrozen(x)"), "true");
}

#[test]
fn memory_buffer_aliases_and_detaches_on_grow() {
    let c = &mut context();
    run(
        c,
        r#"(module
             (memory (export "mem") 1 4)
             (func (export "load") (param i32) (result i32) local.get 0 i32.load8_u)
             (func (export "store") (param i32 i32) local.get 0 local.get 1 i32.store8)
             (func (export "grow") (param i32) (result i32) local.get 0 memory.grow))"#,
        "globalThis.x = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;",
    );
    assert_eq!(eval(c, "x.mem instanceof WebAssembly.Memory"), "true");
    assert_eq!(eval(c, "x.mem.buffer.byteLength"), "65536");
    assert_eq!(eval(c, "x.mem.buffer === x.mem.buffer"), "true");
    // Each side sees the other's writes.
    assert_eq!(
        eval(c, "new Uint8Array(x.mem.buffer)[7] = 42; x.load(7)"),
        "42"
    );
    assert_eq!(
        eval(c, "x.store(9, 99); new Uint8Array(x.mem.buffer)[9]"),
        "99"
    );
    // JavaScript cannot detach it.
    assert_eq!(
        eval(
            c,
            "try { x.mem.buffer.transfer(); 'no' } catch (e) { e instanceof TypeError }"
        ),
        "true"
    );
    // Growing from JavaScript and from WebAssembly detaches the old buffer.
    assert_eq!(eval(c, "globalThis.old = x.mem.buffer; x.mem.grow(1)"), "1");
    assert_eq!(
        eval(
            c,
            "[old.byteLength, x.mem.buffer.byteLength, new Uint8Array(x.mem.buffer)[7]]"
        ),
        "[ 0, 131072, 42 ]"
    );
    assert_eq!(eval(c, "globalThis.old = x.mem.buffer; x.grow(1)"), "2");
    assert_eq!(
        eval(c, "[old.byteLength, x.mem.buffer.byteLength]"),
        "[ 0, 196608 ]"
    );
    assert_eq!(
        eval(
            c,
            "try { x.mem.grow(5); 'no' } catch (e) { e instanceof RangeError }"
        ),
        "true"
    );
}

#[test]
fn imports_reenter_and_exceptions_unwind() {
    let c = &mut context();
    run(
        c,
        r#"(module
             (import "env" "cb" (func $cb (param i32) (result i32)))
             (import "env" "boom" (func $boom))
             (func (export "twice") (param i32) (result i32) local.get 0 call $cb i32.const 2 i32.mul)
             (func (export "inc") (param i32) (result i32) local.get 0 i32.const 1 i32.add)
             (func (export "explode") call $boom)
             (func (export "trap") unreachable))"#,
        r#"globalThis.log = [];
           globalThis.x = new WebAssembly.Instance(new WebAssembly.Module(bytes), { env: {
             cb: (v) => { log.push(v); return x.inc(v) * 10; },
             boom: () => { throw new SyntaxError("from js"); },
           } }).exports;"#,
    );
    // JavaScript -> WebAssembly -> JavaScript -> WebAssembly.
    assert_eq!(eval(c, "x.twice(4)"), "100");
    assert_eq!(eval(c, "log.join()"), "\"4\"");
    // The JavaScript exception comes out as itself.
    assert_eq!(
        eval(
            c,
            "try { x.explode() } catch (e) { e instanceof SyntaxError && e.message }"
        ),
        "\"from js\""
    );
    // A trap is a RuntimeError, and the instance stays usable.
    assert_eq!(
        eval(
            c,
            "try { x.trap() } catch (e) { e instanceof WebAssembly.RuntimeError }"
        ),
        "true"
    );
    assert_eq!(eval(c, "x.inc(1)"), "2");
}

#[test]
fn link_and_compile_errors() {
    let c = &mut context();
    run(
        c,
        r#"(module (import "env" "f" (func)))"#,
        "globalThis.m = new WebAssembly.Module(bytes);",
    );
    assert_eq!(
        eval(
            c,
            "try { new WebAssembly.Instance(m, { env: { f: 1 } }) } catch (e) { e instanceof WebAssembly.LinkError }"
        ),
        "true"
    );
    assert_eq!(
        eval(
            c,
            "try { new WebAssembly.Instance(m) } catch (e) { e instanceof TypeError }"
        ),
        "true"
    );
    assert_eq!(
        eval(
            c,
            "try { new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 9, 9])) } catch (e) { e instanceof WebAssembly.CompileError && e.name }"
        ),
        "\"CompileError\""
    );
    assert_eq!(
        eval(
            c,
            "WebAssembly.validate(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]))"
        ),
        "true"
    );
    assert_eq!(
        eval(c, "WebAssembly.validate(new Uint8Array([1, 2, 3]))"),
        "false"
    );
    assert_eq!(
        eval(c, "JSON.stringify(WebAssembly.Module.imports(m))"),
        r#""[{\"module\":\"env\",\"name\":\"f\",\"kind\":\"function\"}]""#
    );
}

#[test]
fn tables_hold_exported_functions() {
    let c = &mut context();
    run(
        c,
        r#"(module
             (table (export "t") 2 funcref)
             (func $f (result i32) i32.const 7)
             (func (export "f") (result i32) i32.const 7)
             (elem (i32.const 0) $f)
             (type $r (func (result i32)))
             (func (export "callAt") (param i32) (result i32) local.get 0 call_indirect (type $r)))"#,
        "globalThis.x = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;",
    );
    assert_eq!(eval(c, "x.t.length"), "2");
    assert_eq!(eval(c, "x.t.get(0)()"), "7");
    assert_eq!(eval(c, "x.t.get(0) === x.t.get(0)"), "true");
    assert_eq!(eval(c, "x.t.get(1)"), "null");
    assert_eq!(eval(c, "x.t.set(1, x.f); x.t.get(1) === x.f"), "true");
    assert_eq!(eval(c, "x.callAt(1)"), "7");
    assert_eq!(
        eval(
            c,
            "try { x.t.set(1, () => 1) } catch (e) { e instanceof TypeError }"
        ),
        "true"
    );
    assert_eq!(eval(c, "x.t.grow(3)"), "2");
    assert_eq!(eval(c, "x.t.length"), "5");
}

#[test]
fn memory64_and_bigint_addresses() {
    let c = &mut context();
    run(
        c,
        r#"(module
             (memory (export "mem") i64 2)
             (table (export "t") i64 1 funcref)
             (func (export "load") (param i64) (result i32) local.get 0 i32.load8_u)
             (func (export "size") (result i64) memory.size))"#,
        "globalThis.x = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;",
    );
    assert_eq!(eval(c, "x.size()"), "2n");
    assert_eq!(
        eval(
            c,
            "new Uint8Array(x.mem.buffer, 70000, 1)[0] = 5; x.load(70000n)"
        ),
        "5"
    );
    assert_eq!(eval(c, "x.mem.grow(1n)"), "2n");
    assert_eq!(eval(c, "x.t.length"), "1n");
    assert_eq!(
        eval(
            c,
            "new WebAssembly.Memory({ initial: 1n, address: 'i64' }).buffer.byteLength"
        ),
        "65536"
    );
}

#[test]
fn imported_memory_and_globals() {
    let c = &mut context();
    run(
        c,
        r#"(module
             (import "env" "mem" (memory 1))
             (import "env" "base" (global $base i32))
             (global (export "g") (mut i64) (i64.const 3))
             (func (export "peek") (result i32) global.get $base i32.load8_u))"#,
        r"globalThis.mem = new WebAssembly.Memory({ initial: 1 });
           new Uint8Array(mem.buffer)[16] = 77;
           globalThis.x = new WebAssembly.Instance(new WebAssembly.Module(bytes), { env: { mem, base: 16 } }).exports;",
    );
    assert_eq!(eval(c, "x.peek()"), "77");
    assert_eq!(eval(c, "x.g.value"), "3n");
    assert_eq!(eval(c, "x.g.value = 9n; x.g.value"), "9n");
    assert_eq!(
        eval(c, "new WebAssembly.Global({ value: 'f64' }, 1.5).value"),
        "1.5"
    );
    assert_eq!(
        eval(
            c,
            "try { new WebAssembly.Global({ value: 'i32' }, 1).value = 2 } catch (e) { e instanceof TypeError }"
        ),
        "true"
    );
}

#[test]
fn instantiate_resolves_module_and_instance() {
    let c = &mut context();
    run(
        c,
        r#"(module (func (export "one") (result i32) i32.const 1))"#,
        r"globalThis.out = [];
           WebAssembly.instantiate(bytes).then(({ module, instance }) => {
             out.push(module instanceof WebAssembly.Module, instance.exports.one());
             return WebAssembly.instantiate(module);
           }).then((i) => out.push(i instanceof WebAssembly.Instance));
           WebAssembly.instantiate(new Uint8Array([1])).catch((e) => out.push(e instanceof WebAssembly.CompileError));",
    );
    assert_eq!(eval(c, "out.join()"), "\"true,1,true,true\"");
}
