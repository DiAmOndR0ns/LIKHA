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
    String::from_utf8(out).expect("valid utf-8")
}

#[test]
fn executes_v02_demo_file() {
    let source =
        std::fs::read_to_string("examples/v02_demo.src").expect("examples/v02_demo.src missing");
    let output = run_ok(&source);
    assert!(output.contains("FizzBuzz(1..15) count: 15\n"));
    assert!(output.contains("\"Fizz\", \"4\", \"Buzz\""));
    assert!(output.contains("\"FizzBuzz\"]\n"));
    assert!(output.contains("10 + 32 = 42\n"));
    assert!(output.contains("Updated list: [10, 99, 30], last = 30\n"));
}

#[test]
fn supports_returning_closures_and_chained_calls() {
    let src = "\
fn make_multiplier(factor):
    fn mul(x):
        return x * factor
    return mul

print(make_multiplier(3)(7))
let double = make_multiplier(2)
print(double(21))
";
    assert_eq!(run_ok(src), "21\n42\n");
}

#[test]
fn supports_multiline_lists_nested_indexing_and_string_iteration() {
    let src = "\
let matrix = [
    [1, 2],
    [3, 4],
]
matrix[1][0] = 30
print(matrix[1][0])

let letters = []
for ch in \"abc\":
    push(letters, ch)
print(letters)
";
    assert_eq!(run_ok(src), "30\n[\"a\", \"b\", \"c\"]\n");
}

#[test]
fn supports_range_variants_and_while_break_continue() {
    let src = "\
print(range(4))
print(range(2, 5))
print(range(5, 0, -2))

let i = 0
let collected = []
while i < 10:
    i = i + 1
    if i % 2 == 0:
        continue
    if i > 7:
        break
    push(collected, i)
print(collected)
";
    assert_eq!(
        run_ok(src),
        "[0, 1, 2, 3]\n[2, 3, 4]\n[5, 3, 1]\n[1, 3, 5, 7]\n"
    );
}

#[test]
fn repl_supports_v02_return_and_multiline_lists() {
    let session = "\
fn square(n):
    return n * n

square(9)
let xs = [
    1,
    2,
    3
]
len(xs)
:exit
";
    let mut out = Vec::new();
    let mut err = Vec::new();
    run_repl(Cursor::new(session), &mut out, &mut err).unwrap();

    let stdout = String::from_utf8(out).unwrap();
    let stderr = String::from_utf8(err).unwrap();

    assert!(stderr.is_empty(), "unexpected stderr: {}", stderr);
    assert!(stdout.contains("81\n"));
    assert!(stdout.contains("3\n"));
}
