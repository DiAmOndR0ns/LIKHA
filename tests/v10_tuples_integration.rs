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

fn assert_v10_parity(source: &str) -> String {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    SemanticAnalyzer::new()
        .analyze(&program)
        .expect("sema failed");

    let interp_out = run_interpreter(source).expect("interpreter failed");
    let vm_debug = run_vm(source, false).expect("vm debug failed");
    let vm_release = run_vm(source, true).expect("vm release failed");

    assert_eq!(interp_out, vm_debug, "VM debug diverged from interpreter");
    assert_eq!(interp_out, vm_release, "VM release diverged from interpreter");
    interp_out
}

#[test]
fn executes_v10_algorithms_demo_on_interpreter_vm_and_standalone_exe() {
    let source = fs::read_to_string("examples/v10_algorithms_demo.src")
        .expect("examples/v10_algorithms_demo.src missing");
    let expected = "\
Adjacency list:
  Manila -> Cebu, Iloilo
  Cebu -> Manila, Davao
  Davao -> Cebu, Iloilo, Zamboanga
  Iloilo -> Manila, Davao
  Zamboanga -> Davao
Shortest route (Tuple): Manila -> Cebu -> Davao -> Zamboanga
  0: Manila
  1: Cebu
  2: Davao
  3: Zamboanga
";
    assert_eq!(assert_v10_parity(&source), expected);

    // Build and execute standalone native executable!
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let ext = Target::host().exe_extension();
    let exe_name = if ext.is_empty() {
        format!("likha_v10_bfs_test_{}", std::process::id())
    } else {
        format!("likha_v10_bfs_test_{}.{}", std::process::id(), ext)
    };
    let out_exe = std::env::temp_dir().join(exe_name);

    let build = Command::new(likha_bin)
        .args([
            "build",
            "examples/v10_algorithms_demo.src",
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
fn supports_tuples_builtins_and_destructuring_across_engines() {
    let src = "\
let empty = ()
let one = (42,)
let pair = (10, \"hi\")
print(empty)
print(one)
print(pair)
print(type_of(pair))
print(len(pair))
print(pair[0])
print(pair[-1])
print(10 in pair)
print((1, 2) + (3, 4))
print((1, 2) == (1, 2))
print((1, 2) == [1, 2])
print(slice((10, 20, 30, 40), 1, -1))
print(min((9, 2, 7)))
print(max((9, 2, 7)))
print(join((\"a\", \"b\", \"c\"), \"-\"))
print(list((1, 2)))
print(tuple([3, 4]))
print(!empty)
print(!one)

# Global destructuring
let (gx, gy) = (100, 200)
print(gx + gy)

# Local destructuring + for destructuring with per-iteration closure capture
fn demo():
    let (a, b, c) = [1, 2, 3]
    let fns = []
    for (idx, val) in enumerate((a * 10, b * 10, c * 10)):
        push(fns, fn(): (idx, val))
    for f in fns:
        print(f())

demo()
";
    assert_eq!(
        assert_v10_parity(src),
        "\
()
(42,)
(10, \"hi\")
Tuple
2
10
hi
true
(1, 2, 3, 4)
true
false
(20, 30)
2
9
a-b-c
[1, 2]
(3, 4)
true
false
300
(0, 10)
(1, 20)
(2, 30)
"
    );
}

#[test]
fn enforces_tuple_immutability_and_unpacking_errors_on_both_engines() {
    for (src, expected) in [
        (
            "let t = (1, 2)\nt[0] = 9\n",
            "Cannot assign by index on value of type Tuple",
        ),
        (
            "let (a, b) = (1, 2, 3)\n",
            "Cannot unpack Tuple of length 3 into 2 variable(s)",
        ),
        (
            "let (a, b) = 42\n",
            "Cannot unpack value of type Number",
        ),
        (
            "for (k, v) in [(1,)]:\n    print(k)\n",
            "Cannot unpack Tuple of length 1 into 2 variable(s)",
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

#[test]
fn parser_and_sema_validate_destructuring_patterns_and_scopes() {
    let tokens = Lexer::new("let () = ()\n").scan_tokens().unwrap();
    assert!(Parser::new(tokens).parse().is_err());

    let tokens = Lexer::new("let (a, a) = (1, 2)\n").scan_tokens().unwrap();
    assert!(Parser::new(tokens).parse().is_err());

    let src = "for (k, v) in [(\"a\", 1)]:\n    print(k)\nprint(v)\n";
    let tokens = Lexer::new(src).scan_tokens().unwrap();
    let program = Parser::new(tokens).parse().unwrap();
    let errs = SemanticAnalyzer::new().analyze(&program).unwrap_err();
    assert!(errs
        .iter()
        .any(|e| e.message.contains("Undefined variable 'v'")));
}
