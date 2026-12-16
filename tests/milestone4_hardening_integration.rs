use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use likha::{compiler, interpreter, loader, vm};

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

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn wait_for_port(addr: &str, child: &mut std::process::Child) {
    for _ in 0..80 {
        if let Ok(Some(status)) = child.try_wait() {
            let mut stderr = String::new();
            if let Some(mut err_pipe) = child.stderr.take() {
                let _ = err_pipe.read_to_string(&mut stderr);
            }
            panic!(
                "server process exited early ({}) before binding {}:\n{}",
                status, addr, stderr
            );
        }
        if TcpStream::connect(addr).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("server did not start listening on {}", addr);
}

fn send_raw_http(addr: &str, raw: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect failed");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut buf = String::new();
    let _ = stream.read_to_string(&mut buf);
    buf
}

#[test]
fn concurrent_http_requests_sqlite_wal_and_graceful_shutdown() {
    let dir = unique_temp_dir("likha_m4_concurrent");
    let db_path = dir.join("concurrent.db");
    let db_uri = format!("sqlite://{}", db_path.to_string_lossy().replace('\\', "/"));
    let port = free_port();
    let addr = format!("127.0.0.1:{}", port);

    let script = format!(
        r#"
import database
import http
import logging

logging.set_level("info")
logging.set_format("json")

let db = database.connect("{db_uri}")
db.set_busy_timeout(5000)
db.execute("CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY AUTOINCREMENT, tag TEXT NOT NULL)")

let app = http.create_server()
app.enable_security_headers()
app.set_max_concurrent(32)

fn handle_create(req):
    let tag = req["json"]["tag"]
    db.execute("INSERT INTO events (tag) VALUES (?)", [tag])
    return http.json(201, {{"saved": tag}})

fn handle_list(req):
    let rows = db.query("SELECT id, tag FROM events ORDER BY id ASC")
    return http.json(200, {{"count": len(rows)}})

fn handle_shutdown(req):
    app.stop()
    return http.json(200, {{"stopping": true}})

app.post("/events", handle_create)
app.get("/events", handle_list)
app.post("/shutdown", handle_shutdown)

app.start("{addr}")
db.checkpoint()
db.close()
print("CLEAN_SHUTDOWN")
"#,
        db_uri = db_uri,
        addr = addr
    );

    let script_path = dir.join("server.src");
    fs::write(&script_path, script).unwrap();

    let mut child = Command::new(likha_bin())
        .args(["run", "--vm", "--release", script_path.to_str().unwrap()])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn hardened server");

    wait_for_port(&addr, &mut child);

    // Fire 16 concurrent POST /events requests in parallel threads
    let mut handles = Vec::new();
    for i in 0..16 {
        let target = addr.clone();
        handles.push(thread::spawn(move || {
            let body = format!(r#"{{"tag":"worker-{}"}}"#, i);
            let req = format!(
                "POST /events HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                target,
                body.len(),
                body
            );
            send_raw_http(&target, &req)
        }));
    }

    for h in handles {
        let resp = h.join().expect("worker thread panicked");
        assert!(resp.starts_with("HTTP/1.1 201 Created"), "resp: {}", resp);
        assert!(
            resp.contains("X-Content-Type-Options: nosniff"),
            "missing security header in: {}",
            resp
        );
        assert!(
            resp.contains("X-Frame-Options: DENY"),
            "missing X-Frame-Options in: {}",
            resp
        );
    }

    // Verify all 16 rows persisted
    let count_resp = send_raw_http(
        &addr,
        &format!(
            "GET /events HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            addr
        ),
    );
    assert!(
        count_resp.contains("\"count\":16"),
        "expected 16 persisted events, got:\n{}",
        count_resp
    );

    // Trigger graceful shutdown via `app.stop()`
    let stop_resp = send_raw_http(
        &addr,
        &format!(
            "POST /shutdown HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            addr
        ),
    );
    assert!(
        stop_resp.contains("\"stopping\":true"),
        "expected clean stop response, got:\n{}",
        stop_resp
    );

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "server exited abnormally: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("CLEAN_SHUTDOWN"),
        "expected post-shutdown cleanup to run, stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );

    // Re-open the SQLite database in a fresh process to verify zero corruption after shutdown
    let verify_script = format!(
        "import database\nlet db = database.connect(\"{}\")\nlet rows = db.query(\"SELECT COUNT(*) AS c FROM events\")\nprint(rows[0][\"c\"])\n",
        db_uri
    );
    let verify_path = dir.join("verify.src");
    fs::write(&verify_path, verify_script).unwrap();
    let verify_out = Command::new(likha_bin())
        .args(["run", verify_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(verify_out.status.success());
    assert_eq!(String::from_utf8_lossy(&verify_out.stdout).trim(), "16");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn http_hardening_enforces_body_limit_timeout_and_crlf_sanitization() {
    let dir = unique_temp_dir("likha_m4_limits");
    let port = free_port();
    let addr = format!("127.0.0.1:{}", port);

    let script = format!(
        r#"
import http

let app = http.create_server()
app.set_max_body_size(32)
app.set_timeout(200)

fn handle_hdr(req):
    return http.response(200, "ok", {{"X-Test": "good\r\nX-Injected: bad"}})

fn handle_echo(req):
    return http.text(200, req["body"])

app.get("/hdr", handle_hdr)
app.post("/echo", handle_echo)

app.start("{addr}", 3)
"#,
        addr = addr
    );
    let script_path = dir.join("limits.src");
    fs::write(&script_path, script).unwrap();

    let mut child = Command::new(likha_bin())
        .args(["run", script_path.to_str().unwrap()])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn limits server");

    wait_for_port(&addr, &mut child);

    // 1. Oversized Content-Length -> 413 Payload Too Large (rejected before allocating huge body)
    let big_req = format!(
        "POST /echo HTTP/1.1\r\nHost: {}\r\nContent-Length: 999999\r\nConnection: close\r\n\r\nshort",
        addr
    );
    let r413 = send_raw_http(&addr, &big_req);
    assert!(
        r413.starts_with("HTTP/1.1 413 Payload Too Large"),
        "expected 413, got:\n{}",
        r413
    );

    // 2. Slowloris partial header stall -> 408 Request Timeout
    let mut slow = TcpStream::connect(&addr).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    slow.write_all(b"GET /hdr HTTP/1.1\r\n").unwrap();
    slow.flush().unwrap();
    let mut r408 = String::new();
    let _ = slow.read_to_string(&mut r408);
    assert!(
        r408.starts_with("HTTP/1.1 408 Request Timeout"),
        "expected 408, got:\n{}",
        r408
    );

    // 3. CRLF header injection must be stripped from response headers
    let rhdr = send_raw_http(
        &addr,
        &format!(
            "GET /hdr HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            addr
        ),
    );
    assert!(rhdr.starts_with("HTTP/1.1 200 OK"), "got:\n{}", rhdr);
    assert!(
        !rhdr.contains("\r\nX-Injected:"),
        "CRLF header injection was not stripped:\n{}",
        rhdr
    );

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "limits server failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn security_regressions_for_jwt_crypto_secrets_logging_and_migrations() {
    let dir = unique_temp_dir("likha_m4_sec");
    let env_file = dir.join(".env");
    fs::write(
        &env_file,
        "# App secrets\nLIKHA_TEST_SECRET=\"super_secret_value\"\nexport LIKHA_TEST_PORT=9090\n",
    )
    .unwrap();
    let env_path_str = env_file.to_string_lossy().replace('\\', "/");

    let script = format!(
        r#"
import crypto
import logging
import database

# 1. Secret/env management
let loaded = env_load("{env_path}")
print("ENV=" + env_require("LIKHA_TEST_SECRET"))

let missing_caught = false
try:
    env_require("LIKHA_DEFINITELY_MISSING_VAR_XYZ")
catch err:
    missing_caught = true
print("MISSING_ENV=" + str(missing_caught))

# 2. Constant-time comparison & JWT hardening
print("CT_EQ=" + str(crypto.constant_time_eq("abc123", "abc123")))
print("CT_NE=" + str(crypto.constant_time_eq("abc123", "abc124")))

# Empty secret rejected
let empty_sec_err = false
try:
    crypto.jwt_sign({{"sub": "u1"}}, "")
catch err:
    empty_sec_err = true
print("EMPTY_SEC=" + str(empty_sec_err))

# Future nbf (not before) rejected
let nbf_token = crypto.jwt_sign({{"sub": "u1", "nbf": 9999999999}}, "strong-secret-key")
let nbf_err = false
try:
    crypto.jwt_verify(nbf_token, "strong-secret-key")
catch err:
    nbf_err = true
print("NBF_REJECTED=" + str(nbf_err))

# Non-numeric exp type confusion rejected
let bad_exp_token = crypto.jwt_sign({{"sub": "u1", "exp": "never"}}, "strong-secret-key")
let bad_exp_err = false
try:
    crypto.jwt_verify(bad_exp_token, "strong-secret-key")
catch err:
    bad_exp_err = true
print("BAD_EXP_REJECTED=" + str(bad_exp_err))

# 3. Structured logging with automatic secret redaction
logging.set_level("info")
logging.set_format("json")
let skipped = logging.debug("should not print")
print("DEBUG_SKIPPED=" + str(skipped == null))
let logged = logging.info("auth check", {{"user": "ronar", "password": "top-secret-password", "api_key": "sk-live-123"}})
print("LOG_OK=" + str(logged != null))

# 4. Atomic SQLite migration rollback & duplicate version rejection
let db = database.connect("sqlite://:memory:")
let dup_err = false
try:
    db.migrate([
        {{"version": 1, "name": "a", "sql": "CREATE TABLE t1 (id INTEGER);"}},
        {{"version": 1, "name": "b", "sql": "CREATE TABLE t2 (id INTEGER);"}},
    ])
catch err:
    dup_err = true
print("DUP_MIG_REJECTED=" + str(dup_err))

let bad_mig_err = false
try:
    db.migrate([
        {{"version": 1, "name": "atomic_fail", "sql": "CREATE TABLE partial_tbl (id INTEGER); INVALID SQL HERE;"}},
    ])
catch err:
    bad_mig_err = true
let tables = db.query("SELECT name FROM sqlite_master WHERE type='table' AND name='partial_tbl'")
print("ATOMIC_ROLLBACK=" + str(bad_mig_err and len(tables) == 0))
db.close()
"#,
        env_path = env_path_str
    );

    let script_path = dir.join("sec_test.src");
    fs::write(&script_path, &script).unwrap();

    let (_, program) = loader::load_file_with_imports(&script_path).unwrap();

    // Run on Tree-Walk Interpreter
    let mut interp_out = Vec::new();
    let mut interp = interpreter::Interpreter::with_writer(&mut interp_out);
    interp.execute(&program).expect("interpreter failed");
    let interp_str = String::from_utf8(interp_out).unwrap().replace("\r\n", "\n");

    // Run on Bytecode VM
    let module = compiler::Compiler::new(compiler::CompileOptions { optimize: true })
        .compile(&program)
        .unwrap();
    let mut vm_out = Vec::new();
    let mut machine = vm::Vm::with_writer(&mut vm_out);
    machine.run(&module).expect("vm failed");
    let vm_str = String::from_utf8(vm_out).unwrap().replace("\r\n", "\n");

    for (engine, out) in [("interpreter", &interp_str), ("vm", &vm_str)] {
        assert!(
            out.contains("ENV=super_secret_value"),
            "{}:\n{}",
            engine,
            out
        );
        assert!(out.contains("MISSING_ENV=true"), "{}:\n{}", engine, out);
        assert!(out.contains("CT_EQ=true"), "{}:\n{}", engine, out);
        assert!(out.contains("CT_NE=false"), "{}:\n{}", engine, out);
        assert!(out.contains("EMPTY_SEC=true"), "{}:\n{}", engine, out);
        assert!(out.contains("NBF_REJECTED=true"), "{}:\n{}", engine, out);
        assert!(
            out.contains("BAD_EXP_REJECTED=true"),
            "{}:\n{}",
            engine,
            out
        );
        assert!(out.contains("DEBUG_SKIPPED=true"), "{}:\n{}", engine, out);
        assert!(out.contains("LOG_OK=true"), "{}:\n{}", engine, out);
        assert!(
            out.contains("\"password\":\"[REDACTED]\""),
            "{}:\n{}",
            engine,
            out
        );
        assert!(
            out.contains("\"api_key\":\"[REDACTED]\""),
            "{}:\n{}",
            engine,
            out
        );
        assert!(
            !out.contains("top-secret-password"),
            "secret leaked in {}:\n{}",
            engine,
            out
        );
        assert!(
            !out.contains("sk-live-123"),
            "api_key leaked in {}:\n{}",
            engine,
            out
        );
        assert!(
            out.contains("DUP_MIG_REJECTED=true"),
            "{}:\n{}",
            engine,
            out
        );
        assert!(out.contains("ATOMIC_ROLLBACK=true"), "{}:\n{}", engine, out);
    }

    let _ = fs::remove_dir_all(&dir);
}
