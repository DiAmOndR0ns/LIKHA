use proptest::prelude::*;

use likha::bytecode::{BytecodeModule, LBC_FORMAT_VERSION, LBC_MAGIC};
use likha::compiler::{CompileOptions, Compiler};
use likha::formatter::format_source;
use likha::interpreter::Interpreter;
use likha::lexer::Lexer;
use likha::parser::Parser;
use likha::sema::SemanticAnalyzer;
use likha::token::{Token, TokenKind};
use likha::vm::Vm;

fn arb_token_kind() -> impl Strategy<Value = TokenKind> {
    prop_oneof![
        Just(TokenKind::LeftParen),
        Just(TokenKind::RightParen),
        Just(TokenKind::LeftBracket),
        Just(TokenKind::RightBracket),
        Just(TokenKind::LeftBrace),
        Just(TokenKind::RightBrace),
        Just(TokenKind::Comma),
        Just(TokenKind::Colon),
        Just(TokenKind::Dot),
        Just(TokenKind::Plus),
        Just(TokenKind::Minus),
        Just(TokenKind::Star),
        Just(TokenKind::Slash),
        Just(TokenKind::Percent),
        Just(TokenKind::Equal),
        Just(TokenKind::EqualEqual),
        Just(TokenKind::Bang),
        Just(TokenKind::BangEqual),
        Just(TokenKind::Greater),
        Just(TokenKind::GreaterEqual),
        Just(TokenKind::Less),
        Just(TokenKind::LessEqual),
        Just(TokenKind::PlusEqual),
        Just(TokenKind::MinusEqual),
        Just(TokenKind::StarEqual),
        Just(TokenKind::SlashEqual),
        Just(TokenKind::PercentEqual),
        Just(TokenKind::Identifier("x".to_string())),
        Just(TokenKind::Identifier("foo".to_string())),
        Just(TokenKind::Number(0.0)),
        Just(TokenKind::Number(42.0)),
        Just(TokenKind::String("hi".to_string())),
        Just(TokenKind::Let),
        Just(TokenKind::Fn),
        Just(TokenKind::Class),
        Just(TokenKind::Super),
        Just(TokenKind::Return),
        Just(TokenKind::If),
        Just(TokenKind::Elif),
        Just(TokenKind::Else),
        Just(TokenKind::While),
        Just(TokenKind::For),
        Just(TokenKind::In),
        Just(TokenKind::Break),
        Just(TokenKind::Continue),
        Just(TokenKind::Try),
        Just(TokenKind::Catch),
        Just(TokenKind::Import),
        Just(TokenKind::As),
        Just(TokenKind::And),
        Just(TokenKind::Or),
        Just(TokenKind::True),
        Just(TokenKind::False),
        Just(TokenKind::Null),
        Just(TokenKind::Print),
        Just(TokenKind::Newline),
        Just(TokenKind::Indent),
        Just(TokenKind::Dedent),
    ]
}

fn arb_likha_fragment() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("let "),
        Just("fn "),
        Just("class "),
        Just("if "),
        Just("elif "),
        Just("else:\n"),
        Just("while "),
        Just("for "),
        Just("in "),
        Just("try:\n"),
        Just("catch e:\n"),
        Just("return "),
        Just("print("),
        Just("x"),
        Just("y"),
        Just("0"),
        Just("1"),
        Just("42"),
        Just("\"abc\""),
        Just("\"\"\"ml\"\"\""),
        Just("true"),
        Just("false"),
        Just("null"),
        Just("("),
        Just(")"),
        Just("["),
        Just("]"),
        Just("{"),
        Just("}"),
        Just(":"),
        Just(","),
        Just("."),
        Just(" + "),
        Just(" - "),
        Just(" * "),
        Just(" / "),
        Just(" == "),
        Just(" = "),
        Just(" += "),
        Just(" and "),
        Just(" or "),
        Just("!"),
        Just("\n"),
        Just("\n    "),
        Just("\n        "),
        Just(" # comment\n"),
    ];
    prop::collection::vec(piece, 0..48).prop_map(|parts| parts.concat())
}

