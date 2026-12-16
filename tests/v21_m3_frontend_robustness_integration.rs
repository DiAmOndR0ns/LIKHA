use likha::compiler::{CompileOptions, Compiler};
use likha::diagnostic::{format_lex_error, format_parse_error};
use likha::interpreter::Interpreter;
use likha::lexer::Lexer;
use likha::parser::{Parser, MAX_BLOCK_DEPTH, MAX_EXPR_DEPTH};
use likha::sema::SemanticAnalyzer;
use likha::vm::Vm;

#[test]
fn handles_empty_and_extremely_long_identifiers() {
    // 1. Empty & comment-only files
    for src in ["", "\n\n\r\n", "# only a comment\n   \n# another\n"] {
        let tokens = Lexer::new(src).scan_tokens().expect("lex failed");
        let program = Parser::new(tokens).parse().expect("parse failed");
        SemanticAnalyzer::new()
            .analyze(&program)
            .expect("sema failed");
        let module = Compiler::new(CompileOptions { optimize: true })
            .compile(&program)
            .expect("compile failed");
        let mut interp_out = Vec::new();
        Interpreter::with_writer(&mut interp_out)
            .execute(&program)
            .expect("interp failed");
        let mut vm_out = Vec::new();
        Vm::with_writer(&mut vm_out)
            .run(&module)
            .expect("vm failed");
        assert!(interp_out.is_empty());
        assert!(vm_out.is_empty());
    }

    // 2. Extremely long identifier (16,384 chars) works end-to-end on both engines
    let long_ident = format!("v_{}", "a".repeat(16_382));
    let src = format!("let {id} = 123\nprint({id} + 7)\n", id = long_ident);
    let tokens = Lexer::new(&src).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    SemanticAnalyzer::new()
        .analyze(&program)
        .expect("sema failed");
    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&program)
        .expect("compile failed");

    let mut interp_out = Vec::new();
    Interpreter::with_writer(&mut interp_out)
        .execute(&program)
        .expect("interp failed");
    let mut vm_out = Vec::new();
    Vm::with_writer(&mut vm_out)
        .run(&module)
        .expect("vm failed");
    assert_eq!(String::from_utf8(interp_out).unwrap(), "130\n");
    assert_eq!(String::from_utf8(vm_out).unwrap(), "130\n");
}

#[test]
fn rejects_deeply_nested_expressions_and_blocks_without_stack_overflow() {
    // 1. Deeply nested parentheses (250 levels)
    let deep_parens = format!("let x = {}1{}\n", "(".repeat(250), ")".repeat(250));
    let tokens = Lexer::new(&deep_parens).scan_tokens().expect("lex failed");
    let errs = Parser::new(tokens)
        .parse()
        .expect_err("expected nesting error for deep parens");
    assert!(
        errs.iter().any(|e| e.message.contains(&format!(
            "Maximum expression nesting depth ({})",
            MAX_EXPR_DEPTH
        ))),
        "unexpected errors: {:?}",
        errs
    );

    // 2. Deeply nested lists (200 levels)
    let deep_lists = format!("let x = {}1{}\n", "[".repeat(200), "]".repeat(200));
    let tokens = Lexer::new(&deep_lists).scan_tokens().expect("lex failed");
    let errs = Parser::new(tokens)
        .parse()
        .expect_err("expected nesting error for deep lists");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("Maximum expression nesting depth")),
        "unexpected errors: {:?}",
        errs
    );

    // 3. Deeply nested unary operators (200 levels)
    let deep_unary = format!("let x = {}true\n", "!".repeat(200));
    let tokens = Lexer::new(&deep_unary).scan_tokens().expect("lex failed");
    let errs = Parser::new(tokens)
        .parse()
        .expect_err("expected nesting error for deep unary");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("Maximum expression nesting depth")),
        "unexpected errors: {:?}",
        errs
    );

    // 4. Deeply nested indented blocks (120 levels)
    let mut deep_blocks = String::new();
    for depth in 0..120 {
        deep_blocks.push_str(&"    ".repeat(depth));
        deep_blocks.push_str("if true:\n");
    }
    deep_blocks.push_str(&"    ".repeat(120));
    deep_blocks.push_str("print(1)\n");
    let tokens = Lexer::new(&deep_blocks).scan_tokens().expect("lex failed");
    let errs = Parser::new(tokens)
        .parse()
        .expect_err("expected nesting error for deep blocks");
    assert!(
        errs.iter().any(|e| e.message.contains(&format!(
            "Maximum block nesting depth ({})",
            MAX_BLOCK_DEPTH
        ))),
        "unexpected errors: {:?}",
        errs
    );
}

