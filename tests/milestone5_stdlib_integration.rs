use std::fs;
use std::io::Read;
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
                "server exited early ({}) before binding {}:\n{}",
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

#[test]
fn datetime_path_collections_and_db_helpers_match_on_interpreter_and_vm() {
    let dir = unique_temp_dir("likha_m5_stdlib");
    let probe_file = dir.join("sample.src");
    fs::write(&probe_file, "print(1)\n").unwrap();
    let probe_str = probe_file.to_string_lossy().replace('\\', "/");
    let dir_str = dir.to_string_lossy().replace('\\', "/");

    let script = format!(
        r#"
import datetime
import path
import collections
import database
import testing

# --- datetime ---
testing.assert(datetime.now() > 1700000000)
testing.assert(datetime.now_ms() > 1700000000000)
testing.assert_contains(datetime.now_iso(), "T")

let epoch_iso = datetime.format_iso(0)
testing.assert_eq(epoch_iso, "1970-01-01T00:00:00Z")

let leap_ts = datetime.from_parts(2024, 2, 29, 12, 30, 45)
testing.assert_eq(datetime.format_iso(leap_ts), "2024-02-29T12:30:45Z")
let parts = datetime.parts(leap_ts)
testing.assert_eq(parts["year"], 2024)
testing.assert_eq(parts["month"], 2)
testing.assert_eq(parts["day"], 29)
testing.assert_eq(parts["weekday"], "Thu")

let manila = datetime.parse_iso("2026-12-15T20:00:00+08:00")
testing.assert_eq(datetime.format_iso(manila), "2026-12-15T12:00:00Z")
let next_hour = datetime.add_seconds(manila, 3600)
testing.assert_eq(datetime.diff_seconds(next_hour, manila), 3600)

let bad_date_caught = false
try:
    datetime.parse_iso("2025-02-29")
catch err:
    bad_date_caught = true
testing.assert(bad_date_caught)

# --- path ---
testing.assert_eq(path.join("src", "api", "..", "main.src"), "src/main.src")
testing.assert_eq(path.join(["a", "b", "c.src"]), "a/b/c.src")
testing.assert_eq(path.normalize("a\\b\\..\\c.src"), "a/c.src")
testing.assert_eq(path.basename("src/routes/users.src"), "users.src")
testing.assert_eq(path.dirname("src/routes/users.src"), "src/routes")
testing.assert_eq(path.extension("src/routes/users.src"), "src")
testing.assert_eq(path.stem("src/routes/users.src"), "users")
testing.assert(path.is_abs("/usr/bin"))
testing.assert(!path.is_abs("src/main.src"))
testing.assert(path.exists("{probe}"))
testing.assert(path.is_file("{probe}"))
testing.assert(path.is_dir("{dir_str}"))

# --- collections ---
testing.assert_eq(collections.unique([3, 1, 2, 1, 3]), [3, 1, 2])
testing.assert_eq(collections.sort([3, 1, 4, 1, 5]), [1, 1, 3, 4, 5])
testing.assert_eq(collections.sort(["b", "a", "c"], true), ["c", "b", "a"])
testing.assert_eq(collections.reverse([1, 2, 3]), [3, 2, 1])
testing.assert_eq(collections.reverse("likha"), "ahkil")
testing.assert_eq(collections.flatten([[1, 2], [3], 4]), [1, 2, 3, 4])
testing.assert_eq(collections.chunk([1, 2, 3, 4, 5], 2), [[1, 2], [3, 4], [5]])
let zipped = collections.zip(["a", "b"], [1, 2, 3])
testing.assert_eq(len(zipped), 2)
testing.assert_eq(zipped[0][0], "a")
testing.assert_eq(zipped[1][1], 2)
let counts = collections.counter(["x", "y", "x", "z", "x"])
testing.assert_eq(counts["x"], 3)
testing.assert_eq(counts["y"], 1)
let merged = collections.merge({{"a": 1, "b": 2}}, {{"b": 20, "c": 3}})
testing.assert_eq(merged["a"], 1)
testing.assert_eq(merged["b"], 20)
testing.assert_eq(merged["c"], 3)
testing.assert_eq(collections.set_union([1, 2], [2, 3]), [1, 2, 3])
testing.assert_eq(collections.set_intersect([1, 2, 3], [2, 3, 4]), [2, 3])
testing.assert_eq(collections.set_diff([1, 2, 3], [2]), [1, 3])

# --- database helpers ---
let db = database.connect("sqlite://:memory:")
db.execute("CREATE TABLE alpha (id INTEGER PRIMARY KEY, n INTEGER)")
db.execute("CREATE TABLE beta (id INTEGER PRIMARY KEY)")
db.execute("INSERT INTO alpha (n) VALUES (?)", [10])
db.execute("INSERT INTO alpha (n) VALUES (?)", [32])
testing.assert_eq(db.tables(), ["alpha", "beta"])
testing.assert_eq(db.scalar("SELECT SUM(n) FROM alpha"), 42)
db.close()

print("M5_STDLIB_OK")
"#,
        probe = probe_str,
        dir_str = dir_str
    );

    let script_path = dir.join("stdlib_parity.src");
    fs::write(&script_path, script).unwrap();

    let (_, program) = loader::load_file_with_imports(&script_path).unwrap();

    let mut interp_out = Vec::new();
    let mut interp = interpreter::Interpreter::with_writer(&mut interp_out);
    interp.execute(&program).expect("interpreter failed");

    let module = compiler::Compiler::new(compiler::CompileOptions { optimize: true })
        .compile(&program)
        .unwrap();
    let mut vm_out = Vec::new();
    let mut machine = vm::Vm::with_writer(&mut vm_out);
    machine.run(&module).expect("vm failed");

    assert_eq!(
        String::from_utf8(interp_out).unwrap().trim(),
        "M5_STDLIB_OK"
    );
    assert_eq!(String::from_utf8(vm_out).unwrap().trim(), "M5_STDLIB_OK");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn likha_test_cli_runs_passing_and_reports_failing_tests_on_both_engines() {
    let dir = unique_temp_dir("likha_m5_test_cli");
    let ok_dir = dir.join("ok_suite");
    fs::create_dir_all(&ok_dir).unwrap();

    fs::write(
        ok_dir.join("math_test.src"),
        "import testing\n\ntesting.assert_eq(2 + 2, 4)\ntesting.assert_ne(2 + 2, 5)\ntesting.assert_contains([1, 2, 3], 2)\n",
    )
    .unwrap();

    let run_interp = Command::new(likha_bin())
        .args(["test", ok_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        run_interp.status.success(),
        "likha test failed: {}",
        String::from_utf8_lossy(&run_interp.stderr)
    );
    assert!(String::from_utf8_lossy(&run_interp.stdout).contains("1 passed, 0 failed"));

    let run_vm = Command::new(likha_bin())
        .args(["test", "--vm", ok_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        run_vm.status.success(),
        "likha test --vm failed: {}",
        String::from_utf8_lossy(&run_vm.stderr)
    );
    assert!(String::from_utf8_lossy(&run_vm.stdout).contains("1 passed, 0 failed"));

    let fail_file = dir.join("failing_test.src");
    fs::write(
        &fail_file,
        "import testing\ntesting.assert_eq(1 + 1, 3, \"basic math\")\n",
    )
    .unwrap();
    let run_fail = Command::new(likha_bin())
        .args(["test", fail_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!run_fail.status.success());
    let stderr = String::from_utf8_lossy(&run_fail.stderr);
    assert!(stderr.contains("AssertionError"), "stderr: {}", stderr);
    assert!(stderr.contains("basic math"), "stderr: {}", stderr);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn http_client_put_patch_and_delete_work_end_to_end() {
    let dir = unique_temp_dir("likha_m5_http_verbs");
    let port = free_port();
    let addr = format!("127.0.0.1:{}", port);

    let server_script = format!(
        r#"
import http

let app = http.create_server()

fn on_put(req):
    return http.json(200, {{"verb": "PUT", "id": req["params"]["id"], "name": req["json"]["name"]}})

fn on_patch(req):
    return http.json(200, {{"verb": "PATCH", "id": req["params"]["id"], "active": req["json"]["active"]}})

fn on_delete(req):
    return http.json(200, {{"verb": "DELETE", "id": req["params"]["id"]}})

app.put("/items/:id", on_put)
app.patch("/items/:id", on_patch)
app.delete("/items/:id", on_delete)

app.start("{addr}", 3)
"#,
        addr = addr
    );
    let server_path = dir.join("server.src");
    fs::write(&server_path, server_script).unwrap();

    let mut child = Command::new(likha_bin())
        .args(["run", "--vm", "--release", server_path.to_str().unwrap()])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn server");

    wait_for_port(&addr, &mut child);

    let client_script = format!(
        r#"
import http
import testing

let r_put = http.put("http://{addr}/items/7", {{"name": "updated"}})
testing.assert_eq(r_put["status"], 200)
testing.assert_eq(r_put["json"]["verb"], "PUT")
testing.assert_eq(r_put["json"]["name"], "updated")

let r_patch = http.patch("http://{addr}/items/7", {{"active": true}})
testing.assert_eq(r_patch["status"], 200)
testing.assert_eq(r_patch["json"]["verb"], "PATCH")
testing.assert_eq(r_patch["json"]["active"], true)

let r_del = http.delete("http://{addr}/items/7")
testing.assert_eq(r_del["status"], 200)
testing.assert_eq(r_del["json"]["verb"], "DELETE")
testing.assert_eq(r_del["json"]["id"], "7")

print("VERBS_OK")
"#,
        addr = addr
    );
    let client_path = dir.join("client.src");
    fs::write(&client_path, client_script).unwrap();

    let client_out = Command::new(likha_bin())
        .args(["run", "--vm", "--release", client_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        client_out.status.success(),
        "client failed: {}",
        String::from_utf8_lossy(&client_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&client_out.stdout).trim(),
        "VERBS_OK"
    );

    let srv_out = child.wait_with_output().unwrap();
    assert!(
        srv_out.status.success(),
        "server failed: {}",
        String::from_utf8_lossy(&srv_out.stderr)
    );

    let _ = fs::remove_dir_all(&dir);
}
