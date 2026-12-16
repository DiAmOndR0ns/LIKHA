use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path);
        } else {
            fs::copy(&src_path, &dst_path).unwrap();
        }
    }
}

fn run_cli(
    cwd: &Path,
    env_pairs: &[(&str, &str)],
    use_vm: bool,
    script: Option<&str>,
    app_args: &[&str],
) -> String {
    let mut cmd = Command::new(likha_bin());
    cmd.current_dir(cwd);
    for (k, v) in env_pairs {
        cmd.env(k, v);
    }
    cmd.arg("run");
    if use_vm {
        cmd.arg("--vm").arg("--release");
    }
    if let Some(path) = script {
        cmd.arg(path);
    }
    cmd.arg("--");
    cmd.args(app_args);

    let out = cmd.output().expect("failed to run likha");
    assert!(
        out.status.success(),
        "likha failed (vm={}) args={:?}\nstdout:\n{}\nstderr:\n{}",
        use_vm,
        app_args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

#[test]
fn task_manager_real_world_crud_package_dep_and_parity() {
    let root = unique_temp_dir("likha_v21_m1_tasks");
    let project_dir = root.join("task_manager");
    let likha_home = root.join("home");
    let likha_registry = root.join("registry");
    fs::create_dir_all(&likha_home).unwrap();
    fs::create_dir_all(&likha_registry).unwrap();
    copy_dir_recursive(Path::new("examples/task_manager"), &project_dir);

    // Install local path dependency `task_validation` from `likha.toml`.
    let install_out = Command::new(likha_bin())
        .current_dir(&project_dir)
        .env("LIKHA_HOME", &likha_home)
        .env("LIKHA_REGISTRY", &likha_registry)
        .arg("install")
        .output()
        .expect("failed to run likha install");
    assert!(
        install_out.status.success(),
        "likha install failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&install_out.stdout),
        String::from_utf8_lossy(&install_out.stderr)
    );

    let run_workflow = |use_vm: bool, suffix: &str| -> (Vec<String>, String) {
        let store_path = root.join(format!("tasks_{}.json", suffix));
        let report_path = root.join(format!("report_{}.md", suffix));
        let corrupt_path = root.join(format!("corrupt_{}.json", suffix));
        fs::write(&corrupt_path, "{broken json").unwrap();

        let store_str = store_path.to_string_lossy().to_string();
        let report_str = report_path.to_string_lossy().to_string();
        let corrupt_str = corrupt_path.to_string_lossy().to_string();
        let home_str = likha_home.to_string_lossy().to_string();
        let env_vars = [
            ("LIKHA_TASK_DB", store_str.as_str()),
            ("LIKHA_HOME", home_str.as_str()),
        ];

        let mut logs = vec![
            run_cli(
                &project_dir,
                &env_vars,
                use_vm,
                None,
                &["add", "Ship v2.1", "high"],
            ),
            run_cli(
                &project_dir,
                &env_vars,
                use_vm,
                None,
                &["add", "Write docs"],
            ),
            run_cli(
                &project_dir,
                &env_vars,
                use_vm,
                None,
                &["add", "Refactor parser", "low"],
            ),
            // Input validation errors
            run_cli(&project_dir, &env_vars, use_vm, None, &["add", "   "]),
            run_cli(
                &project_dir,
                &env_vars,
                use_vm,
                None,
                &["add", "Bad prio", "urgent"],
            ),
            // Complete, filter via closures, update, stats, export, delete
            run_cli(&project_dir, &env_vars, use_vm, None, &["done", "1"]),
            run_cli(&project_dir, &env_vars, use_vm, None, &["done", "999"]),
            run_cli(&project_dir, &env_vars, use_vm, None, &["list", "done"]),
            run_cli(&project_dir, &env_vars, use_vm, None, &["list", "pending"]),
            run_cli(
                &project_dir,
                &env_vars,
                use_vm,
                None,
                &["update", "2", "Write v2.1 docs", "high"],
            ),
            run_cli(&project_dir, &env_vars, use_vm, None, &["stats"]),
            run_cli(
                &project_dir,
                &env_vars,
                use_vm,
                None,
                &["export", &report_str],
            )
            .replace(&report_str, "<REPORT>"),
            run_cli(&project_dir, &env_vars, use_vm, None, &["delete", "3"]),
            run_cli(&project_dir, &env_vars, use_vm, None, &["list"]),
        ];

        // Corrupt store recovery check (must print ERROR gracefully without crashing)
        let corrupt_env = [
            ("LIKHA_TASK_DB", corrupt_str.as_str()),
            ("LIKHA_HOME", home_str.as_str()),
        ];
        logs.push(
            run_cli(&project_dir, &corrupt_env, use_vm, None, &["list"])
                .replace(&corrupt_str, "<CORRUPT>"),
        );

        let exported_md = fs::read_to_string(&report_path)
            .expect("exported report missing")
            .replace("\r\n", "\n");
        (logs, exported_md)
    };

    let (interp_logs, interp_md) = run_workflow(false, "interp");
    let (vm_logs, vm_md) = run_workflow(true, "vm");

    assert_eq!(
        interp_logs, vm_logs,
        "Task Manager CLI outputs diverged between Interpreter and VM"
    );
    assert_eq!(
        interp_md, vm_md,
        "Task Manager Markdown export diverged between Interpreter and VM"
    );

    assert!(interp_logs[0].contains("ADDED: #1 [ ] (HIGH) Ship v2.1"));
    assert!(interp_logs[1].contains("ADDED: #2 [ ] (MEDIUM) Write docs"));
    assert!(interp_logs[3].contains("ERROR: Task title cannot be empty."));
    assert!(interp_logs[4].contains("ERROR: Invalid priority 'urgent'"));
    assert!(interp_logs[5].contains("DONE: #1 [x] (HIGH) Ship v2.1"));
    assert!(interp_logs[6].contains("ERROR: Task #999 not found."));
    assert!(interp_logs[7].contains("#1 [x] (HIGH) Ship v2.1"));
    assert!(!interp_logs[7].contains("#2"));
    assert!(interp_logs[8].contains("#2 [ ] (MEDIUM) Write docs"));
    assert!(interp_logs[9].contains("UPDATED: #2 [ ] (HIGH) Write v2.1 docs"));
    assert!(interp_logs[10].contains("STATS: total=3 completed=1 pending=2 high=2 medium=0 low=1"));
    assert!(interp_logs[11].contains("EXPORTED: 3 task(s)"));
    assert!(interp_logs[12].contains("DELETED: #3"));
    assert!(!interp_logs[13].contains("#3"));
    assert!(interp_logs[14].contains("ERROR: Corrupt JSON"));
    assert!(interp_md.contains("# Task Manager Report"));
    assert!(interp_md.contains("- #1 [x] (HIGH) Ship v2.1"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn student_manager_sqlite_crud_transactions_and_parity() {
    let root = unique_temp_dir("likha_v21_m1_students");
    let project_dir = Path::new("examples/student_manager");

    let good_batch = root.join("good_batch.json");
    fs::write(
        &good_batch,
        r#"[
            {"name": "Lia Santos", "course": "BSCS", "year_level": 3, "gpa": 3.9},
            {"name": "Paolo Diaz", "course": "BSIT", "year_level": 2, "gpa": 2.8}
        ]"#,
    )
    .unwrap();

    let bad_batch = root.join("bad_batch.json");
    fs::write(
        &bad_batch,
        r#"[
            {"name": "Should Rollback", "course": "BSCS", "year_level": 1, "gpa": 3.5},
            {"name": "Invalid GPA Row", "course": "BSCS", "year_level": 1, "gpa": 9.9}
        ]"#,
    )
    .unwrap();

    let good_str = good_batch.to_string_lossy().to_string();
    let bad_str = bad_batch.to_string_lossy().to_string();

    let run_workflow = |use_vm: bool, suffix: &str| -> (Vec<String>, String) {
        let db_file = root.join(format!("students_{}.db", suffix));
        let export_file = root.join(format!("students_export_{}.json", suffix));
        let db_uri = format!("sqlite://{}", db_file.to_string_lossy().replace('\\', "/"));
        let export_str = export_file.to_string_lossy().to_string();
        let env_vars = [("LIKHA_STUDENT_MANAGER_DB", db_uri.as_str())];

        let logs = vec![
            run_cli(
                project_dir,
                &env_vars,
                use_vm,
                None,
                &["add", "Ana Cruz", "bscs", "2", "3.8"],
            ),
            // Validation errors
            run_cli(
                project_dir,
                &env_vars,
                use_vm,
                None,
                &["add", "Bad Year", "BSCS", "9", "3.0"],
            ),
            run_cli(
                project_dir,
                &env_vars,
                use_vm,
                None,
                &["add", "Bad GPA", "BSCS", "2", "4.5"],
            ),
            // Atomic bulk import (success)
            run_cli(
                project_dir,
                &env_vars,
                use_vm,
                None,
                &["bulk-import", &good_str],
            ),
            // Atomic bulk import (fails on row 2 -> row 1 must roll back!)
            run_cli(
                project_dir,
                &env_vars,
                use_vm,
                None,
                &["bulk-import", &bad_str],
            ),
            // Query, search, update, stats, export, delete
            run_cli(project_dir, &env_vars, use_vm, None, &["list"]),
            run_cli(project_dir, &env_vars, use_vm, None, &["search", "BSCS"]),
            run_cli(
                project_dir,
                &env_vars,
                use_vm,
                None,
                &["update", "3", "Paolo Diaz", "BSIT", "3", "3.5"],
            ),
            run_cli(project_dir, &env_vars, use_vm, None, &["stats"]),
            run_cli(
                project_dir,
                &env_vars,
                use_vm,
                None,
                &["export", &export_str],
            )
            .replace(&export_str, "<EXPORT>"),
            run_cli(project_dir, &env_vars, use_vm, None, &["delete", "1"]),
            run_cli(project_dir, &env_vars, use_vm, None, &["get", "1"]),
        ];

        let exported_json = fs::read_to_string(&export_file)
            .expect("exported JSON missing")
            .replace("\r\n", "\n");
        (logs, exported_json)
    };

    let (interp_logs, interp_json) = run_workflow(false, "interp");
    let (vm_logs, vm_json) = run_workflow(true, "vm");

    assert_eq!(
        interp_logs, vm_logs,
        "Student Manager CLI outputs diverged between Interpreter and VM"
    );
    assert_eq!(
        interp_json, vm_json,
        "Student Manager JSON export diverged between Interpreter and VM"
    );

    assert!(interp_logs[0].contains("CREATED: #1 Ana Cruz | BSCS Y2 | GPA=3.8 (Dean's List)"));
    assert!(interp_logs[1].contains("ERROR: Year level must be an integer between 1 and 6."));
    assert!(interp_logs[2].contains("ERROR: GPA must be a number between 0.0 and 4.0."));
    assert!(interp_logs[3].contains("IMPORTED: 2 student(s)"));
    assert!(interp_logs[4].contains("transaction rolled back"));
    // Rollback verified: "Should Rollback" must NOT appear in list!
    assert!(!interp_logs[5].contains("Should Rollback"));
    assert!(interp_logs[5].contains("#1 Ana Cruz"));
    assert!(interp_logs[5].contains("#2 Lia Santos"));
    assert!(interp_logs[5].contains("#3 Paolo Diaz"));
    assert!(interp_logs[6].contains("#2 Lia Santos"));
    assert!(!interp_logs[6].contains("#3 Paolo Diaz"));
    assert!(interp_logs[7].contains("UPDATED: #3 Paolo Diaz | BSIT Y3 | GPA=3.5 (Dean's List)"));
    assert!(interp_logs[8].contains("STATS: total=3 honors=3"));
    assert!(interp_logs[8].contains("courses=BSCS=2,BSIT=1"));
    assert!(interp_logs[9].contains("EXPORTED: 3 student(s)"));
    assert!(interp_logs[10].contains("DELETED: #1"));
    assert!(interp_logs[11].contains("ERROR: Student #1 not found."));
    assert!(interp_json.contains("\"Lia Santos\""));

    let _ = fs::remove_dir_all(&root);
}

fn pick_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn send_http(addr: &str, child: &mut Child, method: &str, path: &str, body: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stream = loop {
        if let Ok(Some(status)) = child.try_wait() {
            panic!("student_api exited early with status {:?}", status);
        }
        match TcpStream::connect(addr) {
            Ok(s) => break s,
            Err(e) => {
                if Instant::now() > deadline {
                    panic!("Timed out connecting to {}: {}", addr, e);
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut response = Vec::new();
    match stream.read_to_end(&mut response) {
        Ok(_) => {}
        Err(e) if !response.is_empty() && e.kind() == std::io::ErrorKind::ConnectionReset => {}
        Err(e) => panic!("failed reading HTTP response: {}", e),
    }
    String::from_utf8_lossy(&response).to_string()
}

#[test]
fn student_api_rest_validation_and_error_handling_parity() {
    let root = unique_temp_dir("likha_v21_m1_api");

    let run_validation_pass = |use_vm: bool, suffix: &str| -> Vec<String> {
        let port = pick_free_port();
        let addr = format!("127.0.0.1:{}", port);
        let db_file = root.join(format!("api_{}.db", suffix));
        let db_uri = format!("sqlite://{}", db_file.to_string_lossy().replace('\\', "/"));

        let mut cmd = Command::new(likha_bin());
        cmd.arg("run");
        if use_vm {
            cmd.arg("--vm").arg("--release");
        }
        cmd.arg("examples/student_api/src/main.src")
            .env("LIKHA_ADDR", &addr)
            .env("LIKHA_DB_URI", &db_uri)
            .env("LIKHA_MAX_REQUESTS", "5")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().expect("failed to spawn student_api");

        let responses = vec![
            // 1. Malformed JSON body -> 400
            send_http(&addr, &mut child, "POST", "/students", "{not-json"),
            // 2. Missing required `course` -> 400
            send_http(&addr, &mut child, "POST", "/students", r#"{"name":"Ana"}"#),
            // 3. Invalid GPA (> 5.0) -> 400
            send_http(
                &addr,
                &mut child,
                "POST",
                "/students",
                r#"{"name":"Ana","course":"BSCS","year_level":2,"gpa":9.5}"#,
            ),
            // 4. Invalid non-numeric student ID -> 400
            send_http(&addr, &mut child, "GET", "/students/abc", ""),
            // 5. Missing student ID -> 404
            send_http(&addr, &mut child, "GET", "/students/404", ""),
        ];

        let out = child.wait_with_output().expect("student_api wait failed");
        assert!(
            out.status.success(),
            "student_api failed (vm={}): {}",
            use_vm,
            String::from_utf8_lossy(&out.stderr)
        );
        responses
    };

    let interp_resps = run_validation_pass(false, "interp");
    let vm_resps = run_validation_pass(true, "vm");

    assert_eq!(
        interp_resps, vm_resps,
        "Student REST API validation responses diverged between Interpreter and VM"
    );
    assert!(interp_resps[0].starts_with("HTTP/1.1 400"));
    assert!(interp_resps[0].contains("Invalid JSON body"));
    assert!(interp_resps[1].starts_with("HTTP/1.1 400"));
    assert!(interp_resps[1].contains("Field 'course' is required"));
    assert!(interp_resps[2].starts_with("HTTP/1.1 400"));
    assert!(interp_resps[2].contains("Field 'gpa' must be between 0.0 and 5.0."));
    assert!(interp_resps[3].starts_with("HTTP/1.1 400"));
    assert!(interp_resps[3].contains("Student ID must be a positive integer."));
    assert!(interp_resps[4].starts_with("HTTP/1.1 404"));
    assert!(interp_resps[4].contains("Student not found."));

    let _ = fs::remove_dir_all(&root);
}
