use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use likha::bytecode::{
    BytecodeModule, FunctionChunk, Instruction, Span, LBC_FORMAT_VERSION, LBC_MAGIC,
};
use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::{Interpreter, RuntimeError};
use likha::lexer::Lexer;
use likha::loader::resolve_imports_in_dir;
use likha::native::{bundle_bytes, extract_embedded_lbc, NATIVE_TRAILER_MAGIC};
use likha::parser::Parser;
use likha::runtime::MAX_CALL_DEPTH;
use likha::vm::Vm;

fn run_interp(source: &str, base_dir: Option<&Path>) -> Result<String, RuntimeError> {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let mut program = Parser::new(tokens).parse().expect("parse failed");
    if let Some(dir) = base_dir {
        program = resolve_imports_in_dir(program, dir).expect("resolve imports failed");
    }
    let mut out = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut out);
        interp.execute(&program)?;
    }
    Ok(String::from_utf8(out).expect("utf-8"))
}

fn run_vm(source: &str, base_dir: Option<&Path>) -> Result<String, RuntimeError> {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let mut program = Parser::new(tokens).parse().expect("parse failed");
    if let Some(dir) = base_dir {
        program = resolve_imports_in_dir(program, dir).expect("resolve imports failed");
    }
    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&program)
        .expect("compile failed");
    let mut out = Vec::new();
    {
        let mut vm = Vm::with_writer(&mut out);
        vm.run(&module)?;
    }
    Ok(String::from_utf8(out).expect("utf-8"))
}

fn assert_both_err_contains(source: &str, expected_substr: &str) {
    let i_err = run_interp(source, None).expect_err(&format!("expected interp err for {}", source));
    let v_err = run_vm(source, None).expect_err(&format!("expected vm err for {}", source));
    assert!(
        i_err.message.contains(expected_substr),
        "interp err {:?} missing {:?} for {}",
        i_err.message,
        expected_substr,
        source
    );
    assert!(
        v_err.message.contains(expected_substr),
        "vm err {:?} missing {:?} for {}",
        v_err.message,
        expected_substr,
        source
    );
}

#[test]
fn runtime_core_errors_div_zero_indexes_undefined_arity_types_and_recursion() {
    let cases = [
        ("print(10 / 0)\n", "Division by zero"),
        ("print(10 % 0)\n", "Modulo by zero"),
        ("let xs = [1, 2]\nprint(xs[5])\n", "out of bounds"),
        ("let xs = [1, 2]\nprint(xs[-3])\n", "out of bounds"),
        (
            "let xs = [1, 2]\nprint(xs[1.5])\n",
            "Index must be an integer",
        ),
        (
            "let xs = [1, 2]\nprint(xs[\"a\"])\n",
            "Index must be a Number",
        ),
        (
            "let d = {\"a\": 1}\nprint(d[\"missing\"])\n",
            "Key 'missing' not found",
        ),
        (
            "let d = {\"a\": 1}\nprint(d[1])\n",
            "Dictionary keys must be Strings",
        ),
        (
            "let n = 42\nprint(n[0])\n",
            "Cannot index into value of type Number",
        ),
        ("print(missing_var)\n", "Undefined variable 'missing_var'"),
        ("missing_var = 1\n", "Undefined variable 'missing_var'"),
        ("no_such_fn(1, 2)\n", "Undefined variable 'no_such_fn'"),
        ("let n = 7\nn()\n", "Cannot call value of type Number"),
        (
            "fn f(a, b):\n    return a + b\nf(1)\n",
            "expects 2 argument(s), got 1",
        ),
        (
            "fn f(a):\n    return a\nf(1, 2, 3)\n",
            "expects 1 argument(s), got 3",
        ),
        ("print(len())\n", "len() expects 1 argument"),
        ("print(num(\"abc\"))\n", "Cannot convert"),
        ("print(num([]))\n", "Cannot convert List to Number"),
        ("print(num(null))\n", "Cannot convert Null to Number"),
        (
            "fn boom():\n    return boom()\nboom()\n",
            "Maximum call depth",
        ),
    ];

    for (src, substr) in cases {
        assert_both_err_contains(src, substr);
    }

    // Verify exact recursion depth number appears in message
    let rec_err = run_interp("fn boom():\n    return boom()\nboom()\n", None).unwrap_err();
    assert!(rec_err.message.contains(&format!("({})", MAX_CALL_DEPTH)));
}

