use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use likha::{
    bytecode::BytecodeModule,
    compiler::{CompileOptions, Compiler},
    interpreter::Interpreter,
    json,
    lexer::Lexer,
    llvm_ir::LlvmEmitter,
    parser::Parser,
    target::Target,
    vm::Vm,
};

fn likha_bin() -> &'static str {
    env!("CARGO_BIN_EXE_likha")
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{}_{}_{}", prefix, std::process::id(), nanos));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn superinstructions_round_trip_lbc_and_preserve_interpreter_vm_parity() {
    let source = r#"
fn fib(n):
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

fn run_loops():
    let total = 0
    let i = 0
    while i < 50:
        total += i
        i += 1
    let rem = 100
    let step = 7
    while rem > 10:
        rem -= step
    let text = ""
    let k = 0
    while k < 5:
        text += "xy"
        k += 1
    return str(total) + ":" + str(rem) + ":" + text

print(fib(15))
print(run_loops())
"#;

    let tokens = Lexer::new(source).scan_tokens().unwrap();
    let program = Parser::new(tokens).parse().unwrap();

    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&program)
        .unwrap();
    let disasm = module.disassemble();
    assert!(
        disasm.contains("ADD_LOCAL_CONST"),
        "expected ADD_LOCAL_CONST in:\n{}",
        disasm
    );
    assert!(
        disasm.contains("SUB_LOCAL"),
        "expected SUB_LOCAL in:\n{}",
        disasm
    );
    assert!(
        disasm.contains("LOCAL_SUB_CONST"),
        "expected LOCAL_SUB_CONST in:\n{}",
        disasm
    );

    // Round-trip through binary .lbc format + validator
    let encoded = module.encode();
    let decoded = BytecodeModule::decode(&encoded).unwrap();

    let mut interp_out = Vec::new();
    Interpreter::with_writer(&mut interp_out)
        .execute(&program)
        .unwrap();

    let mut vm_out = Vec::new();
    Vm::with_writer(&mut vm_out).run(&decoded).unwrap();

    assert_eq!(interp_out, vm_out);
    assert_eq!(
        String::from_utf8(vm_out).unwrap().replace("\r\n", "\n"),
        "610\n1225:9:xyxyxyxyxy\n"
    );

    // Also verify error fallback parity when superinstruction sees invalid operand types
    let bad_src = "fn oops(x):\n    return x - 1\nprint(oops(\"abc\"))\n";
    let bad_prog = Parser::new(Lexer::new(bad_src).scan_tokens().unwrap())
        .parse()
        .unwrap();
    let interp_err = Interpreter::with_writer(Vec::new())
        .execute(&bad_prog)
        .unwrap_err();
    let bad_mod = Compiler::new(CompileOptions { optimize: true })
        .compile(&bad_prog)
        .unwrap();
    let vm_err = Vm::with_writer(Vec::new()).run(&bad_mod).unwrap_err();
    assert_eq!(interp_err.message, vm_err.message);
}

#[test]
fn llvm_ir_covers_for_range_math_intrinsics_and_string_equality_across_targets() {
    let source = r#"
fn calc(n):
    let acc = 0
    for i in range(0, n, 2):
        if i == 4:
            continue
        acc += i
    return acc

let total = calc(10)
let dist = abs(-42)
let lo = min(10, 3, 7)
let hi = max(2, 9, 4)
let n = len("likha")
let same = "likha" == "likha"
print(total)
print(dist)
print(lo)
print(hi)
print(n)
print(same)
"#;

    let program = Parser::new(Lexer::new(source).scan_tokens().unwrap())
        .parse()
        .unwrap();

    for target in [
        Target::WindowsX64Msvc,
        Target::LinuxX64Gnu,
        Target::MacosArm64,
        Target::MacosX64,
    ] {
        let ir = LlvmEmitter::new(target, "m6_test.src")
            .emit_program(&program)
            .expect("LLVM IR emission failed");
        assert!(ir.contains(&format!("target triple = \"{}\"", target.triple())));
        assert!(
            ir.contains("call double @llvm.fabs.f64"),
            "missing fabs:\n{}",
            ir
        );
        assert!(ir.contains("call i64 @strlen"), "missing strlen:\n{}", ir);
        assert!(ir.contains("call i32 @strcmp"), "missing strcmp:\n{}", ir);
        assert!(ir.contains("for.cond"), "missing for-range cond:\n{}", ir);
        assert!(ir.contains("for.step"), "missing for-range step:\n{}", ir);
    }
}

#[test]
fn likha_bench_cli_outputs_reproducible_human_and_json_reports() {
    let dir = unique_temp_dir("likha_m6_bench");
    let script_path = dir.join("micro_bench.src");
    fs::write(
        &script_path,
        "fn work():\n    let s = 0\n    let i = 0\n    while i < 2000:\n        s += i\n        i += 1\n    return s\nprint(work())\n",
    )
    .unwrap();

    let human = Command::new(likha_bin())
        .args(["bench", script_path.to_str().unwrap(), "--runs", "2"])
        .output()
        .unwrap();
    assert!(
        human.status.success(),
        "bench human failed: {}",
        String::from_utf8_lossy(&human.stderr)
    );
    let human_stdout = String::from_utf8_lossy(&human.stdout);
    assert!(
        human_stdout.contains("Interpreter (median):"),
        "{}",
        human_stdout
    );
    assert!(
        human_stdout.contains("VM release  (median):"),
        "{}",
        human_stdout
    );

    let json_res = Command::new(likha_bin())
        .args([
            "bench",
            script_path.to_str().unwrap(),
            "--runs",
            "2",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        json_res.status.success(),
        "bench --json failed: {}",
        String::from_utf8_lossy(&json_res.stderr)
    );
    let json_stdout = String::from_utf8_lossy(&json_res.stdout);
    let parsed = json::parse(json_stdout.trim()).expect("bench --json must emit valid JSON");
    let rendered = json::stringify(&parsed).unwrap();
    assert!(rendered.contains("\"vm_release_speedup\""), "{}", rendered);
    assert!(
        rendered.contains("\"release_instructions\""),
        "{}",
        rendered
    );

    let _ = fs::remove_dir_all(&dir);
}
