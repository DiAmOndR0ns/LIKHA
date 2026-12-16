use std::fs;
use std::process::Command;

use likha::bytecode::BytecodeModule;
use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::{Interpreter, RuntimeError};
use likha::lexer::Lexer;
use likha::parser::Parser;
use likha::sema::SemanticAnalyzer;
use likha::target::Target;
use likha::vm::Vm;

fn run_interpreter(source: &str) -> Result<String, RuntimeError> {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    let mut buf = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut buf);
        interp.execute(&program)?;
    }
    Ok(String::from_utf8(buf).expect("utf-8"))
}

fn run_vm(source: &str, optimize: bool) -> Result<String, RuntimeError> {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    let module = Compiler::new(CompileOptions { optimize })
        .compile(&program)
        .expect("compile failed");
    let decoded = BytecodeModule::decode(&module.encode()).expect("decode failed");
    let mut buf = Vec::new();
    {
        let mut machine = Vm::with_writer(&mut buf);
        machine.run(&decoded)?;
    }
    Ok(String::from_utf8(buf).expect("utf-8"))
}

fn assert_oop_parity(source: &str) -> String {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    SemanticAnalyzer::new()
        .analyze(&program)
        .expect("sema failed");

    let interp_out = run_interpreter(source).expect("interpreter failed");
    let vm_debug = run_vm(source, false).expect("vm debug failed");
    let vm_release = run_vm(source, true).expect("vm release failed");

    assert_eq!(interp_out, vm_debug, "VM debug diverged from interpreter");
    assert_eq!(
        interp_out, vm_release,
        "VM release diverged from interpreter"
    );
    interp_out
}

#[test]
fn executes_v09_oop_bst_demo_across_interpreter_vm_and_standalone_exe() {
    let source = fs::read_to_string("examples/v09_oop_bst_demo.src")
        .expect("examples/v09_oop_bst_demo.src missing");
    let expected = "\
BST size: 7
BST inorder: [20, 30, 40, 50, 60, 70, 80]
has(40): true, has(99): false
Romar (22) - CS
is Student: true, is Person: true
";
    assert_eq!(assert_oop_parity(&source), expected);

    // Also verify standalone native executable works identically!
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let ext = Target::host().exe_extension();
    let exe_name = if ext.is_empty() {
        format!("likha_v09_oop_test_{}", std::process::id())
    } else {
        format!("likha_v09_oop_test_{}.{}", std::process::id(), ext)
    };
    let out_exe = std::env::temp_dir().join(exe_name);

    let build = Command::new(likha_bin)
        .args([
            "build",
            "examples/v09_oop_bst_demo.src",
            "--emit",
            "exe",
            "--release",
            "-o",
        ])
        .arg(&out_exe)
        .output()
        .expect("failed to build standalone exe");
    assert!(
        build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&out_exe)
        .output()
        .expect("failed to run standalone exe");
    let _ = fs::remove_file(&out_exe);

    assert!(run.status.success());
    let stdout = String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n");
    assert_eq!(stdout, expected);
}

#[test]
fn supports_multilevel_inheritance_bound_methods_and_compound_prop_assign() {
    let src = "\
class Animal:
    fn init(self, name):
        self.name = name
        self.energy = 10

    fn speak(self):
        return self.name + \" makes a sound\"

class Dog(Animal):
    fn speak(self):
        return super.speak() + \" (woof)\"

    fn run(self, dist):
        self.energy -= dist
        return self.energy

class GuideDog(Dog):
    fn init(self, name, owner):
        super.init(name)
        self.owner = owner

    fn speak(self):
        return super.speak() + \" for \" + self.owner

let g = GuideDog(\"Bantay\", \"Romar\")
print(g.speak())
print(is_instance(g, GuideDog))
print(is_instance(g, Dog))
print(is_instance(g, Animal))
print(is_instance(42, Animal))

# Store bound method in a variable and call it detached
let runner = g.run
print(runner(3))
print(g.energy)

# Local class defined inside a function
fn make_counter_pair():
    class Counter:
        fn init(self, n):
            self.n = n
        fn inc(self):
            self.n += 1
            return self.n
    return Counter(5)

let c = make_counter_pair()
print(c.inc())
print(c.inc())
";
    assert_eq!(
        assert_oop_parity(src),
        "Bantay makes a sound (woof) for Romar\ntrue\ntrue\ntrue\nfalse\n7\n7\n6\n7\n"
    );
}

#[test]
fn sema_catches_invalid_super_self_inheritance_and_missing_receiver() {
    for (src, expected) in [
        ("print(super.foo())\n", "outside of a class"),
        (
            "class A:\n    fn m(self):\n        return super.m()\n",
            "no superclass",
        ),
        (
            "class Loop(Loop):\n    fn m(self):\n        return 1\n",
            "cannot inherit from itself",
        ),
        (
            "class Bad:\n    fn no_self():\n        return 1\n",
            "at least one receiver parameter",
        ),
    ] {
        let tokens = Lexer::new(src).scan_tokens().unwrap();
        let program = Parser::new(tokens).parse().unwrap();
        let errs = SemanticAnalyzer::new().analyze(&program).unwrap_err();
        assert!(
            errs.iter().any(|e| e.message.contains(expected)),
            "expected {:?} in {:?}",
            expected,
            errs
        );
    }
}

#[test]
fn interpreter_and_vm_match_on_oop_runtime_errors() {
    for (src, expected) in [
        (
            "class A:\n    fn init(self, x):\n        self.x = x\nA()\n",
            "constructor 'init' expects 1 argument(s), got 0",
        ),
        (
            "class A:\n    fn m(self):\n        return 1\nlet a = A()\nprint(a.missing)\n",
            "has no property 'missing'",
        ),
        (
            "let not_cls = 123\nclass B(not_cls):\n    fn m(self):\n        return 1\n",
            "must be a Class",
        ),
        (
            "class A:\n    fn greet(self, who):\n        return who\nlet a = A()\na.greet()\n",
            "Method 'greet' expects 1 argument(s), got 0",
        ),
    ] {
        let interp_err = run_interpreter(src).expect_err("expected interpreter error");
        let vm_err = run_vm(src, false).expect_err("expected vm error");
        assert!(
            interp_err.message.contains(expected),
            "interpreter err {:?} missing {:?}",
            interp_err,
            expected
        );
        assert!(
            vm_err.message.contains(expected),
            "vm err {:?} missing {:?}",
            vm_err,
            expected
        );
    }
}
