use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use likha::bytecode::BytecodeModule;
use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::{Interpreter, RuntimeError};
use likha::lexer::Lexer;
use likha::loader::resolve_imports_in_dir;
use likha::parser::Parser;
use likha::runtime::MAX_CALL_DEPTH;
use likha::sema::SemanticAnalyzer;
use likha::vm::Vm;

fn run_interpreter_source(source: &str, base_dir: Option<&Path>) -> Result<String, RuntimeError> {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let mut program = Parser::new(tokens).parse().expect("parse failed");
    if let Some(dir) = base_dir {
        program = resolve_imports_in_dir(program, dir).expect("import resolve failed");
    }
    let mut out = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut out);
        interp.execute(&program)?;
    }
    Ok(String::from_utf8(out).expect("utf-8"))
}

fn run_vm_source(
    source: &str,
    optimize: bool,
    base_dir: Option<&Path>,
) -> Result<String, RuntimeError> {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let mut program = Parser::new(tokens).parse().expect("parse failed");
    if let Some(dir) = base_dir {
        program = resolve_imports_in_dir(program, dir).expect("import resolve failed");
    }
    let module = Compiler::new(CompileOptions { optimize })
        .compile(&program)
        .expect("compile failed");
    let decoded = BytecodeModule::decode(&module.encode()).expect("decode failed");
    let mut out = Vec::new();
    {
        let mut machine = Vm::with_writer(&mut out);
        machine.run(&decoded)?;
    }
    Ok(String::from_utf8(out).expect("utf-8"))
}

fn assert_full_engine_parity(source: &str) -> String {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    SemanticAnalyzer::new()
        .analyze(&program)
        .expect("sema failed");

    let interp_out = run_interpreter_source(source, None).expect("interpreter failed");
    let vm_dbg = run_vm_source(source, false, None).expect("vm debug failed");
    let vm_rel = run_vm_source(source, true, None).expect("vm release failed");

    assert_eq!(
        interp_out, vm_dbg,
        "VM (debug) output diverged from Interpreter"
    );
    assert_eq!(
        interp_out, vm_rel,
        "VM (release) output diverged from Interpreter"
    );
    interp_out
}

fn assert_error_parity(source: &str) -> RuntimeError {
    let interp_err = run_interpreter_source(source, None).expect_err("expected interpreter error");
    let vm_dbg_err = run_vm_source(source, false, None).expect_err("expected vm debug error");
    let vm_rel_err = run_vm_source(source, true, None).expect_err("expected vm release error");

    assert_eq!(
        interp_err.message, vm_dbg_err.message,
        "VM (debug) error message diverged from Interpreter"
    );
    assert_eq!(
        interp_err.message, vm_rel_err.message,
        "VM (release) error message diverged from Interpreter"
    );
    interp_err
}

#[test]
fn compat_data_types_literals_operators_and_return_values() {
    let src = r#"
fn implicit_null():
    let x = 10

fn explicit_tuple(a, b):
    return (a + b, a * b, a % b)

let values = [
    42,
    -3.5,
    0,
    -0.0,
    true,
    false,
    null,
    "likha\t2.1",
    [1, 2, 3],
    (4, 5),
    {"k": 1}
]
for v in values:
    print(type_of(v) + ":" + str(v))

print(implicit_null())
print(type_of(implicit_null()))
let (s, p, m) = explicit_tuple(17, 5)
print(str(s) + "," + str(p) + "," + str(m))

# Precedence, truthiness, short-circuit, equality
print(2 + 3 * 4 - 10 / 2)
print((2 + 3) * (4 - 1))
print([1, (2, 3)] == [1, (2, 3)])
print([1, (2, 3)] != [1, (2, 4)])
print(false and (1 / 0))
print(true or (1 / 0))
print("" or "fallback")
print("ok" and 123)
print(!false)
print(!0)
print(![])
print(!{})
"#;

    let out = assert_full_engine_parity(src);
    assert!(out.contains("Number:42\n"));
    assert!(out.contains("Tuple:(4, 5)\n"));
    assert!(out.contains("null\nNull\n"));
    assert!(out.contains("22,85,2\n"));
    assert!(out.contains("9\n15\ntrue\ntrue\nfalse\ntrue\nfallback\n123\ntrue\ntrue\ntrue\ntrue\n"));
}

