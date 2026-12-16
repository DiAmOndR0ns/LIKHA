use std::fs;
use std::path::Path;
use std::process::Command;

use likha::bytecode::BytecodeModule;
use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::Interpreter;
use likha::loader::load_file_with_imports;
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
    let decoded = BytecodeModule::decode(&module.encode()).expect("lbc decode failed");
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
fn executes_phase1_sqlite_demo_identically_on_interpreter_and_vm() {
    let out = run_both_engines_from_file(Path::new("examples/phase1_sqlite_demo.src"));
    assert!(out.contains("Connected: <database sqlite::memory: (open)> (open=true)"));
    assert!(out.contains("Inserted student IDs: 1, 2"));
    assert!(out.contains("Updated rows: 1"));
    assert!(out.contains("Lookup Romar: Romar (BSIT, GPA 1.1)"));
    assert!(out.contains("All students (3):"));
    assert!(!out.contains("Ghost Student"), "rollback failed: {}", out);
    assert!(out.contains("Deleted rows: 1"));
    assert!(out.contains("Expected error on closed DB: Database connection is closed."));
}

#[test]
fn prevents_sql_injection_handles_errors_and_supports_module_alias() {
    let base = std::env::temp_dir().join(format!("likha_p1_sec_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let entry = base.join("sec.src");

    fs::write(
        &entry,
        r#"import database as db_mod

let db = db_mod.connect("sqlite://:memory:")
db.execute("""
    CREATE TABLE users (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        username TEXT NOT NULL UNIQUE
    )
""")

# Parameterized query stores SQL injection payload harmlessly as data.
let payload = "admin'; DROP TABLE users; --"
db.execute("INSERT INTO users (username) VALUES (?)", [payload])
let row = db.query_one("SELECT username FROM users WHERE username = ?", (payload,))
print(row["username"])
print(db.query_one("SELECT username FROM users WHERE username = ?", ["missing"]))

# Bound method stored in variable works on both interpreter and VM.
let run_q = db.query
print(len(run_q("SELECT * FROM users")))

# UNIQUE constraint violation caught cleanly.
try:
    db.execute("INSERT INTO users (username) VALUES (?)", [payload])
catch err:
    print("unique_caught")

# Malformed SQL caught cleanly.
try:
    db.query("SELEC * FROM users")
catch err:
    print("syntax_caught")

db.close()
"#,
    )
    .unwrap();

    let out = run_both_engines_from_file(&entry);
    let _ = fs::remove_dir_all(&base);

    let expected = "\
admin'; DROP TABLE users; --
null
1
unique_caught
syntax_caught
";
    assert_eq!(out, expected);
}

#[test]
fn persists_sqlite_file_across_connections_and_standalone_exe() {
    let base = std::env::temp_dir().join(format!("likha_p1_file_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    let db_path = base.join("students.db");
    let db_uri = format!("sqlite://{}", db_path.to_string_lossy().replace('\\', "/"));
    let entry = base.join("persist.src");

    fs::write(
        &entry,
        format!(
            r#"import database

let db1 = database.connect("{uri}")
db1.execute("CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL)")
db1.execute("DELETE FROM notes")
db1.execute("INSERT INTO notes (body) VALUES (?)", ["Saved to SQLite"])
db1.close()

let db2 = database.connect("{uri}")
let row = db2.query_one("SELECT body FROM notes")
print(row["body"])
db2.close()
"#,
            uri = db_uri
        ),
    )
    .unwrap();

    assert_eq!(run_both_engines_from_file(&entry), "Saved to SQLite\n");
    assert!(db_path.exists(), "SQLite database file was not created");

    // Verify standalone native executable includes bundled SQLite seamlessly!
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let ext = Target::host().exe_extension();
    let exe_name = if ext.is_empty() {
        "sqlite_app"
    } else {
        "sqlite_app.exe"
    };
    let out_exe = base.join(exe_name);

    let build = Command::new(likha_bin)
        .args(["build"])
        .arg(&entry)
        .args(["--emit", "exe", "--release", "-o"])
        .arg(&out_exe)
        .output()
        .expect("build failed");
    assert!(
        build.status.success(),
        "build stderr: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&out_exe).output().expect("run exe failed");
    let _ = fs::remove_dir_all(&base);
    assert!(run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"),
        "Saved to SQLite\n"
    );
}

#[test]
fn rejects_unknown_native_module_with_clear_error() {
    let base = std::env::temp_dir().join(format!("likha_p1_unknown_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let entry = base.join("bad_mod.src");
    fs::write(&entry, "import nonexistent_mod\n").unwrap();

    let err = load_file_with_imports(&entry).unwrap_err();
    let _ = fs::remove_dir_all(&base);
    assert!(err
        .message
        .contains("Unknown native module 'nonexistent_mod'"));
}
