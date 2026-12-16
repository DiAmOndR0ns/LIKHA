use std::fs;
use std::process::Command;

use likha::lexer::Lexer;
use likha::llvm_ir::LlvmEmitter;
use likha::native::load_embedded_module_from_file;
use likha::parser::Parser;
use likha::target::Target;

#[test]
fn builds_and_executes_real_standalone_native_executable() {
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let pid = std::process::id();
    let ext = Target::host().exe_extension();
    let file_name = if ext.is_empty() {
        format!("likha_standalone_v03_test_{}", pid)
    } else {
        format!("likha_standalone_v03_test_{}.{}", pid, ext)
    };
    let out_exe = std::env::temp_dir().join(file_name);

    let build = Command::new(likha_bin)
        .args([
            "build",
            "examples/v03_demo.src",
            "--emit",
            "exe",
            "--release",
            "-o",
        ])
        .arg(&out_exe)
        .output()
        .expect("failed to invoke likha build --emit exe");

    assert!(
        build.status.success(),
        "likha build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(out_exe.exists(), "standalone executable was not created");

    // Verify tail metadata extraction works cleanly on the built binary.
    let embedded = load_embedded_module_from_file(&out_exe)
        .expect("embedded read failed")
        .expect("expected embedded .lbc module");
    assert!(embedded.optimized);

    // Execute the standalone native binary directly with NO likha CLI arguments.
    let run = Command::new(&out_exe)
        .output()
        .expect("failed to run standalone executable");

    let _ = fs::remove_file(&out_exe);

    assert!(
        run.status.success(),
        "standalone exe failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout
        .contains("Word counts: {\"rust\": 2, \"is\": 2, \"fast\": 1, \"and\": 1, \"fun\": 1}"));
    assert!(stdout.contains("Squares: [1, 4, 9, 16, 25]"));
    assert!(stdout.contains("Caught error: Division by zero."));
    assert!(stdout.contains("10 / 0 = null"));
}

#[test]
fn cli_emits_llvm_ir_for_cross_platform_targets() {
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let pid = std::process::id();
    let out_ll = std::env::temp_dir().join(format!("likha_hello_test_{}.ll", pid));

    let build = Command::new(likha_bin)
        .args([
            "build",
            "examples/hello.src",
            "--emit",
            "ll",
            "--target",
            "x86_64-unknown-linux-gnu",
            "-o",
        ])
        .arg(&out_ll)
        .output()
        .expect("failed to invoke likha build --emit ll");

    assert!(
        build.status.success(),
        "likha build --emit ll failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    let ir = fs::read_to_string(&out_ll).expect("could not read emitted .ll");
    let _ = fs::remove_file(&out_ll);

    assert!(ir.contains("target triple = \"x86_64-unknown-linux-gnu\""));
    assert!(ir.contains("Hello, World!"));
    assert!(ir.contains("define i32 @main()"));
}

#[test]
fn llvm_emitter_generates_ir_for_all_native_targets() {
    let src = "\
fn sum_to(n):
    let acc = 0
    let i = 1
    while i <= n:
        if i == 3:
            i += 1
            continue
        acc += i
        i += 1
    return acc

print(sum_to(5))
";
    let tokens = Lexer::new(src).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");

    for target in [
        Target::WindowsX64Msvc,
        Target::LinuxX64Gnu,
        Target::MacosArm64,
        Target::MacosX64,
    ] {
        let ir = LlvmEmitter::new(target, "sum.src")
            .emit_program(&program)
            .expect("llvm emit failed");
        assert!(ir.contains(&format!("target triple = \"{}\"", target.triple())));
        assert!(ir.contains("define double @likha_fn_sum_to(double %arg0)"));
        assert!(ir.contains("fadd double"));
        assert!(ir.contains("fcmp ole double"));
    }
}
