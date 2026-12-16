use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use likha::lsp::analysis::DocumentAnalysis;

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

fn run_likha(cwd: &Path, home: &Path, registry: &Path, args: &[&str]) -> std::process::Output {
    Command::new(likha_bin())
        .current_dir(cwd)
        .env("LIKHA_HOME", home)
        .env("LIKHA_REGISTRY", registry)
        .args(args)
        .output()
        .expect("failed to execute likha binary")
}

#[test]
fn publish_add_install_update_remove_and_run_across_all_engines() {
    let root = unique_temp_dir("likha_m3_e2e");
    let home = root.join("home");
    let registry = root.join("registry");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&registry).unwrap();

    // 1. Scaffold and publish `core_math` v1.0.0 using `likha init --lib` + `likha publish`
    let init_lib = run_likha(&root, &home, &registry, &["init", "--lib", "core_math"]);
    assert!(
        init_lib.status.success(),
        "init --lib failed: {}",
        String::from_utf8_lossy(&init_lib.stderr)
    );
    let core_dir = root.join("core_math");
    fs::write(
        core_dir.join("likha.toml"),
        "[package]\nname = \"core_math\"\nversion = \"1.0.0\"\nentry = \"src/lib.src\"\nlikha = \">=1.0.0\"\n",
    )
    .unwrap();
    fs::write(
        core_dir.join("src/lib.src"),
        "fn add(a, b):\n    return a + b\n\nfn tag():\n    return \"v1.0.0\"\n",
    )
    .unwrap();
    let pub_core = run_likha(&core_dir, &home, &registry, &["publish"]);
    assert!(
        pub_core.status.success(),
        "publish core_math failed: {}",
        String::from_utf8_lossy(&pub_core.stderr)
    );

    // 2. Create and publish `stats_lib` v1.0.0 depending transitively on `core_math = "^1.0.0"`
    let stats_dir = root.join("stats_lib");
    fs::create_dir_all(stats_dir.join("src")).unwrap();
    fs::write(
        stats_dir.join("likha.toml"),
        "[package]\nname = \"stats_lib\"\nversion = \"1.0.0\"\nentry = \"src/lib.src\"\nlikha = \">=1.0.0\"\n\n[dependencies]\ncore_math = \"^1.0.0\"\n",
    )
    .unwrap();
    fs::write(
        stats_dir.join("src/lib.src"),
        "import core_math\n\nfn sum_pair(a, b):\n    return core_math.add(a, b)\n\nfn core_version():\n    return core_math.tag()\n",
    )
    .unwrap();
    let pub_stats = run_likha(&stats_dir, &home, &registry, &["publish"]);
    assert!(
        pub_stats.status.success(),
        "publish stats_lib failed: {}",
        String::from_utf8_lossy(&pub_stats.stderr)
    );

    // 3. Create consumer app, add `stats_lib`, and verify local + external imports work together
    let app_dir = root.join("my_app");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::write(
        app_dir.join("likha.toml"),
        "[package]\nname = \"my_app\"\nversion = \"0.1.0\"\nentry = \"src/main.src\"\n",
    )
    .unwrap();
    fs::write(
        app_dir.join("src/local_helper.src"),
        "fn prefix(s):\n    return \"RES=\" + str(s)\n",
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.src"),
        "import stats_lib as st\nimport \"./local_helper.src\" as lh\n\nprint(lh.prefix(st.sum_pair(19, 23)))\nprint(st.core_version())\n",
    )
    .unwrap();

    let add_out = run_likha(&app_dir, &home, &registry, &["add", "stats_lib"]);
    assert!(
        add_out.status.success(),
        "likha add failed: {}",
        String::from_utf8_lossy(&add_out.stderr)
    );
    assert!(app_dir.join("likha.lock").is_file());
    assert!(app_dir
        .join(".likha/packages/stats_lib/src/lib.src")
        .is_file());
    assert!(app_dir
        .join(".likha/packages/core_math/src/lib.src")
        .is_file());
    assert!(home
        .join("cache/packages/core_math/1.0.0/src/lib.src")
        .is_file());

    // 4. Verify `likha check`, Interpreter, VM, and Standalone Native `.exe` produce identical output
    let check = run_likha(&app_dir, &home, &registry, &["check"]);
    assert!(
        check.status.success(),
        "likha check failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );
    let run_interp = run_likha(&app_dir, &home, &registry, &["run"]);
    let run_vm = run_likha(&app_dir, &home, &registry, &["run", "--vm", "--release"]);
    assert!(
        run_interp.status.success(),
        "interp failed: {}",
        String::from_utf8_lossy(&run_interp.stderr)
    );
    assert!(
        run_vm.status.success(),
        "vm failed: {}",
        String::from_utf8_lossy(&run_vm.stderr)
    );
    let expected = "RES=42\nv1.0.0\n";
    assert_eq!(
        String::from_utf8_lossy(&run_interp.stdout).replace("\r\n", "\n"),
        expected
    );
    assert_eq!(
        String::from_utf8_lossy(&run_vm.stdout).replace("\r\n", "\n"),
        expected
    );

    let exe_path = root.join(if cfg!(windows) {
        "my_app_out.exe"
    } else {
        "my_app_out"
    });
    let build_exe = run_likha(
        &app_dir,
        &home,
        &registry,
        &[
            "build",
            "--emit",
            "exe",
            "--release",
            "-o",
            exe_path.to_str().unwrap(),
        ],
    );
    assert!(
        build_exe.status.success(),
        "build exe failed: {}",
        String::from_utf8_lossy(&build_exe.stderr)
    );
    let run_exe = Command::new(&exe_path).output().unwrap();
    assert!(run_exe.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run_exe.stdout).replace("\r\n", "\n"),
        expected
    );

    // 5. Publish core_math 1.1.0 -> `likha install --frozen` stays on 1.0.0, `likha update` upgrades to 1.1.0
    fs::write(
        core_dir.join("likha.toml"),
        "[package]\nname = \"core_math\"\nversion = \"1.1.0\"\nentry = \"src/lib.src\"\nlikha = \">=1.0.0\"\n",
    )
    .unwrap();
    fs::write(
        core_dir.join("src/lib.src"),
        "fn add(a, b):\n    return a + b\n\nfn tag():\n    return \"v1.1.0\"\n",
    )
    .unwrap();
    assert!(run_likha(&core_dir, &home, &registry, &["publish"])
        .status
        .success());

    // Delete local `.likha/packages` and reproduce exact locked 1.0.0 with `--frozen`
    fs::remove_dir_all(app_dir.join(".likha")).unwrap();
    let frozen = run_likha(&app_dir, &home, &registry, &["install", "--frozen"]);
    assert!(
        frozen.status.success(),
        "install --frozen failed: {}",
        String::from_utf8_lossy(&frozen.stderr)
    );
    let run_locked = run_likha(&app_dir, &home, &registry, &["run"]);
    assert_eq!(
        String::from_utf8_lossy(&run_locked.stdout).replace("\r\n", "\n"),
        "RES=42\nv1.0.0\n"
    );

    // Update upgrades core_math to 1.1.0
    let upd = run_likha(&app_dir, &home, &registry, &["update"]);
    assert!(
        upd.status.success(),
        "update failed: {}",
        String::from_utf8_lossy(&upd.stderr)
    );
    let run_updated = run_likha(&app_dir, &home, &registry, &["run"]);
    assert_eq!(
        String::from_utf8_lossy(&run_updated.stdout).replace("\r\n", "\n"),
        "RES=42\nv1.1.0\n"
    );

    // 6. Remove `stats_lib` and confirm both direct and unused transitive packages are pruned
    let rem = run_likha(&app_dir, &home, &registry, &["remove", "stats_lib"]);
    assert!(
        rem.status.success(),
        "remove failed: {}",
        String::from_utf8_lossy(&rem.stderr)
    );
    assert!(!app_dir.join(".likha/packages/stats_lib").exists());
    assert!(!app_dir.join(".likha/packages/core_math").exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn detects_tampered_package_integrity_against_lockfile() {
    let root = unique_temp_dir("likha_m3_integrity");
    let home = root.join("home");
    let registry = root.join("registry");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&registry).unwrap();

    let lib_dir = root.join("safe_lib");
    fs::create_dir_all(lib_dir.join("src")).unwrap();
    fs::write(
        lib_dir.join("likha.toml"),
        "[package]\nname = \"safe_lib\"\nversion = \"1.0.0\"\nentry = \"src/lib.src\"\n",
    )
    .unwrap();
    fs::write(lib_dir.join("src/lib.src"), "fn value():\n    return 99\n").unwrap();
    assert!(run_likha(&lib_dir, &home, &registry, &["publish"])
        .status
        .success());

    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::write(
        app_dir.join("likha.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.src\"\n",
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.src"),
        "import safe_lib\nprint(safe_lib.value())\n",
    )
    .unwrap();
    assert!(run_likha(&app_dir, &home, &registry, &["add", "safe_lib"])
        .status
        .success());

    // Tamper with installed package file after locking
    fs::write(
        app_dir.join(".likha/packages/safe_lib/src/lib.src"),
        "fn value():\n    return 666\n",
    )
    .unwrap();

    let tampered_run = run_likha(&app_dir, &home, &registry, &["run"]);
    assert!(
        !tampered_run.status.success(),
        "expected integrity check failure on tampered package"
    );
    let stderr = String::from_utf8_lossy(&tampered_run.stderr);
    assert!(
        stderr.contains("Integrity check failed"),
        "expected integrity failure message, got: {}",
        stderr
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rejects_incompatible_likha_version_conflicts_and_circular_dependencies() {
    let root = unique_temp_dir("likha_m3_validation");
    let home = root.join("home");
    let registry = root.join("registry");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&registry).unwrap();

    // 1. Incompatible Likha runtime requirement (`likha = "^9.0.0"`)
    let future_pkg = root.join("future_pkg");
    fs::create_dir_all(future_pkg.join("src")).unwrap();
    fs::write(
        future_pkg.join("likha.toml"),
        "[package]\nname = \"future_pkg\"\nversion = \"1.0.0\"\nentry = \"src/lib.src\"\nlikha = \"^9.0.0\"\n",
    )
    .unwrap();
    fs::write(future_pkg.join("src/lib.src"), "fn hi():\n    return 1\n").unwrap();

    let app_dir = root.join("app_compat");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::write(
        app_dir.join("likha.toml"),
        "[package]\nname = \"app_compat\"\nversion = \"0.1.0\"\nentry = \"src/main.src\"\n",
    )
    .unwrap();
    fs::write(app_dir.join("src/main.src"), "print(1)\n").unwrap();

    let add_future = run_likha(
        &app_dir,
        &home,
        &registry,
        &["add", "--path", "../future_pkg"],
    );
    assert!(!add_future.status.success());
    let stderr_future = String::from_utf8_lossy(&add_future.stderr);
    assert!(
        stderr_future.contains("requires Likha ^9.0.0"),
        "stderr: {}",
        stderr_future
    );

    // 2. Diamond version conflict (`pkg_a` -> `shared ^1.0.0`, `pkg_b` -> `shared ^2.0.0`)
    for ver in ["1.0.0", "2.0.0"] {
        let sdir = root.join(format!("shared_{}", ver));
        fs::create_dir_all(sdir.join("src")).unwrap();
        fs::write(
            sdir.join("likha.toml"),
            format!(
                "[package]\nname = \"shared\"\nversion = \"{}\"\nentry = \"src/lib.src\"\n",
                ver
            ),
        )
        .unwrap();
        fs::write(sdir.join("src/lib.src"), "fn v():\n    return 1\n").unwrap();
        assert!(run_likha(&sdir, &home, &registry, &["publish"])
            .status
            .success());
    }
    for (name, req) in [("pkg_a", "^1.0.0"), ("pkg_b", "^2.0.0")] {
        let pdir = root.join(name);
        fs::create_dir_all(pdir.join("src")).unwrap();
        fs::write(
            pdir.join("likha.toml"),
            format!(
                "[package]\nname = \"{}\"\nversion = \"1.0.0\"\nentry = \"src/lib.src\"\n\n[dependencies]\nshared = \"{}\"\n",
                name, req
            ),
        )
        .unwrap();
        fs::write(pdir.join("src/lib.src"), "import shared\n").unwrap();
        assert!(run_likha(&pdir, &home, &registry, &["publish"])
            .status
            .success());
    }
    let conflict_app = root.join("conflict_app");
    fs::create_dir_all(conflict_app.join("src")).unwrap();
    fs::write(
        conflict_app.join("likha.toml"),
        "[package]\nname = \"conflict_app\"\nversion = \"0.1.0\"\nentry = \"src/main.src\"\n\n[dependencies]\npkg_a = \"^1.0.0\"\npkg_b = \"^1.0.0\"\n",
    )
    .unwrap();
    fs::write(conflict_app.join("src/main.src"), "print(1)\n").unwrap();

    let conflict_res = run_likha(&conflict_app, &home, &registry, &["install"]);
    assert!(!conflict_res.status.success());
    let stderr_conflict = String::from_utf8_lossy(&conflict_res.stderr);
    assert!(
        stderr_conflict.contains("Version conflict"),
        "stderr: {}",
        stderr_conflict
    );

    // 3. Circular package dependency (`cycle_a` -> `cycle_b` -> `cycle_a`)
    let ca = root.join("cycle_a");
    let cb = root.join("cycle_b");
    fs::create_dir_all(ca.join("src")).unwrap();
    fs::create_dir_all(cb.join("src")).unwrap();
    fs::write(
        ca.join("likha.toml"),
        "[package]\nname = \"cycle_a\"\nversion = \"1.0.0\"\nentry = \"src/lib.src\"\n\n[dependencies]\ncycle_b = { path = \"../cycle_b\" }\n",
    )
    .unwrap();
    fs::write(ca.join("src/lib.src"), "fn a():\n    return 1\n").unwrap();
    fs::write(
        cb.join("likha.toml"),
        "[package]\nname = \"cycle_b\"\nversion = \"1.0.0\"\nentry = \"src/lib.src\"\n\n[dependencies]\ncycle_a = { path = \"../cycle_a\" }\n",
    )
    .unwrap();
    fs::write(cb.join("src/lib.src"), "fn b():\n    return 2\n").unwrap();

    let cycle_res = run_likha(&ca, &home, &registry, &["install"]);
    assert!(!cycle_res.status.success());
    let stderr_cycle = String::from_utf8_lossy(&cycle_res.stderr);
    assert!(
        stderr_cycle.contains("Circular package dependency"),
        "stderr: {}",
        stderr_cycle
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn path_dependency_works_with_cli_and_lsp_analysis() {
    let root = unique_temp_dir("likha_m3_path_lsp");
    let home = root.join("home");
    let registry = root.join("registry");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&registry).unwrap();

    let utils_dir = root.join("text_utils");
    fs::create_dir_all(utils_dir.join("src")).unwrap();
    fs::write(
        utils_dir.join("likha.toml"),
        "[package]\nname = \"text_utils\"\nversion = \"0.3.0\"\nentry = \"src/lib.src\"\n",
    )
    .unwrap();
    fs::write(
        utils_dir.join("src/lib.src"),
        "fn shout(msg):\n    return upper(msg) + \"!\"\n",
    )
    .unwrap();

    let app_dir = root.join("consumer");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::write(
        app_dir.join("likha.toml"),
        "[package]\nname = \"consumer\"\nversion = \"0.1.0\"\nentry = \"src/main.src\"\n",
    )
    .unwrap();
    let main_src = "import text_utils\nprint(text_utils.shout(\"likha\"))\n";
    let main_path = app_dir.join("src/main.src");
    fs::write(&main_path, main_src).unwrap();

    let add_path = run_likha(
        &app_dir,
        &home,
        &registry,
        &["add", "--path", "../text_utils"],
    );
    assert!(
        add_path.status.success(),
        "add --path failed: {}",
        String::from_utf8_lossy(&add_path.stderr)
    );

    let run_out = run_likha(&app_dir, &home, &registry, &["run"]);
    assert!(run_out.status.success());
    assert_eq!(String::from_utf8_lossy(&run_out.stdout).trim(), "LIKHA!");

    // Verify LSP DocumentAnalysis resolves `import text_utils` with zero diagnostics & dot exports
    let uri = format!(
        "file:///{}",
        main_path
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );
    let analysis = DocumentAnalysis::analyze(&uri, main_src);
    assert!(
        analysis.diagnostics.is_empty(),
        "unexpected LSP diagnostics: {:?}",
        analysis.diagnostics
    );
    let exports = analysis
        .module_exports
        .get("text_utils")
        .expect("expected LSP module_exports for text_utils");
    assert!(
        exports.iter().any(|s| s.name == "shout"),
        "expected 'shout' export in LSP analysis: {:?}",
        exports
    );

    let _ = fs::remove_dir_all(&root);
}
