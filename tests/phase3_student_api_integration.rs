use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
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
    match stream.read_to_string(&mut resp) {
        Ok(_) => {}
        Err(e) if !resp.is_empty() && e.kind() == std::io::ErrorKind::ConnectionReset => {}
        Err(e) => panic!("Failed reading HTTP response from {}: {}", addr, e),
    }
    resp
}

fn send_json(addr: &str, method: &str, path: &str, body: &str) -> String {
    send_http(
        addr,
        &format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {len}\r\n\r\n{body}",
            method = method,
            path = path,
            len = body.len(),
            body = body
        ),
    )
}

fn exercise_student_api(addr: &str, child: Child) {
    // 1. GET /students (initially empty)
    let r1 = send_http(addr, "GET /students HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r1.starts_with("HTTP/1.1 200 OK"), "r1: {}", r1);
    assert!(r1.contains(r#"{"students":[],"count":0}"#), "r1: {}", r1);

    // 2. POST /students with malformed JSON -> 400
    let r2 = send_json(addr, "POST", "/students", "{not_json");
    assert!(r2.starts_with("HTTP/1.1 400 Bad Request"), "r2: {}", r2);
    assert!(r2.contains("Invalid JSON"), "r2: {}", r2);

    // 3. POST /students missing required 'course' -> 400
    let r3 = send_json(addr, "POST", "/students", r#"{"name":"Romar"}"#);
    assert!(r3.starts_with("HTTP/1.1 400 Bad Request"), "r3: {}", r3);
    assert!(r3.contains("'course' is required"), "r3: {}", r3);

    // 4. POST /students valid student #1 -> 201
    let r4 = send_json(
        addr,
        "POST",
        "/students",
        r#"{"name":"Romar","course":"BSIT","year_level":3,"gpa":1.25}"#,
    );
    assert!(r4.starts_with("HTTP/1.1 201 Created"), "r4: {}", r4);
    assert!(
        r4.contains(r#"{"id":1,"name":"Romar","course":"BSIT","year_level":3,"gpa":1.25}"#),
        "r4: {}",
        r4
    );

    // 5. POST /students SQL injection payload -> safely stored as plain data (201)
    let r5 = send_json(
        addr,
        "POST",
        "/students",
        r#"{"name":"Robert'); DROP TABLE students;--","course":"BSCS"}"#,
    );
    assert!(r5.starts_with("HTTP/1.1 201 Created"), "r5: {}", r5);
    assert!(r5.contains("DROP TABLE students"), "r5: {}", r5);

    // 6. GET /students -> 2 students (proves table wasn't dropped!)
    let r6 = send_http(addr, "GET /students HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r6.starts_with("HTTP/1.1 200 OK"), "r6: {}", r6);
    assert!(r6.contains(r#""count":2"#), "r6: {}", r6);

    // 7. GET /students/1 -> Romar
    let r7 = send_http(addr, "GET /students/1 HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r7.starts_with("HTTP/1.1 200 OK"), "r7: {}", r7);
    assert!(r7.contains(r#""name":"Romar""#), "r7: {}", r7);

    // 8. GET /students/abc -> 400 invalid ID
    let r8 = send_http(
        addr,
        "GET /students/abc HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(r8.starts_with("HTTP/1.1 400 Bad Request"), "r8: {}", r8);

    // 9. GET /students/999 -> 404 missing record
    let r9 = send_http(
        addr,
        "GET /students/999 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(r9.starts_with("HTTP/1.1 404 Not Found"), "r9: {}", r9);

    // 10. PUT /students/1 -> update student #1
    let r10 = send_json(
        addr,
        "PUT",
        "/students/1",
        r#"{"name":"Romar Dev","course":"BSCS","year_level":4,"gpa":1.1}"#,
    );
    assert!(r10.starts_with("HTTP/1.1 200 OK"), "r10: {}", r10);
    assert!(
        r10.contains(r#"{"id":1,"name":"Romar Dev","course":"BSCS","year_level":4,"gpa":1.1}"#),
        "r10: {}",
        r10
    );

    // 11. PUT /students/999 -> 404 missing record
    let r11 = send_json(
        addr,
        "PUT",
        "/students/999",
        r#"{"name":"Ghost","course":"NONE"}"#,
    );
    assert!(r11.starts_with("HTTP/1.1 404 Not Found"), "r11: {}", r11);

    // 12. DELETE /students/2 -> 200 deleted
    let r12 = send_http(
        addr,
        "DELETE /students/2 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(r12.starts_with("HTTP/1.1 200 OK"), "r12: {}", r12);
    assert!(r12.contains(r#"{"deleted":true,"id":2}"#), "r12: {}", r12);

    // 13. DELETE /students/2 again -> 404
    let r13 = send_http(
        addr,
        "DELETE /students/2 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(r13.starts_with("HTTP/1.1 404 Not Found"), "r13: {}", r13);

    // 14. GET /students -> 1 updated student remaining
    let r14 = send_http(addr, "GET /students HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r14.starts_with("HTTP/1.1 200 OK"), "r14: {}", r14);
    assert!(r14.contains(r#""count":1"#), "r14: {}", r14);
    assert!(r14.contains(r#""name":"Romar Dev""#), "r14: {}", r14);

    let output = child.wait_with_output().expect("server process failed");
    assert!(
        output.status.success(),
        "server exited with error:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn student_api_runs_end_to_end_on_interpreter_and_vm() {
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let base = std::env::temp_dir().join(format!("likha_p3_api_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    for (label, args) in [
        ("interp", vec!["run", "examples/student_api/src/main.src"]),
        (
            "vm",
            vec![
                "run",
                "--vm",
                "--release",
                "examples/student_api/src/main.src",
            ],
        ),
    ] {
        let addr = free_local_addr();
        let db_file = base.join(format!("students_{}.db", label));
        let db_uri = format!("sqlite://{}", db_file.to_string_lossy().replace('\\', "/"));

        let child = Command::new(likha_bin)
            .args(&args)
            .env("LIKHA_ADDR", &addr)
            .env("LIKHA_DB_URI", &db_uri)
            .env("LIKHA_MAX_REQUESTS", "14")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("failed to launch likha student_api");

        exercise_student_api(&addr, child);
        assert!(db_file.exists(), "SQLite file not created for {}", label);
    }

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn student_api_compiles_and_runs_as_standalone_native_executable() {
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let base = std::env::temp_dir().join(format!("likha_p3_exe_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    let ext = Target::host().exe_extension();
    let exe_name = if ext.is_empty() {
        "student_api"
    } else {
        "student_api.exe"
    };
    let out_exe = base.join(exe_name);

    let build = Command::new(likha_bin)
        .args([
            "build",
            "examples/student_api/src/main.src",
            "--emit",
            "exe",
            "--release",
            "-o",
        ])
        .arg(&out_exe)
        .output()
        .expect("build failed");
    assert!(
        build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(Path::new(&out_exe).exists());

    let addr = free_local_addr();
    let db_file = base.join("standalone_students.db");
    let db_uri = format!("sqlite://{}", db_file.to_string_lossy().replace('\\', "/"));

    let child = Command::new(&out_exe)
        .env("LIKHA_ADDR", &addr)
        .env("LIKHA_DB_URI", &db_uri)
        .env("LIKHA_MAX_REQUESTS", "14")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to launch standalone student_api exe");

    exercise_student_api(&addr, child);
    let _ = fs::remove_dir_all(&base);
}
