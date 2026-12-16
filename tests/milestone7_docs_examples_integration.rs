use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use likha::{compiler, interpreter, loader, sema, vm};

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

fn run_parity_snippet(dir: &Path, name: &str, code: &str) -> String {
    let file_path = dir.join(name);
    fs::write(&file_path, code).unwrap();
    let (_, program) = loader::load_file_with_imports(&file_path)
        .unwrap_or_else(|e| panic!("{} load failed: {}", name, e));
    sema::SemanticAnalyzer::new()
        .analyze(&program)
        .unwrap_or_else(|errs| panic!("{} sema failed: {:?}", name, errs));

    let mut interp_out = Vec::new();
    interpreter::Interpreter::with_writer(&mut interp_out)
        .execute(&program)
        .unwrap_or_else(|e| panic!("{} interp failed: {}", name, e));

    let module = compiler::Compiler::new(compiler::CompileOptions { optimize: true })
        .compile(&program)
        .unwrap_or_else(|e| panic!("{} compile failed: {}", name, e));
    let mut vm_out = Vec::new();
    vm::Vm::with_writer(&mut vm_out)
        .run(&module)
        .unwrap_or_else(|e| panic!("{} vm failed: {}", name, e));

    assert_eq!(
        interp_out, vm_out,
        "interpreter/VM output mismatch in {}",
        name
    );
    String::from_utf8(vm_out).unwrap().replace("\r\n", "\n")
}

#[test]
fn all_ecosystem_documentation_files_exist_and_are_complete() {
    let required_docs = [
        "README.md",
        "LANGUAGE_SPEC.md",
        "ARCHITECTURE.md",
        "COMPATIBILITY.md",
        "DEPLOYMENT.md",
        "CONTRIBUTING.md",
        "CHANGELOG.md",
        "RELEASE_PROCESS.md",
        "docs/GETTING_STARTED.md",
        "docs/CLI.md",
        "docs/STDLIB.md",
        "docs/BACKEND_TUTORIAL.md",
    ];
    for doc in required_docs {
        let p = Path::new(doc);
        assert!(p.is_file(), "Missing required release doc '{}'", doc);
        let content = fs::read_to_string(p).unwrap();
        assert!(
            content.len() > 200,
            "Release doc '{}' appears unexpectedly short ({} bytes)",
            doc,
            content.len()
        );
    }
}

#[test]
fn documented_spec_getting_started_and_stdlib_examples_pass_on_both_engines() {
    let dir = unique_temp_dir("likha_m7_docs");

    // 1. docs/GETTING_STARTED.md hello.src
    let hello_out = run_parity_snippet(
        &dir,
        "hello.src",
        r#"
import datetime

fn greet(name):
    return "Mabuhay, " + name + "! (" + datetime.now_iso() + ")"

print(greet("Likha"))
"#,
    );
    assert!(
        hello_out.starts_with("Mabuhay, Likha! ("),
        "got: {}",
        hello_out
    );

    // 2. docs/GETTING_STARTED.md math_test.src
    let _ = run_parity_snippet(
        &dir,
        "math_test.src",
        r#"
import testing

fn square(x):
    return x * x

testing.assert_eq(square(6), 36)
testing.assert_ne(square(3), 10)
"#,
    );

    // 3. LANGUAGE_SPEC.md OOP + super + try/catch + loops
    let spec_out = run_parity_snippet(
        &dir,
        "spec_oop.src",
        r#"
class Animal:
    fn init(self, name):
        self.name = name

    fn speak(self):
        return self.name + " makes a sound"

class Dog(Animal):
    fn speak(self):
        return super.speak() + " (woof!)"

let d = Dog("Bantay")
print(d.speak())

try:
    let x = 10 / 0
catch err:
    print("Caught error")
"#,
    );
    assert_eq!(spec_out, "Bantay makes a sound (woof!)\nCaught error\n");

    // 4. docs/STDLIB.md database snippet (adapted to :memory:)
    let db_out = run_parity_snippet(
        &dir,
        "stdlib_db.src",
        r#"
import database
import testing

let db = database.connect("sqlite://:memory:")
db.set_busy_timeout(5000)
db.migrate([
    {
        "version": 1,
        "name": "init_users",
        "sql": """
            CREATE TABLE IF NOT EXISTS users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL
            );
        """,
    },
])
db.execute("INSERT INTO users (name) VALUES (?)", ["Romar"])
let rows = db.query("SELECT * FROM users")
let first = db.query_one("SELECT * FROM users WHERE id = ?", [1])
let count = db.scalar("SELECT COUNT(*) FROM users")
let table_names = db.tables()
testing.assert_eq(len(rows), 1)
testing.assert_eq(first["name"], "Romar")
testing.assert_eq(count, 1)
testing.assert_contains(table_names, "users")
db.checkpoint()
db.close()
print("STDLIB_DOC_OK")
"#,
    );
    assert_eq!(db_out.trim(), "STDLIB_DOC_OK");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_version_and_help_expose_full_v2_ecosystem_commands() {
    let ver = Command::new(likha_bin()).arg("--version").output().unwrap();
    assert!(ver.status.success());
    assert_eq!(
        String::from_utf8_lossy(&ver.stdout).trim(),
        format!("Likha v{}", env!("CARGO_PKG_VERSION"))
    );

    let help = Command::new(likha_bin()).arg("--help").output().unwrap();
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    for expected in [
        "likha init",
        "likha add",
        "likha remove",
        "likha install",
        "likha update",
        "likha publish",
        "likha run",
        "likha check",
        "likha test",
        "likha bench",
        "likha fmt",
        "likha build",
        "likha disasm",
        "likha lsp",
        "likha dap",
        "likha target list",
    ] {
        assert!(
            text.contains(expected),
            "help missing '{}':\n{}",
            expected,
            text
        );
    }
}
