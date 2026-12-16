use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::Interpreter;
use likha::json;
use likha::llvm_ir::LlvmEmitter;
use likha::loader::load_file_with_imports;
use likha::sema::SemanticAnalyzer;
use likha::target::Target;
use likha::value::Value;
use likha::vm::Vm;

fn likha_bin() -> &'static str {
    env!("CARGO_BIN_EXE_likha")
}

fn dict_num(val: &Value, key: &str) -> f64 {
    match val {
        Value::Dict(entries) => entries
            .borrow()
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| match v {
                Value::Number(n) => Some(*n),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing numeric key '{}' in {:?}", key, val)),
        other => panic!("expected Dict, found {:?}", other),
    }
}

fn dict_has_key(val: &Value, key: &str) -> bool {
    match val {
        Value::Dict(entries) => entries.borrow().iter().any(|(k, _)| k == key),
        _ => false,
    }
}

#[test]
fn benchmark_suite_runs_all_10_workloads_with_min_median_max_json_report() {
    let out = Command::new(likha_bin())
        .args(["bench", "--suite", "--runs", "2", "--json"])
        .output()
        .expect("failed to execute likha bench --suite");
    assert!(
        out.status.success(),
        "likha bench --suite failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = json::parse(stdout.trim()).expect("bench --suite --json must produce valid JSON");
    let items = match parsed {
        Value::List(list) => list.borrow().clone(),
        other => panic!("expected JSON array from --suite, got {:?}", other),
    };
    assert_eq!(items.len(), 10, "expected 10 benchmark workloads");

    for entry in &items {
        assert!(dict_has_key(entry, "build_profile"));
        assert!(dict_has_key(entry, "host"));
        assert!(dict_has_key(entry, "os"));
        assert!(dict_has_key(entry, "arch"));
        assert!(dict_num(entry, "cpu_count") >= 1.0);
        assert!(dict_num(entry, "frontend_ms") >= 0.0);
        assert!(dict_num(entry, "compile_debug_ms") >= 0.0);
        assert!(dict_num(entry, "compile_release_ms") >= 0.0);
        assert!(dict_num(entry, "lbc_debug_bytes") > 0.0);
        assert!(dict_num(entry, "lbc_release_bytes") > 0.0);

        for prefix in ["interpreter", "vm_debug", "vm_release"] {
            let min = dict_num(entry, &format!("{}_min_ms", prefix));
            let med = dict_num(entry, &format!("{}_median_ms", prefix));
            let max = dict_num(entry, &format!("{}_max_ms", prefix));
            assert!(
                min <= med + 0.001 && med <= max + 0.001,
                "invalid ordering for {}: min={} med={} max={}",
                prefix,
                min,
                med,
                max
            );
        }
    }
}

#[test]
fn all_10_workloads_match_on_interpreter_and_vm_and_llvm_emits_workload_10() {
    let dir = Path::new("examples/benchmarks");
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.is_file()
                && p.extension().and_then(|s| s.to_str()) == Some("src")
                && !p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .starts_with("helper_")
        })
        .collect();
    files.sort();
    assert_eq!(files.len(), 10);

    for file in &files {
        let (_src, program) = load_file_with_imports(file)
            .unwrap_or_else(|e| panic!("failed to load {}: {}", file.display(), e));
        SemanticAnalyzer::new()
            .analyze(&program)
            .unwrap_or_else(|e| panic!("sema failed for {}: {:?}", file.display(), e));

        let mut i_out = Vec::new();
        Interpreter::with_writer(&mut i_out)
            .execute(&program)
            .unwrap_or_else(|e| panic!("interpreter failed for {}: {}", file.display(), e));

        let module = Compiler::new(CompileOptions { optimize: true })
            .compile(&program)
            .unwrap_or_else(|e| panic!("compile failed for {}: {}", file.display(), e));
        let mut v_out = Vec::new();
        Vm::with_writer(&mut v_out)
            .run(&module)
            .unwrap_or_else(|e| panic!("vm failed for {}: {}", file.display(), e));

        assert_eq!(
            i_out,
            v_out,
            "output diverged on benchmark {}",
            file.display()
        );
        assert!(
            !i_out.is_empty(),
            "benchmark {} produced empty output",
            file.display()
        );
    }

    // Workload 10 must also emit valid LLVM IR for all native targets
    let (_src10, prog10) =
        load_file_with_imports(Path::new("examples/benchmarks/10_llvm_numeric.src")).unwrap();
    for target in [
        Target::WindowsX64Msvc,
        Target::LinuxX64Gnu,
        Target::MacosArm64,
    ] {
        let ir = LlvmEmitter::new(target, "10_llvm_numeric.src")
            .emit_program(&prog10)
            .unwrap_or_else(|e| panic!("LLVM IR emit failed for {}: {}", target, e));
        assert!(ir.contains("define double @likha_fn_sum_squares"));
        assert!(ir.contains("define double @likha_fn_bounded_step"));
    }
}