#[test]
fn runtime_infinite_loop_interruption_and_step_limits_are_uncatchable() {
    let infinite_src = r#"
let i = 0
while true:
    try:
        i += 1
    catch err:
        let _swallow = err
"#;
    let tokens = Lexer::new(infinite_src).scan_tokens().unwrap();
    let program = Parser::new(tokens).parse().unwrap();
    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&program)
        .unwrap();

    // 1. Step-budget termination on both Interpreter and VM (cannot be swallowed by try/catch)
    let mut interp = Interpreter::with_writer(Vec::new());
    interp.set_max_steps(Some(200));
    let i_step_err = interp
        .execute(&program)
        .expect_err("expected step limit error on interpreter");
    assert_eq!(i_step_err.message, "Execution step limit (200) exceeded.");

    let mut vm = Vm::with_writer(Vec::new());
    vm.set_max_steps(Some(500));
    let v_step_err = vm
        .run(&module)
        .expect_err("expected step limit error on vm");
    assert_eq!(v_step_err.message, "Execution step limit (500) exceeded.");

    // 2. Cooperative asynchronous interruption via Arc<AtomicBool> watchdog on both engines
    let flag_interp = Arc::new(AtomicBool::new(false));
    let trigger_i = Arc::clone(&flag_interp);
    let handle_i = thread::spawn(move || {
        thread::sleep(Duration::from_millis(25));
        trigger_i.store(true, Ordering::Relaxed);
    });
    let mut interp2 = Interpreter::with_writer(Vec::new());
    interp2.set_interrupt_flag(Some(flag_interp));
    let i_int_err = interp2
        .execute(&program)
        .expect_err("expected interrupt error on interpreter");
    handle_i.join().unwrap();
    assert_eq!(i_int_err.message, "Execution interrupted.");

    let flag_vm = Arc::new(AtomicBool::new(false));
    let trigger_v = Arc::clone(&flag_vm);
    let handle_v = thread::spawn(move || {
        thread::sleep(Duration::from_millis(25));
        trigger_v.store(true, Ordering::Relaxed);
    });
    let mut vm2 = Vm::with_writer(Vec::new());
    vm2.set_interrupt_flag(Some(flag_vm));
    let v_int_err = vm2
        .run(&module)
        .expect_err("expected interrupt error on vm");
    handle_v.join().unwrap();
    assert_eq!(v_int_err.message, "Execution interrupted.");
}

#[test]
fn runtime_file_errors_invalid_paths_and_permission_failures() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("likha_v21_m4_fs_{}_{}", std::process::id(), nanos));
    fs::create_dir_all(&root).unwrap();

    let dir_target = root.join("existing_dir");
    fs::create_dir_all(&dir_target).unwrap();

    let readonly_file = root.join("readonly.txt");
    fs::write(&readonly_file, "locked").unwrap();
    let mut perms = fs::metadata(&readonly_file).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&readonly_file, perms).unwrap();

    let missing_file = root.join("does_not_exist.txt");
    let bad_parent = root.join("missing_parent_dir").join("file.txt");

    let src = format!(
        r#"
let results = []

try:
    read_file("{missing}")
catch e:
    push(results, "read_missing_ok")

try:
    write_file("{bad_parent}", "x")
catch e:
    push(results, "write_bad_parent_ok")

try:
    write_file("{dir_target}", "x")
catch e:
    push(results, "write_dir_ok")

try:
    write_file("{readonly}", "overwrite")
catch e:
    push(results, "write_readonly_ok")

try:
    delete_file("{missing}")
catch e:
    push(results, "delete_missing_ok")

print(join(results, ","))
"#,
        missing = missing_file.to_string_lossy().replace('\\', "/"),
        bad_parent = bad_parent.to_string_lossy().replace('\\', "/"),
        dir_target = dir_target.to_string_lossy().replace('\\', "/"),
        readonly = readonly_file.to_string_lossy().replace('\\', "/"),
    );

    let i_out = run_interp(&src, None).expect("interp fs test failed");
    let v_out = run_vm(&src, None).expect("vm fs test failed");

    // Restore owner write permission so temp cleanup succeeds cleanly across platforms
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&readonly_file, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        #[allow(clippy::permissions_set_readonly_false)]
        {
            let mut reset_perms = fs::metadata(&readonly_file).unwrap().permissions();
            reset_perms.set_readonly(false);
            let _ = fs::set_permissions(&readonly_file, reset_perms);
        }
    }
    let _ = fs::remove_dir_all(&root);

    assert_eq!(i_out, v_out);
    assert_eq!(
        i_out.trim(),
        "read_missing_ok,write_bad_parent_ok,write_dir_ok,write_readonly_ok,delete_missing_ok"
    );
}

