use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use likha::target::Target;

fn free_local_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    addr.to_string()
}

fn send_http(addr: &str, raw_request: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stream = loop {
        match TcpStream::connect(addr) {
            Ok(s) => break s,
            Err(e) => {
                if Instant::now() > deadline {
                    panic!("Timed out connecting to {}: {}", addr, e);
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    };
    stream.write_all(raw_request.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).unwrap();
    resp
}

#[test]
fn init_check_run_and_build_scaffolded_backend_project() {
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let workspace = std::env::temp_dir().join(format!("likha_p4_init_{}", std::process::id()));
    let _ = fs::remove_dir_all(&workspace);
    fs::create_dir_all(&workspace).unwrap();

    // 1. Scaffold project via `likha init my-student-api`
    let init_out = Command::new(likha_bin)
        .args(["init", "my-student-api"])
        .current_dir(&workspace)
        .output()
        .expect("likha init failed");
    assert!(
        init_out.status.success(),
        "init stderr: {}",
        String::from_utf8_lossy(&init_out.stderr)
    );

    let proj_dir = workspace.join("my-student-api");
    for rel in [
        "likha.toml",
        ".gitignore",
        "Dockerfile",
        "data/.gitkeep",
        "config/database.src",
        "src/database.src",
        "src/students.src",
        "src/routes.src",
        "src/main.src",
        "public/index.html",
    ] {
        assert!(
            proj_dir.join(rel).exists(),
            "missing scaffolded file {}",
            rel
        );
    }

    // 2. Run `likha check` with NO file argument (auto-discovers likha.toml)
    let check_out = Command::new(likha_bin)
        .args(["check"])
        .current_dir(&proj_dir)
        .output()
        .expect("likha check failed");
    assert!(
        check_out.status.success(),
        "check stderr: {}",
        String::from_utf8_lossy(&check_out.stderr)
    );
    assert!(String::from_utf8_lossy(&check_out.stdout).contains("OK:"));

    // 3. Run `likha run --vm --release` with NO file argument & hit real HTTP+SQLite routes!
    let addr = free_local_addr();
    let child = Command::new(likha_bin)
        .args(["run", "--vm", "--release"])
        .current_dir(&proj_dir)
        .env("LIKHA_ADDR", &addr)
        .env("LIKHA_MAX_REQUESTS", "3")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("likha run failed");

    let body = r#"{"name":"Ronar","course":"BSIT","year_level":3,"gpa":1.25}"#;
    let r1 = send_http(
        &addr,
        &format!(
            "POST /students HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        ),
    );
    assert!(r1.starts_with("HTTP/1.1 201 Created"), "r1: {}", r1);

    let r2 = send_http(&addr, "GET /students HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r2.starts_with("HTTP/1.1 200 OK"), "r2: {}", r2);
    assert!(r2.contains(r#""name":"Ronar""#), "r2: {}", r2);

    let r3 = send_http(
        &addr,
        "GET / HTTP/1.1\r\nHost: localhost\r\nAccept: text/html\r\n\r\n",
    );
    assert!(r3.starts_with("HTTP/1.1 200 OK"), "r3: {}", r3);
    assert!(r3.contains("<h1>my-student-api</h1>"), "r3: {}", r3);

    let run_out = child.wait_with_output().expect("server wait failed");
    assert!(
        run_out.status.success(),
        "run stderr: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert!(
        proj_dir.join("data/my_student_api.db").exists(),
        "expected SQLite db file inside data/"
    );

    // 4. Run `likha build --emit exe --release` with NO file argument (auto-names my-student-api.exe)
    let build_out = Command::new(likha_bin)
        .args(["build", "--emit", "exe", "--release"])
        .current_dir(&proj_dir)
        .output()
        .expect("likha build failed");
    assert!(
        build_out.status.success(),
        "build stderr: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );
    let ext = Target::host().exe_extension();
    let expected_bin = if ext.is_empty() {
        proj_dir.join("my-student-api")
    } else {
        proj_dir.join(format!("my-student-api.{}", ext))
    };
    assert!(
        expected_bin.exists(),
        "expected built binary at {}",
        expected_bin.display()
    );

    let _ = fs::remove_dir_all(&workspace);
}