#[test]
fn large_dataset_and_live_http_throughput_validation() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "likha_v21_m6_stress_{}_{}",
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).unwrap();

    // 1. Larger dataset stress test: 10,000 list items + 1,000 SQLite rows in one transaction
    let stress_src = dir.join("large_dataset.src");
    fs::write(
        &stress_src,
        r#"
import database

let xs = []
let i = 0
while i < 10000:
    push(xs, i)
    i += 1

let db = database.connect("sqlite://:memory:")
db.execute("CREATE TABLE rows (id INTEGER PRIMARY KEY, v INTEGER NOT NULL)")
db.begin()
let j = 0
while j < 1000:
    db.execute("INSERT INTO rows (v) VALUES (?)", [j * 2])
    j += 1
db.commit()
let cnt = db.scalar("SELECT COUNT(*) FROM rows")
db.close()

print(str(len(xs)) + ":" + str(cnt))
"#,
    )
    .unwrap();

    let (_src, prog) = load_file_with_imports(&stress_src).unwrap();
    let mut i_out = Vec::new();
    Interpreter::with_writer(&mut i_out).execute(&prog).unwrap();
    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&prog)
        .unwrap();
    let mut v_out = Vec::new();
    Vm::with_writer(&mut v_out).run(&module).unwrap();
    assert_eq!(i_out, v_out);
    assert_eq!(String::from_utf8(i_out).unwrap().trim(), "10000:1000");

    // 2. Live TCP HTTP server request throughput (20 sequential requests over loopback)
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let addr = format!("127.0.0.1:{}", port);
    let srv_src = dir.join("http_bench_srv.src");
    fs::write(
        &srv_src,
        format!(
            r#"
import http
let app = http.create_server()
app.get("/ping/:id", fn(req): http.json(200, {{"ok": true, "id": req["params"]["id"]}}))
app.start("{addr}", 20)
"#
        ),
    )
    .unwrap();

    let mut child = Command::new(likha_bin())
        .args(["run", "--vm", "--release"])
        .arg(&srv_src)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn http bench server");

    let start = Instant::now();
    for idx in 0..20 {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            if let Ok(Some(st)) = child.try_wait() {
                panic!("http bench server exited early: {:?}", st);
            }
            match TcpStream::connect(&addr) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                Err(e) => panic!("failed to connect to http bench server: {}", e),
            }
        };
        let req = format!(
            "GET /ping/{} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            idx
        );
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut resp = String::new();
        match stream.read_to_string(&mut resp) {
            Ok(_) => {}
            Err(e) if !resp.is_empty() && e.kind() == std::io::ErrorKind::ConnectionReset => {}
            Err(e) => panic!("read error on req {}: {}", idx, e),
        }
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "req {}: {}", idx, resp);
        assert!(resp.contains(&format!("\"id\":\"{}\"", idx)));
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_secs(15),
        "20 HTTP requests took unexpectedly long: {:?}",
        elapsed
    );

    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "http bench server stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let _ = fs::remove_dir_all(&dir);
}
