use std::fs;
use std::path::Path;
use std::process::Command;

use likha::bytecode::BytecodeModule;
use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::Interpreter;
use likha::lexer::Lexer;
use likha::loader::load_file_with_imports;
use likha::parser::Parser;
use likha::sema::SemanticAnalyzer;
use likha::target::Target;
use likha::vm::Vm;

fn run_both_engines_from_file(path: &Path) -> String {
    let (_source, program) = load_file_with_imports(path).expect("load failed");
    SemanticAnalyzer::new()
        .analyze(&program)
        .expect("sema failed");

    let mut interp_buf = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut interp_buf);
        interp.execute(&program).expect("interpreter failed");
    }
    let interp_out = String::from_utf8(interp_buf).expect("utf-8");

    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&program)
        .expect("compile failed");
    let decoded = BytecodeModule::decode(&module.encode()).expect("decode failed");
    let mut vm_buf = Vec::new();
    {
        let mut machine = Vm::with_writer(&mut vm_buf);
        machine.run(&decoded).expect("vm failed");
    }
    let vm_out = String::from_utf8(vm_buf).expect("utf-8");

    assert_eq!(interp_out, vm_out, "VM output diverged from interpreter");
    interp_out
}

#[test]
fn executes_v08_modules_demo_on_interpreter_vm_and_standalone_exe() {
    let expected = "\
square(7) = 49
clamp(150, 0, 100) = 100
PI = 3.14159
Upper: LIKHA LANGUAGE
Lower: likha language
Replaced: Likha v0.8.0
Slice str: Likha
Slice list: [20, 30, 40]
";

    let out = run_both_engines_from_file(Path::new("examples/v08_modules_demo.src"));
    assert_eq!(out, expected);

    // Also verify standalone native executable bundles imported modules cleanly!
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let ext = Target::host().exe_extension();
    let exe_name = if ext.is_empty() {
        format!("likha_v08_mod_test_{}", std::process::id())
    } else {
        format!("likha_v08_mod_test_{}.{}", std::process::id(), ext)
    };
    let out_exe = std::env::temp_dir().join(exe_name);

    let build = Command::new(likha_bin)
        .args([
            "build",
            "examples/v08_modules_demo.src",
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
fn detects_circular_imports_and_deduplicates_diamond_imports() {
    let base = std::env::temp_dir().join(format!("likha_import_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    // Circular import: a.src -> b.src -> a.src
    let a = base.join("a.src");
    let b = base.join("b.src");
    fs::write(&a, "import \"b.src\"\n").unwrap();
    fs::write(&b, "import \"a.src\"\n").unwrap();
    let err = load_file_with_imports(&a).unwrap_err();
    assert!(err.message.contains("Circular import"));

    // Diamond import: top -> left, right; both -> shared (shared executes once)
    let shared = base.join("shared.src");
    let left = base.join("left.src");
    let right = base.join("right.src");
    let top = base.join("top.src");
    fs::write(&shared, "let count = 1\nprint(\"shared\")\n").unwrap();
    fs::write(&left, "import \"shared\"\ncount += 10\n").unwrap();
    fs::write(&right, "import \"shared\"\ncount += 100\n").unwrap();
    fs::write(&top, "import \"left\"\nimport \"right\"\nprint(count)\n").unwrap();

    let out = run_both_engines_from_file(&top);
    let _ = fs::remove_dir_all(&base);
    assert_eq!(out, "shared\n111\n");
}

#[test]
fn supports_file_io_env_and_cli_args_in_standalone_exe() {
    let base = std::env::temp_dir().join(format!("likha_io_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    let data_file = base.join("note.txt");
    let data_path_lit = data_file.to_string_lossy().replace('\\', "/");

    let script = format!(
        "\
let path = \"{}\"
print(file_exists(path))
write_file(path, \"Likha File IO\")
print(file_exists(path))
print(read_file(path))
print(env_get(\"LIKHA_MISSING_TEST_VAR_XYZ\"))
print(slice(\"abcdef\", -3))
try:
    read_file(\"{}/does_not_exist.txt\")
catch e:
    print(\"missing caught\")
",
        data_path_lit,
        base.to_string_lossy().replace('\\', "/")
    );

    let tokens = Lexer::new(&script).scan_tokens().unwrap();
    let program = Parser::new(tokens).parse().unwrap();

    // Run on Interpreter
    let mut interp_buf = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut interp_buf);
        interp.execute(&program).unwrap();
    }
    let _ = fs::remove_file(&data_file);

    // Run on VM
    let module = Compiler::new(CompileOptions::default())
        .compile(&program)
        .unwrap();
    let mut vm_buf = Vec::new();
    {
        let mut machine = Vm::with_writer(&mut vm_buf);
        machine.run(&module).unwrap();
    }

    let expected = "false\ntrue\nLikha File IO\nnull\ndef\nmissing caught\n";
    assert_eq!(String::from_utf8(interp_buf).unwrap(), expected);
    assert_eq!(String::from_utf8(vm_buf).unwrap(), expected);

    // Verify args() inside a real standalone executable!
    let args_src = base.join("echo_args.src");
    fs::write(&args_src, "print(join(args(), \",\"))\n").unwrap();

    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let ext = Target::host().exe_extension();
    let exe_name = if ext.is_empty() {
        "echo_args"
    } else {
        "echo_args.exe"
    };
    let out_exe = base.join(exe_name);

    let build = Command::new(likha_bin)
        .args(["build"])
        .arg(&args_src)
        .args(["--emit", "exe", "-o"])
        .arg(&out_exe)
        .output()
        .expect("build failed");
    assert!(build.status.success());

    let run = Command::new(&out_exe)
        .args(["hello", "likha", "v0.8"])
        .output()
        .expect("run failed");
    let _ = fs::remove_dir_all(&base);

    assert!(run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "hello,likha,v0.8"
    );
}