#[test]
fn runtime_database_failures_closed_connections_and_resource_cleanup() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("likha_v21_m4_db_{}_{}", std::process::id(), nanos));
    fs::create_dir_all(&root).unwrap();
    let db_path = root
        .join("reliability.db")
        .to_string_lossy()
        .replace('\\', "/");
    let bad_db_path = root
        .join("no_such_folder_xyz")
        .join("fail.db")
        .to_string_lossy()
        .replace('\\', "/");

    let src = format!(
        r#"
import database

let checks = []

# 1. Unsupported URI scheme
try:
    database.connect("postgres://localhost/mydb")
catch e:
    push(checks, "bad_scheme_ok")

# 2. Non-existent directory for SQLite file
try:
    database.connect("sqlite://{bad_db_path}")
catch e:
    push(checks, "bad_path_ok")

# 3. Closed connection rejects all operations cleanly
let db = database.connect("sqlite://{db_path}")
db.execute("CREATE TABLE IF NOT EXISTS logs (id INTEGER PRIMARY KEY, msg TEXT)")
db.execute("INSERT INTO logs (msg) VALUES (?)", ["first"])
db.close()

try:
    db.execute("INSERT INTO logs (msg) VALUES (?)", ["after_close"])
catch e:
    push(checks, "closed_exec_ok")

try:
    db.query("SELECT * FROM logs")
catch e:
    push(checks, "closed_query_ok")

try:
    db.scalar("SELECT COUNT(*) FROM logs")
catch e:
    push(checks, "closed_scalar_ok")

try:
    db.begin()
catch e:
    push(checks, "closed_begin_ok")

# 4. Error inside a transaction leaves DB usable after rollback/close
fn fail_mid_tx():
    let conn = database.connect("sqlite://{db_path}")
    conn.begin()
    conn.execute("INSERT INTO logs (msg) VALUES (?)", ["uncommitted"])
    let _boom = 1 / 0

try:
    fail_mid_tx()
catch e:
    push(checks, "tx_boom_caught")

# Fresh connection must not be locked and must see only committed rows
let db2 = database.connect("sqlite://{db_path}")
db2.execute("INSERT INTO logs (msg) VALUES (?)", ["second"])
let count = db2.scalar("SELECT COUNT(*) FROM logs")
db2.close()
print(join(checks, ",") + "|count=" + str(count))
"#
    );

    let i_out = run_interp(&src, Some(&root)).expect("interp db reliability failed");
    // Reset file before VM run so count matches identically
    let _ = fs::remove_file(root.join("reliability.db"));
    let v_out = run_vm(&src, Some(&root)).expect("vm db reliability failed");

    let _ = fs::remove_dir_all(&root);

    assert_eq!(i_out, v_out);
    assert_eq!(
        i_out.trim(),
        "bad_scheme_ok,bad_path_ok,closed_exec_ok,closed_query_ok,closed_scalar_ok,closed_begin_ok,tx_boom_caught|count=2"
    );
}

