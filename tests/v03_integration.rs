use std::io::Cursor;

use likha::interpreter::Interpreter;
use likha::lexer::Lexer;
use likha::parser::Parser;
use likha::repl::run_repl;

fn run_ok(source: &str) -> String {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    let mut out = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut out);
        interp.execute(&program).expect("runtime failed");
    }
    String::from_utf8(out).expect("utf-8 output")
}

#[test]
fn executes_v03_demo_file() {
    let source =
        std::fs::read_to_string("examples/v03_demo.src").expect("examples/v03_demo.src missing");
    let output = run_ok(&source);
    assert!(output
        .contains("Word counts: {\"rust\": 2, \"is\": 2, \"fast\": 1, \"and\": 1, \"fun\": 1}\n"));
    assert!(output.contains("Keys: rust, is, fast, and, fun\n"));
    assert!(output.contains("Squares: [1, 4, 9, 16, 25]\n"));
    assert!(output.contains("Min/Max: 1 / 25\n"));
    assert!(output.contains("10 / 2 = 5\n"));
    assert!(output.contains("Caught error: Division by zero.\n"));
    assert!(output.contains("10 / 0 = null\n"));
}

#[test]
fn supports_dicts_iteration_equality_and_builtins() {
    let src = "\
let user = {
    \"name\": \"Romar\",
    \"age\": 22,
}
print(type_of(user))
print(len(user))
print(user[\"name\"])
user[\"age\"] += 1
user[\"role\"] = \"dev\"
print(keys(user))
print(values(user))
print(\"role\" in user)
print(\"missing\" in user)
print(remove(user, \"role\"))
print(len(user))
print({\"a\": 1, \"b\": 2} == {\"b\": 2, \"a\": 1})

let seen = []
for k in user:
    push(seen, k)
print(join(seen, \"-\"))
";
    assert_eq!(
        run_ok(src),
        "Dict\n2\nRomar\n[\"name\", \"age\", \"role\"]\n[\"Romar\", 23, \"dev\"]\ntrue\nfalse\ndev\n2\ntrue\nname-age\n"
    );
}

#[test]
fn supports_compound_assignments_and_membership() {
    let src = "\
let x = 10
x += 5
x -= 3
x *= 2
x /= 4
x %= 4
print(x)

let s = \"hello\"
s += \"!\"
print(s)

let xs = [1, 2, 3]
xs[0] += 9
print(xs)
print(remove(xs, -1))
print(xs)

print(\"ell\" in \"hello\")
print(10 in xs)
print(99 in xs)
";
    assert_eq!(
        run_ok(src),
        "2\nhello!\n[10, 2, 3]\n3\n[10, 2]\ntrue\ntrue\nfalse\n"
    );
}

#[test]
fn supports_lambdas_closures_and_math_string_builtins() {
    let src = "\
let add = fn(a, b): a + b
print(add(3, 4))

fn make_scaler(k):
    return fn(v): v * k

let triple = make_scaler(3)
print(triple(14))

print(abs(-42))
print(min(9, 2, 7))
print(max(9, 2, 7))
print(min([\"pear\", \"apple\", \"mango\"]))
print(split(\"a,b,c\", \",\"))
print(join([1, 2, 3], \":\"))
";
    assert_eq!(
        run_ok(src),
        "7\n42\n42\n2\n9\napple\n[\"a\", \"b\", \"c\"]\n1:2:3\n"
    );
}

#[test]
fn supports_try_catch_including_return_and_nested_errors() {
    let src = "\
try:
    let d = {\"a\": 1}
    print(d[\"missing\"])
catch e:
    print(\"caught: \" + e)

try:
    print(\"no error\")
catch:
    print(\"should not run\")

let found = false
for i in range(5):
    try:
        if i == 2:
            break
    catch:
        print(\"bad\")
    found = i
print(found)
";
    assert_eq!(
        run_ok(src),
        "caught: Key 'missing' not found.\nno error\n1\n"
    );
}

#[test]
fn repl_supports_multiline_dicts_and_lambdas() {
    let session = "\
let cfg = {
    \"host\": \"localhost\",
    \"port\": 8080
}
cfg[\"port\"]
let inc = fn(x): x + 1
inc(41)
:exit
";
    let mut out = Vec::new();
    let mut err = Vec::new();
    run_repl(Cursor::new(session), &mut out, &mut err).unwrap();

    let stdout = String::from_utf8(out).unwrap();
    let stderr = String::from_utf8(err).unwrap();

    assert!(stderr.is_empty(), "unexpected stderr: {}", stderr);
    assert!(stdout.contains("8080\n"));
    assert!(stdout.contains("42\n"));
}