fn arb_safe_arith_expr(depth: u32) -> BoxedStrategy<String> {
    let leaf = prop_oneof![
        (-50i32..=50).prop_map(|n| n.to_string()),
        Just("a".to_string()),
        Just("b".to_string()),
    ];
    if depth == 0 {
        return leaf.boxed();
    }
    let inner = arb_safe_arith_expr(depth - 1);
    prop_oneof![
        leaf,
        inner.clone().prop_map(|e| format!("(-({}))", e)),
        (inner.clone(), inner.clone()).prop_map(|(l, r)| format!("({} + {})", l, r)),
        (inner.clone(), inner.clone()).prop_map(|(l, r)| format!("({} - {})", l, r)),
        (inner, -10i32..=10).prop_map(|(l, k)| format!("({} * {})", l, k)),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn prop_lexer_never_panics_and_normalizes_crlf(src in ".*") {
        let res_lf = Lexer::new(&src).scan_tokens();
        match &res_lf {
            Ok(tokens) => {
                prop_assert!(matches!(tokens.last().map(|t| &t.kind), Some(TokenKind::Eof)));
            }
            Err(errs) => {
                prop_assert!(!errs.is_empty());
                for e in errs {
                    prop_assert!(e.line >= 1 && e.column >= 1);
                }
            }
        }

        // Replacing LF with CRLF must produce identical token kinds / error counts
        let normalized = src.replace("\r\n", "\n");
        let with_crlf = normalized.replace('\n', "\r\n");
        let a = Lexer::new(&normalized).scan_tokens();
        let b = Lexer::new(&with_crlf).scan_tokens();
        match (a, b) {
            (Ok(ta), Ok(tb)) => {
                let ka: Vec<TokenKind> = ta.into_iter().map(|t| t.kind).collect();
                let kb: Vec<TokenKind> = tb.into_iter().map(|t| t.kind).collect();
                prop_assert_eq!(ka, kb);
            }
            (Err(ea), Err(eb)) => {
                prop_assert_eq!(ea.len(), eb.len());
            }
            other => prop_assert!(false, "LF vs CRLF diverged: {:?}", other),
        }
    }

    #[test]
    fn prop_parser_never_panics_on_random_token_sequences(
        kinds in prop::collection::vec(arb_token_kind(), 0..96)
    ) {
        let mut tokens: Vec<Token> = kinds
            .into_iter()
            .enumerate()
            .map(|(i, k)| Token::new(k, i + 1, 1))
            .collect();
        tokens.push(Token::new(TokenKind::Eof, tokens.len() + 1, 1));
        let _ = Parser::new(tokens).parse();
    }

    #[test]
    fn prop_frontend_and_compiler_never_panic_on_likha_fragments(src in arb_likha_fragment()) {
        if let Ok(tokens) = Lexer::new(&src).scan_tokens() {
            if let Ok(program) = Parser::new(tokens).parse() {
                if SemanticAnalyzer::new().analyze(&program).is_ok() {
                    for optimize in [false, true] {
                        if let Ok(module) =
                            Compiler::new(CompileOptions { optimize }).compile(&program)
                        {
                            let bytes = module.encode();
                            let decoded = BytecodeModule::decode(&bytes)
                                .expect("compiled bytecode must decode cleanly");
                            decoded
                                .validate()
                                .expect("compiled bytecode must validate cleanly");
                            prop_assert_eq!(module, decoded);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn prop_bytecode_decoder_never_panics_on_arbitrary_bytes(
        raw in prop::collection::vec(any::<u8>(), 0..512),
        with_magic in any::<bool>()
    ) {
        let payload = if with_magic {
            let mut buf = Vec::with_capacity(6 + raw.len());
            buf.extend_from_slice(LBC_MAGIC);
            buf.extend_from_slice(&LBC_FORMAT_VERSION.to_le_bytes());
            buf.extend_from_slice(&raw);
            buf
        } else {
            raw
        };

        if let Ok(module) = BytecodeModule::decode(&payload) {
            let _ = module.validate();
        }
    }

    #[test]
    fn prop_generated_valid_programs_match_across_engines_and_format_idempotently(
        a in -30i32..=30,
        b in -30i32..=30,
        limit in 0i32..=8,
        expr1 in arb_safe_arith_expr(3),
        expr2 in arb_safe_arith_expr(2),
    ) {
        let src = format!(
            "\
let a = {a}
let b = {b}
fn calc(x, y):
    let r = x + y
    if r > 0:
        return r * 2
    elif r == 0:
        return 1
    else:
        return -r

let v1 = {expr1}
let v2 = {expr2}
let acc = 0
let i = 0
while i < {limit}:
    acc += calc(i, a)
    i += 1

let xs = [v1, v2, acc]
print(v1)
print(v2)
print(acc)
print(len(xs))
"
        );

        let tokens = Lexer::new(&src).scan_tokens().expect("generated program must lex");
        let program = Parser::new(tokens).parse().expect("generated program must parse");
        SemanticAnalyzer::new()
            .analyze(&program)
            .expect("generated program must pass sema");

        let mut interp_out = Vec::new();
        {
            let mut interp = Interpreter::with_writer(&mut interp_out);
            interp.set_max_steps(Some(10_000));
            interp.execute(&program).expect("interpreter must succeed");
        }

        for optimize in [false, true] {
            let module = Compiler::new(CompileOptions { optimize })
                .compile(&program)
                .expect("compiler must succeed");
            let decoded = BytecodeModule::decode(&module.encode())
                .expect("bytecode round-trip decode failed");
            prop_assert_eq!(&module, &decoded);

            let mut vm_out = Vec::new();
            {
                let mut vm = Vm::with_writer(&mut vm_out);
                vm.set_max_steps(Some(50_000));
                vm.run(&decoded).expect("vm must succeed");
            }
            prop_assert_eq!(&interp_out, &vm_out);
        }

        // Formatter idempotence invariant
        let fmt1 = format_source(&src).expect("formatter must succeed on valid program");
        let fmt2 = format_source(&fmt1).expect("second format pass must succeed");
        prop_assert_eq!(fmt1, fmt2);
    }
}
