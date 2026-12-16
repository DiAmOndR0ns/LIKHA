use std::io::Cursor;

use likha::bytecode::BytecodeModule;
use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::{Interpreter, RuntimeError};
use likha::lexer::Lexer;
use likha::parser::Parser;
use likha::vm::Vm;

fn run_interpreter(source: &str, stdin_data: &str) -> Result<String, RuntimeError> {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    let mut out = Vec::new();
    {
        let mut interp =
            Interpreter::with_io(Box::new(Cursor::new(stdin_data.to_string())), &mut out);
        interp.execute(&program)?;
    }
    Ok(String::from_utf8(out).expect("utf-8"))
}

fn run_vm(source: &str, optimize: bool, stdin_data: &str) -> Result<String, RuntimeError> {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    let module = Compiler::new(CompileOptions { optimize })
        .compile(&program)
        .expect("compile failed");
    // Always exercise the full binary .lbc round-trip before executing on the VM.
    let bytes = module.encode();
    let decoded = BytecodeModule::decode(&bytes).expect("lbc decode failed");

    let mut out = Vec::new();
    {
        let mut machine = Vm::with_io(Box::new(Cursor::new(stdin_data.to_string())), &mut out);
        machine.run(&decoded)?;
    }
    Ok(String::from_utf8(out).expect("utf-8"))
}

fn assert_parity(source: &str) -> String {
    assert_parity_with_input(source, "")
}

fn assert_parity_with_input(source: &str, stdin_data: &str) -> String {
    let interp_out = run_interpreter(source, stdin_data).expect("interpreter failed");
    let vm_debug_out = run_vm(source, false, stdin_data).expect("vm (debug) failed");
    let vm_release_out = run_vm(source, true, stdin_data).expect("vm (release) failed");

    assert_eq!(
        interp_out, vm_debug_out,
        "VM (debug) output diverged from tree-walk interpreter!"
    );
    assert_eq!(
        interp_out, vm_release_out,
        "VM (release) output diverged from tree-walk interpreter!"
    );
    interp_out
}

#[test]
fn vm_matches_interpreter_on_all_example_files() {
    for path in [
        "examples/hello.src",
        "examples/demo.src",
        "examples/v02_demo.src",
        "examples/v03_demo.src",
    ] {
        let source = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {}", path, e));
        let out = assert_parity(&source);
        assert!(!out.is_empty(), "{} produced empty output", path);
    }
}

#[test]
fn vm_matches_interpreter_on_shared_mutable_closures_and_loop_captures() {
    let src = "\
fn make_counter(start):
    let count = start
    fn inc():
        count += 1
        return count
    fn peek():
        return count
    return [inc, peek]

let pair = make_counter(10)
let inc = pair[0]
let peek = pair[1]
print(peek())
print(inc())
print(inc())
print(peek())

# Each loop iteration must capture its own distinct `i` via CloseUpvalue.
let fns = []
for i in range(4):
    push(fns, fn(): i * 10)
for f in fns:
    print(f())
";
    let out = assert_parity(src);
    assert_eq!(out, "10\n11\n12\n12\n0\n10\n20\n30\n");
}

#[test]
fn vm_matches_interpreter_on_mutual_recursion_and_nested_closures() {
    let src = "\
fn even(n):
    if n == 0:
        return true
    return odd(n - 1)

fn odd(n):
    if n == 0:
        return false
    return even(n - 1)

print(even(6))
print(odd(6))
print(odd(7))

fn outer(a):
    fn middle(b):
        return fn(c): a + b + c
    return middle

print(outer(10)(20)(12))

fn fib(n):
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

print(fib(10))
";
    let out = assert_parity(src);
    assert_eq!(out, "true\nfalse\ntrue\n42\n55\n");
}

#[test]
fn vm_matches_interpreter_on_cross_frame_try_catch_and_loop_unwinding() {
    let src = "\
fn boom(x):
    return 100 / x

fn wrapper(x):
    return boom(x)

try:
    print(wrapper(5))
    print(wrapper(0))
    print(\"unreachable\")
catch err:
    print(\"caught: \" + err)

let sum = 0
for i in range(6):
    try:
        if i == 2:
            continue
        if i == 5:
            break
        sum += i
    catch:
        print(\"unexpected\")
print(sum)
";
    let out = assert_parity(src);
    assert_eq!(out, "20\ncaught: Division by zero.\n8\n");
}

#[test]
fn vm_matches_interpreter_on_short_circuit_containers_and_input() {
    let src = "\
print(false and (1 / 0))
print(true or (1 / 0))
print(0 or \"default\")
print(\"yes\" and 99)

let d = {\"a\": 1, \"b\": 2}
d[\"a\"] += 4
d[\"c\"] = 3
print(\"b\" in d)
print(remove(d, \"b\"))
print(keys(d))
print(values(d))

let name = input(\"Who? \")
print(\"Hello \" + name)
";
    let out = assert_parity_with_input(src, "Likha\n");
    assert_eq!(
        out,
        "false\ntrue\ndefault\n99\ntrue\n2\n[\"a\", \"c\"]\n[5, 3]\nWho? Hello Likha\n"
    );
}

#[test]
fn vm_and_interpreter_report_matching_runtime_errors() {
    for (src, expected_substr) in [
        ("print(10 / 0)\n", "Division by zero"),
        ("print(10 % 0)\n", "Modulo by zero"),
        ("let xs = [1]\nprint(xs[9])\n", "out of bounds"),
        ("let x = 5\nx()\n", "Cannot call value of type Number"),
        (
            "fn f(a, b):\n    return a\nf(1)\n",
            "expects 2 argument(s), got 1",
        ),
        ("fn rec():\n    return rec()\nrec()\n", "Maximum call depth"),
    ] {
        let interp_err = run_interpreter(src, "").expect_err("expected interpreter error");
        let vm_err = run_vm(src, false, "").expect_err("expected vm error");
        assert!(
            interp_err.message.contains(expected_substr),
            "interpreter err {:?} missing {:?}",
            interp_err,
            expected_substr
        );
        assert!(
            vm_err.message.contains(expected_substr),
            "vm err {:?} missing {:?}",
            vm_err,
            expected_substr
        );
    }
}

#[test]
fn vm_matches_interpreter_on_add_local_and_invoke_method_fast_paths() {
    let src = "\
fn test_add_local():
    let total = 0
    let s = \"\"
    let a = [1]
    let b = a
    let i = 1
    while i <= 4:
        total += i
        s += \"x\"
        i += 1
    a += [2]
    print(total)
    print(s)
    print(a)
    print(b)

class Base:
    fn init(self, n):
        self.n = n
        self.cb = fn(x): x * 10
    fn bump(self, d):
        self.n += d
        return self.n

class Child(Base):
    fn bump(self, d):
        return super.bump(d) + 100

test_add_local()
let c = Child(5)
print(c.bump(3))
print(c.cb(4))
";
    let out = assert_parity(src);
    assert_eq!(out, "10\nxxxx\n[1, 2]\n[1]\n108\n40\n");
}