#[test]
fn runtime_http_client_handles_failed_requests_and_malformed_responses() {
    // Allocate a port and drop listener immediately so connection is refused
    let closed_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };

    // Spawn a tiny mock TCP server serving 2 malformed responses (one for interp, one for VM)
    let bad_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let bad_port = bad_listener.local_addr().unwrap().port();
    let bad_server = thread::spawn(move || {
        for i in 0..4 {
            if let Ok((mut stream, _)) = bad_listener.accept() {
                let mut req_buf = [0u8; 512];
                let _ = stream.read(&mut req_buf);
                if i % 2 == 0 {
                    let _ = stream.write_all(b"NOT_AN_HTTP_RESPONSE\r\n\r\n");
                    let _ = stream.flush();
                }
                let _ = stream.shutdown(Shutdown::Write);
            }
        }
    });

    let src = format!(
        r#"
import http

let checks = []

# 1. Invalid URL scheme
try:
    http.get("ftp://example.com/file")
catch e:
    push(checks, "bad_scheme_ok")

# 2. Connection refused
try:
    http.get("http://127.0.0.1:{closed_port}/ping")
catch e:
    push(checks, "conn_refused_ok")

# 3. Malformed HTTP status line from server
try:
    http.get("http://127.0.0.1:{bad_port}/garbage")
catch e:
    push(checks, "malformed_resp_ok")

# 4. Empty / prematurely closed response from server
try:
    http.get("http://127.0.0.1:{bad_port}/empty")
catch e:
    push(checks, "empty_resp_ok")

print(join(checks, ","))
"#
    );

    let i_out = run_interp(&src, Some(Path::new("."))).expect("interp http error test failed");
    let v_out = run_vm(&src, Some(Path::new("."))).expect("vm http error test failed");
    bad_server.join().unwrap();

    assert_eq!(i_out, v_out);
    assert_eq!(
        i_out.trim(),
        "bad_scheme_ok,conn_refused_ok,malformed_resp_ok,empty_resp_ok"
    );
}

#[test]
fn runtime_rejects_invalid_bytecode_and_malformed_executables() {
    // 1. Wrong magic, bad version, truncated bytes, trailing garbage
    assert!(BytecodeModule::decode(b"").is_err());
    assert!(BytecodeModule::decode(b"BAD!").is_err());
    let mut bad_ver = LBC_MAGIC.to_vec();
    bad_ver.extend_from_slice(&LBC_FORMAT_VERSION.wrapping_add(1).to_le_bytes());
    assert!(BytecodeModule::decode(&bad_ver).is_err());

    // 2. Out-of-bounds jump & out-of-bounds constant index rejected cleanly by validator / VM
    let bad_jump = BytecodeModule {
        version: LBC_FORMAT_VERSION,
        optimized: false,
        main: FunctionChunk {
            name: "<main>".to_string(),
            arity: 0,
            max_locals: 0,
            upvalues: Vec::new(),
            constants: Vec::new(),
            instructions: vec![Instruction::Jump(999)],
            spans: vec![Span::new(1, 1)],
        },
    };
    assert!(Vm::with_writer(Vec::new()).run(&bad_jump).is_err());

    let bad_const = BytecodeModule {
        version: LBC_FORMAT_VERSION,
        optimized: false,
        main: FunctionChunk {
            name: "<main>".to_string(),
            arity: 0,
            max_locals: 0,
            upvalues: Vec::new(),
            constants: Vec::new(),
            instructions: vec![Instruction::LoadConst(42), Instruction::Return],
            spans: vec![Span::new(1, 1), Span::new(1, 1)],
        },
    };
    assert!(Vm::with_writer(Vec::new()).run(&bad_const).is_err());

    // 3. Malformed embedded native executable payloads
    // 3a. Valid trailer claiming payload_len larger than file
    let mut bogus_len_exe = b"FAKE_EXE".to_vec();
    bogus_len_exe.extend_from_slice(&999_999u64.to_le_bytes());
    bogus_len_exe.extend_from_slice(NATIVE_TRAILER_MAGIC);
    assert!(extract_embedded_lbc(&bogus_len_exe).is_err());

    // 3b. Valid trailer wrapping corrupt LBC bytes -> extract succeeds, decode fails cleanly
    let corrupt_bundle = bundle_bytes(b"FAKE_HOST_EXE", b"NOT_VALID_LBC_BYTES");
    let extracted = extract_embedded_lbc(&corrupt_bundle)
        .expect("extract should succeed")
        .expect("payload should exist");
    assert!(BytecodeModule::decode(&extracted).is_err());
}
