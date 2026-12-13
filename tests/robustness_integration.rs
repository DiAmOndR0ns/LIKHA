use std::io::Cursor;

use likha::diagnostic::{format_lex_error, format_parse_error, format_runtime_error};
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
fn executes_demo_example_file() {
    let source = std::fs::read_to_string("examples/demo.src").expect("examples/demo.src missing");
    assert_eq!(
        run_ok(&source),
        "Adult\n0\n1\n2\n3\n4\nHello, Romar\n3\n2\n1\n"
    );
}

#[test]
fn handles_empty_whitespace_and_comment_only_programs() {
    assert_eq!(run_ok(""), "");
    assert_eq!(run_ok("   \n\n  \r\n"), "");
    assert_eq!(run_ok("# just a comment\n# second comment"), "");
}

#[test]
fn executes_crlf_and_lf_programs_identically() {
    let lf = "\
let n = 0
while n < 3:
    # comment inside loop

    if n == 1:
        print(\"one\")
    else:
        print(n)
    n = n + 1
";
    let crlf = lf.replace('\n', "\r\n");
    let expected = "0\none\n2\n";
    assert_eq!(run_ok(lf), expected);
    assert_eq!(run_ok(&crlf), expected);
}

#[test]
fn handles_multiline_parentheses_and_deep_dedents() {
    let src = "\
let sum = (
    1 +
    2 * (3 + 4)
)
print(sum)

if true:
    if true:
        if true:
            print(\"deep\")
print(\"after\")
";
    assert_eq!(run_ok(src), "15\ndeep\nafter\n");
}

#[test]
fn handles_truthiness_negative_zero_escapes_and_shadowing() {
    let src = "\
print(-0)
print(\"line1\\nline2\")
let v = \"global\"
fn check(v):
    if \"\":
        print(\"bad\")
    else:
        print(v)
    if 0:
        print(\"bad\")
    if null:
        print(\"bad\")
    if !null:
        print(\"ok\")
check(\"param\")
print(v)
";
    assert_eq!(run_ok(src), "0\nline1\nline2\nparam\nok\nglobal\n");
}

#[test]
fn formats_lex_parse_and_runtime_diagnostics_with_carets() {
    let lex_src = "let x = @\n";
    let lex_err = Lexer::new(lex_src).scan_tokens().unwrap_err();
    let lex_msg = format_lex_error(lex_src, Some("bad.src"), &lex_err[0]);
    assert!(lex_msg.contains("Lex error:"));
    assert!(lex_msg.contains("bad.src:1:9"));
    assert!(lex_msg.contains("1 | let x = @"));
    assert!(lex_msg.contains("  |         ^"));

    let parse_src = "let x 1\n";
    let tokens = Lexer::new(parse_src).scan_tokens().unwrap();
    let parse_err = Parser::new(tokens).parse().unwrap_err();
    let parse_msg = format_parse_error(parse_src, Some("bad.src"), &parse_err[0]);
    assert!(parse_msg.contains("Parse error:"));
    assert!(parse_msg.contains("bad.src:1:7"));
    assert!(parse_msg.contains("1 | let x 1"));

    let rt_src = "let a = 1\nprint(a / 0)\n";
    let tokens = Lexer::new(rt_src).scan_tokens().unwrap();
    let program = Parser::new(tokens).parse().unwrap();
    let mut out = Vec::new();
    let rt_err = Interpreter::with_writer(&mut out)
        .execute(&program)
        .unwrap_err();
    let rt_msg = format_runtime_error(rt_src, Some("bad.src"), &rt_err);
    assert!(rt_msg.contains("Runtime error: Division by zero."));
    assert!(rt_msg.contains("bad.src:2:9"));
    assert!(rt_msg.contains("2 | print(a / 0)"));
}

#[test]
fn repl_handles_multiline_functions_parentheses_and_help() {
    let session = "\
:help
fn double_print(n):
    print(n * 2)

double_print(
    21
)
:quit
";
    let mut out = Vec::new();
    let mut err = Vec::new();
    run_repl(Cursor::new(session), &mut out, &mut err).unwrap();

    let stdout = String::from_utf8(out).unwrap();
    let stderr = String::from_utf8(err).unwrap();

    assert!(stderr.is_empty(), "unexpected stderr: {}", stderr);
    assert!(stdout.contains("REPL commands:"));
    assert!(stdout.contains("42\n"));
}