#[test]
fn rejects_malformed_declarations_imports_and_unclosed_delimiters() {
    // Lexer-level delimiter & string & escape & character & numeric overflow cases
    let lex_cases = [
        (
            "let s = \"unterminated\n",
            "Unterminated string literal",
            1usize,
        ),
        (
            "let s = 'unterminated\n",
            "Unterminated string literal",
            1usize,
        ),
        (
            "let x = 1\nlet s = \"\"\"line1\nline2\n",
            "Unterminated multiline string literal",
            2usize,
        ),
        (
            "let s = \"bad\\qescape\"\n",
            "Unknown escape sequence '\\q'",
            1usize,
        ),
        (
            "let s = \"\"\"\\z\"\"\"\n",
            "Unknown escape sequence '\\z'",
            1usize,
        ),
        ("let x = @1\n", "Unexpected character '@'", 1usize),
        ("let x = $foo\n", "Unexpected character '$'", 1usize),
        ("let x = `bar`\n", "Unexpected character '`'", 1usize),
        ("let x = (1 + 2\n", "Unclosed '('", 1usize),
        ("let x = [1, 2\n", "Unclosed '['", 1usize),
        ("let x = {\"a\": 1\n", "Unclosed '{'", 1usize),
    ];

    for (src, expected_msg, expected_line) in lex_cases {
        let errs = Lexer::new(src)
            .scan_tokens()
            .expect_err(&format!("expected lex error for: {:?}", src));
        assert!(
            errs.iter().any(|e| e.message.contains(expected_msg)),
            "for {:?}, expected {:?}, got {:?}",
            src,
            expected_msg,
            errs
        );
        assert_eq!(
            errs[0].line, expected_line,
            "wrong line for {:?}: {:?}",
            src, errs[0]
        );
        // Ensure diagnostic formatter never panics on any lex error
        let formatted = format_lex_error(src, Some("bad.src"), &errs[0]);
        assert!(formatted.contains("bad.src:"));
    }

    // Extremely large numeric literal (> f64::MAX) must fail cleanly instead of producing infinity
    let huge_num = format!("let big = {}\n", "9".repeat(400));
    let huge_errs = Lexer::new(&huge_num)
        .scan_tokens()
        .expect_err("expected numeric overflow error");
    assert!(
        huge_errs[0]
            .message
            .contains("overflows 64-bit float range"),
        "got {:?}",
        huge_errs
    );

    // Finite large numeric literal (1e300) still lexes & parses cleanly
    let finite_big = format!("let big = 1{}\n", "0".repeat(300));
    let tokens = Lexer::new(&finite_big)
        .scan_tokens()
        .expect("1e300 should lex");
    Parser::new(tokens).parse().expect("1e300 should parse");

    // Parser-level malformed functions, variable declarations, imports, and blocks
    let parse_cases = [
        "fn\n",
        "fn ():\n    return 1\n",
        "fn 123():\n    return 1\n",
        "fn dup(a, a):\n    return a\n",
        "fn no_body(a):\n",
        "let\n",
        "let = 1\n",
        "let 123 = 1\n",
        "let x =\n",
        "import\n",
        "import 123\n",
        "import \"a.src\" as\n",
        "import \"a.src\" as 123\n",
        "class\n",
        "class 123:\n    fn init(self):\n        let x = 1\n",
        "if true:\n",
        "while:\n    print(1)\n",
        "for in [1, 2]:\n    print(1)\n",
        "try:\n    print(1)\n",
    ];

    for src in parse_cases {
        let tokens = Lexer::new(src)
            .scan_tokens()
            .unwrap_or_else(|e| panic!("unexpected lex error for {:?}: {:?}", src, e));
        let errs = Parser::new(tokens)
            .parse()
            .expect_err(&format!("expected parse error for {:?}", src));
        assert!(!errs.is_empty());
        assert!(errs[0].line >= 1 && errs[0].column >= 1);
        let formatted = format_parse_error(src, Some("broken.src"), &errs[0]);
        assert!(formatted.contains("Parse error:"));
    }
}

#[test]
fn parser_recovers_with_accurate_locations_and_bounds_error_floods() {
    let src = "let ok = 1\nlet = 2\nlet also_ok = 3\nfn 99():\n    return 0\n";
    let tokens = Lexer::new(src).scan_tokens().expect("lex failed");
    let errs = Parser::new(tokens).parse().expect_err("expected errors");
    assert!(
        errs.len() >= 2,
        "expected multiple recovered errors, got {:?}",
        errs
    );
    assert_eq!(errs[0].line, 2);
    assert_eq!(errs[0].column, 5);

    // Pathological error flood (500 consecutive broken lines) must terminate quickly and cap errors
    let flood = "let = \n".repeat(500);
    let tokens = Lexer::new(&flood).scan_tokens().expect("lex failed");
    let errs = Parser::new(tokens)
        .parse()
        .expect_err("expected flood errors");
    assert!(
        errs.len() <= 105,
        "error flood was not bounded: {} errors",
        errs.len()
    );
}
