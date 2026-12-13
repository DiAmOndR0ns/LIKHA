use likha::diagnostic::format_semantic_error;
use likha::lexer::Lexer;
use likha::parser::Parser;
use likha::sema::{SemanticAnalyzer, SemanticError};

fn check_source(source: &str) -> Result<(), Vec<SemanticError>> {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    SemanticAnalyzer::new().analyze(&program)
}

#[test]
fn all_example_files_pass_semantic_analysis() {
    for path in [
        "examples/hello.src",
        "examples/demo.src",
        "examples/v02_demo.src",
        "examples/v03_demo.src",
    ] {
        let source = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {}", path, e));
        if let Err(errors) = check_source(&source) {
            panic!("{} failed semantic analysis: {:?}", path, errors);
        }
    }
}

#[test]
fn enforces_block_for_and_catch_scope_boundaries() {
    let src = "\
if true:
    let inside = 1
print(inside)

for item in [1, 2]:
    print(item)
print(item)

try:
    let t = 1
catch err:
    print(err)
print(err)
";
    let errs = check_source(src).unwrap_err();
    assert_eq!(errs.len(), 3);
    assert!(errs[0].message.contains("Undefined variable 'inside'"));
    assert!(errs[1].message.contains("Undefined variable 'item'"));
    assert!(errs[2].message.contains("Undefined variable 'err'"));
}

#[test]
fn formats_semantic_diagnostics_with_carets() {
    let src = "let x = 1\nprint(missing)\n";
    let errs = check_source(src).unwrap_err();
    let formatted = format_semantic_error(src, Some("broken.src"), &errs[0]);
    assert!(formatted.contains("Semantic error: Undefined variable 'missing'."));
    assert!(formatted.contains("--> broken.src:2:7"));
    assert!(formatted.contains("2 | print(missing)"));
    assert!(formatted.contains("  |       ^"));
}
