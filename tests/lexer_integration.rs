use likha::lexer::Lexer;
use likha::token::TokenKind;

#[test]
fn tokenizes_a_small_program() {
    let source = "let total = 2 + 3\nprint(total)\n";
    let tokens = Lexer::new(source).scan_tokens().unwrap();
    assert!(tokens.iter().any(|t| t.kind == TokenKind::Let));
    assert!(tokens.iter().any(|t| t.kind == TokenKind::Print));
    assert!(tokens.iter().any(|t| t.kind == TokenKind::Plus));
}

#[test]
fn tokenizes_full_spec_example_program() {
    let source = "\
# Full Phase 1 sample program
let name = \"Romar\"
let age = 22
let active = true

if age >= 18:
    print(\"Adult\")
else:
    print(\"Minor\")

let counter = 0
while counter < 5:
    print(counter)
    counter = counter + 1

fn greet(name):
    print(\"Hello, \" + name)

greet(\"Romar\")
";
    let tokens = Lexer::new(source).scan_tokens().unwrap();
    let kinds: Vec<TokenKind> = tokens.into_iter().map(|t| t.kind).collect();

    assert_eq!(
        kinds,
        vec![
            TokenKind::Let,
            TokenKind::Identifier("name".into()),
            TokenKind::Equal,
            TokenKind::String("Romar".into()),
            TokenKind::Newline,
            TokenKind::Let,
            TokenKind::Identifier("age".into()),
            TokenKind::Equal,
            TokenKind::Number(22.0),
            TokenKind::Newline,
            TokenKind::Let,
            TokenKind::Identifier("active".into()),
            TokenKind::Equal,
            TokenKind::True,
            TokenKind::Newline,
            TokenKind::If,
            TokenKind::Identifier("age".into()),
            TokenKind::GreaterEqual,
            TokenKind::Number(18.0),
            TokenKind::Colon,
            TokenKind::Newline,
            TokenKind::Indent,
            TokenKind::Print,
            TokenKind::LeftParen,
            TokenKind::String("Adult".into()),
            TokenKind::RightParen,
            TokenKind::Newline,
            TokenKind::Dedent,
            TokenKind::Else,
            TokenKind::Colon,
            TokenKind::Newline,
            TokenKind::Indent,
            TokenKind::Print,
            TokenKind::LeftParen,
            TokenKind::String("Minor".into()),
            TokenKind::RightParen,
            TokenKind::Newline,
            TokenKind::Dedent,
            TokenKind::Let,
            TokenKind::Identifier("counter".into()),
            TokenKind::Equal,
            TokenKind::Number(0.0),
            TokenKind::Newline,
            TokenKind::While,
            TokenKind::Identifier("counter".into()),
            TokenKind::Less,
            TokenKind::Number(5.0),
            TokenKind::Colon,
            TokenKind::Newline,
            TokenKind::Indent,
            TokenKind::Print,
            TokenKind::LeftParen,
            TokenKind::Identifier("counter".into()),
            TokenKind::RightParen,
            TokenKind::Newline,
            TokenKind::Identifier("counter".into()),
            TokenKind::Equal,
            TokenKind::Identifier("counter".into()),
            TokenKind::Plus,
            TokenKind::Number(1.0),
            TokenKind::Newline,
            TokenKind::Dedent,
            TokenKind::Fn,
            TokenKind::Identifier("greet".into()),
            TokenKind::LeftParen,
            TokenKind::Identifier("name".into()),
            TokenKind::RightParen,
            TokenKind::Colon,
            TokenKind::Newline,
            TokenKind::Indent,
            TokenKind::Print,
            TokenKind::LeftParen,
            TokenKind::String("Hello, ".into()),
            TokenKind::Plus,
            TokenKind::Identifier("name".into()),
            TokenKind::RightParen,
            TokenKind::Newline,
            TokenKind::Dedent,
            TokenKind::Identifier("greet".into()),
            TokenKind::LeftParen,
            TokenKind::String("Romar".into()),
            TokenKind::RightParen,
            TokenKind::Newline,
            TokenKind::Eof,
        ]
    );
}

#[test]
fn tokenizes_crlf_program_identically_to_lf() {
    let lf = "fn add(a, b):\n    # comment\n\n    print(a + b)\nadd(1, 2)\n";
    let crlf = lf.replace('\n', "\r\n");
    assert_eq!(
        Lexer::new(lf).scan_tokens().unwrap(),
        Lexer::new(&crlf).scan_tokens().unwrap()
    );
}