#[test]
fn compat_variables_scopes_shadowing_and_compound_assignments() {
    let src = r#"
let x = "global"
let total = 10

if true:
    let x = "if_block"
    total += 5
    if true:
        let x = "nested_if"
        total *= 2
        print(x)
    print(x)
print(x)
print(total)

let acc = 0
for i in range(1, 6):
    let x = i * 10
    if i == 3:
        continue
    acc += x
print(acc)
print(x)

let list_v = [10, 20, 30]
list_v[1] += 5
list_v[-1] -= 4
let dict_v = {"a": 8, "b": 3}
dict_v["a"] /= 2
dict_v["b"] %= 2
print(list_v)
print(dict_v["a"])
print(dict_v["b"])
"#;

    let out = assert_full_engine_parity(src);
    assert_eq!(
        out,
        "nested_if\nif_block\nglobal\n30\n120\nglobal\n[10, 25, 26]\n4\n1\n"
    );
}

#[test]
fn compat_functions_closures_higher_order_and_exact_recursion_limit() {
    let src = format!(
        r#"
fn apply_twice(f, v):
    return f(f(v))

fn make_adder(base):
    let offset = base
    fn add(n):
        offset += n
        return offset
    return add

let adder = make_adder(10)
print(adder(3))
print(adder(7))
print(apply_twice(fn(n): n * 2 + 1, 3))

# Closures captured inside a loop retain independent per-iteration values when bound in a block
let fns = []
for i in range(4):
    let captured = i
    push(fns, fn(): captured * 10)
let results = []
for f in fns:
    push(results, f())
print(results)

# Exact call-depth boundary: {} nested calls succeed on both Interpreter and VM
fn descend(depth):
    if depth <= 1:
        return 1
    return 1 + descend(depth - 1)

print(descend({}))
"#,
        MAX_CALL_DEPTH, MAX_CALL_DEPTH
    );

    let out = assert_full_engine_parity(&src);
    assert_eq!(
        out,
        format!("13\n20\n15\n[0, 10, 20, 30]\n{}\n", MAX_CALL_DEPTH)
    );

    // One level deeper (MAX_CALL_DEPTH + 1) must fail identically on all engines!
    let overflow_src = format!(
        r#"
fn descend(depth):
    if depth <= 1:
        return 1
    return 1 + descend(depth - 1)

print(descend({}))
"#,
        MAX_CALL_DEPTH + 1
    );
    let err = assert_error_parity(&overflow_src);
    assert_eq!(
        err.message,
        format!(
            "Maximum call depth ({}) exceeded while calling 'descend'.",
            MAX_CALL_DEPTH
        )
    );
}

#[test]
fn compat_classes_inheritance_super_bound_methods_and_ctor_limit() {
    let src = r#"
class Grand:
    fn init(self, tag):
        self.tag = tag
        self.count = 0

    fn label(self):
        return "G:" + self.tag

class Parent(Grand):
    fn init(self, tag, bonus):
        super.init(tag)
        self.bonus = bonus

    fn label(self):
        return super.label() + "|P:" + str(self.bonus)

class Child(Parent):
    fn init(self, tag, bonus):
        super.init(tag, bonus)
        self.extra = fn(x): x + self.bonus
        return "ignored_return_value"

    fn bump(self, delta):
        self.count += delta
        return self.count

    fn label(self):
        return super.label() + "|C:" + str(self.count)

let c = Child("alpha", 5)
print(is_instance(c, Child))
print(is_instance(c, Parent))
print(is_instance(c, Grand))
let bound_bump = c.bump
print(bound_bump(4))
print(c.bump(6))
print(c.extra(10))
print(c.label())
"#;

    let out = assert_full_engine_parity(src);
    assert_eq!(out, "true\ntrue\ntrue\n4\n10\n15\nG:alpha|P:5|C:10\n");

    // Recursive constructor call depth overflow must produce identical message on both engines!
    let recursive_ctor = r#"
class LoopCtor:
    fn init(self):
        let _next = LoopCtor()

let _x = LoopCtor()
"#;
    let err = assert_error_parity(recursive_ctor);
    assert_eq!(
        err.message,
        format!(
            "Maximum call depth ({}) exceeded while calling 'LoopCtor.init'.",
            MAX_CALL_DEPTH
        )
    );
}

