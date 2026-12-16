use likha::ast::{BinaryOp, ExprKind, Literal, StmtKind};
use likha::lexer::Lexer;
use likha::parser::Parser;

#[test]
fn parses_full_spec_example_program() {
    let source = "\
# Full sample program from LANGUAGE_SPEC.md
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
    let tokens = Lexer::new(source)
        .scan_tokens()
        .expect("lex should succeed");
    let program = Parser::new(tokens).parse().expect("parse should succeed");

    assert_eq!(program.statements.len(), 8);

    // 1-3: let declarations
    assert!(matches!(
        &program.statements[0].kind,
        StmtKind::Let { name, value }
            if name == "name" && value.kind == ExprKind::Literal(Literal::String("Romar".into()))
    ));
    assert!(matches!(
        &program.statements[1].kind,
        StmtKind::Let { name, value }
            if name == "age" && value.kind == ExprKind::Literal(Literal::Number(22.0))
    ));
    assert!(matches!(
        &program.statements[2].kind,
        StmtKind::Let { name, value }
            if name == "active" && value.kind == ExprKind::Literal(Literal::Bool(true))
    ));

    // 4: if / else
    match &program.statements[3].kind {
        StmtKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            assert!(matches!(
                condition.kind,
                ExprKind::Binary {
                    op: BinaryOp::GreaterEqual,
                    ..
                }
            ));
            assert_eq!(then_branch.len(), 1);
            assert_eq!(else_branch.as_ref().map(Vec::len), Some(1));
        }
        other => panic!("expected If statement, got {:?}", other),
    }

    // 5-6: counter + while loop
    assert!(matches!(&program.statements[4].kind, StmtKind::Let { name, .. } if name == "counter"));
    match &program.statements[5].kind {
        StmtKind::While { condition, body } => {
            assert!(matches!(
                condition.kind,
                ExprKind::Binary {
                    op: BinaryOp::Less,
                    ..
                }
            ));
            assert_eq!(body.len(), 2);
            assert!(matches!(body[0].kind, StmtKind::Print { .. }));
            assert!(matches!(&body[1].kind, StmtKind::Assign { name, .. } if name == "counter"));
        }
        other => panic!("expected While statement, got {:?}", other),
    }

    // 7: fn greet(name)
    match &program.statements[6].kind {
        StmtKind::FnDecl { name, params, body } => {
            assert_eq!(name, "greet");
            assert_eq!(params, &vec!["name".to_string()]);
            assert_eq!(body.len(), 1);
        }
        other => panic!("expected FnDecl statement, got {:?}", other),
    }

    // 8: greet("Romar")
    match &program.statements[7].kind {
        StmtKind::Expr(expr) => match &expr.kind {
            ExprKind::Call { callee, args } => {
                assert_eq!(callee.kind, ExprKind::Identifier("greet".into()));
                assert_eq!(args.len(), 1);
                assert_eq!(
                    args[0].kind,
                    ExprKind::Literal(Literal::String("Romar".into()))
                );
            }
            other => panic!("expected Call expression, got {:?}", other),
        },
        other => panic!("expected Expr statement, got {:?}", other),
    }
}

#[test]
fn parses_hello_example_file() {
    let source = std::fs::read_to_string("examples/hello.src").expect("examples/hello.src missing");
    let tokens = Lexer::new(&source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    assert_eq!(program.statements.len(), 2);
    assert!(matches!(program.statements[0].kind, StmtKind::Let { .. }));
    assert!(matches!(program.statements[1].kind, StmtKind::Print { .. }));
}
