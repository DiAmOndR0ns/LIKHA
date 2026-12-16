use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use likha::formatter::format_source;
use likha::target::Target;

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

fn run_cmd(cwd: &Path, home: &Path, args: &[&str]) -> String {
    let out = Command::new(likha_bin())
        .current_dir(cwd)
        .env("LIKHA_HOME", home)
        .args(args)
        .output()
        .expect("failed to spawn likha");
    assert!(
        out.status.success(),
        "likha {:?} failed:\nstdout:\n{}\nstderr:\n{}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

#[test]
fn clean_new_developer_workflow_from_init_to_standalone_exe_and_packages() {
    // Simulates a new developer in an isolated temp workspace with no repo source access
    let root = unique_temp_dir("likha_v21_m9_clean_dev");
    let home = root.join("likha_home");
    fs::create_dir_all(&home).unwrap();

    // 1. Verify --version and --help
    let version = run_cmd(&root, &home, &["--version"]);
    assert_eq!(
        version.trim(),
        format!("Likha v{}", env!("CARGO_PKG_VERSION"))
    );
    let help = run_cmd(&root, &home, &["--help"]);
    assert!(help.contains("likha run"));
    assert!(help.contains("likha bench"));
    assert!(help.contains("likha fmt"));

    // 2. Initialize a new project and verify scaffolded checks
    let _ = run_cmd(&root, &home, &["init", "starter_app"]);
    let app_dir = root.join("starter_app");
    assert!(app_dir.join("likha.toml").is_file());
    let _ = run_cmd(&app_dir, &home, &["check"]);

    // 3. Create a reusable library package, add it, import it, run, compile, and remove it
    let _ = run_cmd(&root, &home, &["init", "--lib", "greeter_lib"]);
    let lib_dir = root.join("greeter_lib");
    fs::write(
        lib_dir.join("src/lib.src"),
        "fn greet(who):\n    return \"Mabuhay, \" + who + \"!\"\n",
    )
    .unwrap();

    let _ = run_cmd(
        &app_dir,
        &home,
        &["add", "greeter_lib", "--path", "../greeter_lib"],
    );
    assert!(app_dir.join("likha.lock").is_file());

    let demo_src = app_dir.join("src/cli_demo.src");
    fs::write(
        &demo_src,
        "import greeter_lib\n\nlet cli = args()\nlet target = \"World\"\nif len(cli) > 0:\n    target = cli[0]\nprint(greeter_lib.greet(target))\n",
    )
    .unwrap();

    // Format check + idempotence
    let _ = run_cmd(&app_dir, &home, &["fmt", "src/cli_demo.src"]);
    let _ = run_cmd(&app_dir, &home, &["fmt", "--check", "src/cli_demo.src"]);

    // Run on Interpreter & VM with forwarded CLI args
    let interp_out = run_cmd(&app_dir, &home, &["run", "src/cli_demo.src", "--", "Likha"]);
    let vm_out = run_cmd(
        &app_dir,
        &home,
        &[
            "run",
            "--vm",
            "--release",
            "src/cli_demo.src",
            "--",
            "Likha",
        ],
    );
    assert_eq!(interp_out, "Mabuhay, Likha!\n");
    assert_eq!(vm_out, "Mabuhay, Likha!\n");

    // Compile to .lbc bytecode and execute
    let _ = run_cmd(
        &app_dir,
        &home,
        &[
            "build",
            "src/cli_demo.src",
            "--release",
            "-o",
            "cli_demo.lbc",
        ],
    );
    let lbc_out = run_cmd(&app_dir, &home, &["run", "cli_demo.lbc", "--", "Bytecode"]);
    assert_eq!(lbc_out, "Mabuhay, Bytecode!\n");

    // Build standalone native executable and execute directly with args
    let ext = Target::host().exe_extension();
    let exe_name = if ext.is_empty() {
        "cli_demo_bin".to_string()
    } else {
        format!("cli_demo_bin.{}", ext)
    };
    let exe_path = app_dir.join(&exe_name);
    let _ = run_cmd(
        &app_dir,
        &home,
        &[
            "build",
            "src/cli_demo.src",
            "--emit",
            "exe",
            "--release",
            "-o",
            &exe_name,
        ],
    );
    let exe_run = Command::new(&exe_path)
        .arg("Native")
        .output()
        .expect("failed to run compiled native executable");
    assert!(exe_run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&exe_run.stdout).replace("\r\n", "\n"),
        "Mabuhay, Native!\n"
    );

    // Remove dependency cleanly
    let _ = run_cmd(&app_dir, &home, &["remove", "greeter_lib"]);
    assert!(!app_dir.join(".likha/packages/greeter_lib").exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn formatter_is_idempotent_across_all_v21_real_world_and_benchmark_sources() {
    let paths = [
        "examples/task_manager/src/main.src",
        "examples/task_manager/src/models.src",
        "examples/task_manager/src/storage.src",
        "examples/task_manager/packages/task_validation/src/lib.src",
        "examples/student_manager/src/main.src",
        "examples/student_manager/src/models.src",
        "examples/student_manager/src/repository.src",
        "examples/student_manager/src/validator.src",
        "examples/benchmarks/01_fibonacci.src",
        "examples/benchmarks/05_json_serde.src",
        "examples/benchmarks/07_sqlite_crud.src",
        "examples/benchmarks/10_llvm_numeric.src",
    ];
    for path in paths {
        let src = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {}", path, e));
        let pass1 = format_source(&src)
            .unwrap_or_else(|e| panic!("format pass 1 failed on {}: {}", path, e));
        let pass2 = format_source(&pass1)
            .unwrap_or_else(|e| panic!("format pass 2 failed on {}: {}", path, e));
        assert_eq!(pass1, pass2, "formatter not idempotent on {}", path);
    }
}

#[test]
fn all_v21_release_deliverables_and_reports_exist() {
    let required = [
        "docs/KNOWN_LIMITATIONS.md",
        "docs/PERFORMANCE_REPORT.md",
        "docs/SECURITY_ASSESSMENT.md",
        "docs/INSTALL_VALIDATION.md",
        "fuzz/Cargo.toml",
        "fuzz/README.md",
        "examples/task_manager/likha.toml",
        "examples/student_manager/likha.toml",
        "CHANGELOG.md",
    ];
    for path in required {
        let p = Path::new(path);
        assert!(p.is_file(), "Missing v2.1 deliverable '{}'", path);
        let content = fs::read_to_string(p).unwrap();
        assert!(
            content.len() > 80,
            "Deliverable '{}' is unexpectedly empty",
            path
        );
    }
    let changelog = fs::read_to_string("CHANGELOG.md").unwrap();
    assert!(changelog.contains("## [2.1.0]"));
}