#[test]
fn compat_try_catch_cross_frame_unwinding_and_error_message_parity() {
    let src = r#"
fn level3(mode):
    if mode == "div":
        return 1 / 0
    elif mode == "idx":
        let xs = [1, 2]
        return xs[9]
    elif mode == "num":
        return num("nope")
    elif mode == "tuple":
        let t = (1, 2)
        t[0] = 9
        return t
    return "ok"

fn level2(mode):
    return level3(mode)

fn level1(mode):
    try:
        return level2(mode)
    catch err:
        return "CAUGHT:" + err

for mode in ["div", "idx", "num", "tuple", "ok"]:
    print(level1(mode))

# Nested try/catch where inner catches and outer does not trigger
try:
    try:
        let _x = 10 % 0
    catch inner_err:
        print("INNER:" + inner_err)
    print("AFTER_INNER")
catch outer_err:
    print("OUTER_SHOULD_NOT_RUN:" + outer_err)

# Catching call-depth overflow and continuing cleanly
fn infinite():
    return infinite()

try:
    infinite()
catch depth_err:
    print("DEPTH_CAUGHT:" + depth_err)
print("RECOVERED")
"#;

    let out = assert_full_engine_parity(src);
    assert!(out.contains("CAUGHT:Division by zero.\n"));
    assert!(out.contains("CAUGHT:Index 9 out of bounds for length 2.\n"));
    assert!(out.contains("INNER:Modulo by zero.\nAFTER_INNER\n"));
    assert!(!out.contains("OUTER_SHOULD_NOT_RUN"));
    assert!(out.contains(&format!(
        "DEPTH_CAUGHT:Maximum call depth ({}) exceeded while calling 'infinite'.\nRECOVERED\n",
        MAX_CALL_DEPTH
    )));

    // Uncaught error message exact parity across Interpreter, VM debug, and VM release
    for bad_program in [
        "print(1 / 0)\n",
        "print(5 % 0)\n",
        "let xs = [1, 2]\nprint(xs[5])\n",
        "let xs = [1, 2]\nprint(xs[-5])\n",
        "let d = {\"a\": 1}\nprint(d[\"missing\"])\n",
        "let n = 7\nn()\n",
        "fn f(a, b):\n    return a + b\nf(1)\n",
        "class Box:\n    fn init(self, v):\n        self.v = v\nBox()\n",
        "let t = (1, 2)\nt[0] = 99\n",
        "print(num(\"not_a_number\"))\n",
    ] {
        let _ = assert_error_parity(bad_program);
    }
}

#[test]
fn compat_file_io_and_sqlite_operations_match_across_engines() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("likha_v21_m2_io_{}_{}", std::process::id(), nanos));
    fs::create_dir_all(&root).unwrap();

    let run_io_script = |suffix: &str, mode: &str| -> String {
        let file_path = root
            .join(format!("note_{}.txt", suffix))
            .to_string_lossy()
            .replace('\\', "/");
        let missing_path = root
            .join(format!("missing_{}.txt", suffix))
            .to_string_lossy()
            .replace('\\', "/");
        let db_path = root
            .join(format!("compat_{}.db", suffix))
            .to_string_lossy()
            .replace('\\', "/");

        let src = format!(
            r#"
import database

let p = "{file_path}"
print(file_exists(p))
write_file(p, "hello-likha")
print(file_exists(p))
print(read_file(p))
delete_file(p)
print(file_exists(p))

try:
    read_file("{missing_path}")
catch err:
    print("READ_ERR_OK")

let db = database.connect("sqlite://{db_path}")
db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, qty INTEGER NOT NULL)")
db.execute("INSERT INTO items (name, qty) VALUES (?, ?)", ["Notebook", 5])
db.begin()
db.execute("INSERT INTO items (name, qty) VALUES (?, ?)", ["TempItem", 1])
db.rollback()
db.begin()
db.execute("INSERT INTO items (name, qty) VALUES (?, ?)", ["Pen", 12])
db.commit()

print(db.scalar("SELECT COUNT(*) FROM items"))
let rows = db.query("SELECT name, qty FROM items ORDER BY id ASC")
for r in rows:
    print(r["name"] + ":" + str(r["qty"]))
db.close()

try:
    db.query("SELECT 1")
catch cerr:
    print("CLOSED_DB_ERR:" + cerr)
"#
        );

        match mode {
            "interp" => run_interpreter_source(&src, Some(&root)).expect("interp io failed"),
            "vm_dbg" => run_vm_source(&src, false, Some(&root)).expect("vm dbg io failed"),
            "vm_rel" => run_vm_source(&src, true, Some(&root)).expect("vm rel io failed"),
            _ => unreachable!(),
        }
    };

    let out_interp = run_io_script("interp", "interp");
    let out_vm_dbg = run_io_script("vm_dbg", "vm_dbg");
    let out_vm_rel = run_io_script("vm_rel", "vm_rel");

    assert_eq!(out_interp, out_vm_dbg);
    assert_eq!(out_interp, out_vm_rel);
    assert!(out_interp.contains(
        "false\ntrue\nhello-likha\nfalse\nREAD_ERR_OK\n2\nNotebook:5\nPen:12\nCLOSED_DB_ERR:"
    ));

    let _ = fs::remove_dir_all(&root);
}
