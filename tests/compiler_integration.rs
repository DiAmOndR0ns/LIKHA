use likha::bytecode::{BytecodeError, BytecodeModule, Constant, Instruction, UpvalueDesc};
use likha::compiler::{CompileOptions, Compiler};
use likha::lexer::Lexer;
use likha::parser::Parser;
use likha::sema::SemanticAnalyzer;

fn compile_checked(source: &str, optimize: bool) -> BytecodeModule {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    SemanticAnalyzer::new()
        .analyze(&program)
        .expect("sema failed");
    Compiler::new(CompileOptions { optimize })
        .compile(&program)
        .expect("compile failed")
}

#[test]
fn compiles_and_round_trips_all_example_files_debug_and_release() {
    for path in [
        "examples/hello.src",
        "examples/demo.src",
        "examples/v02_demo.src",
        "examples/v03_demo.src",
    ] {
        let source = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {}", path, e));
        for optimize in [false, true] {
            let module = compile_checked(&source, optimize);
            module.validate().expect("module validation failed");
            let bytes = module.encode();
            let decoded = BytecodeModule::decode(&bytes).expect("lbc decode failed");
            assert_eq!(module, decoded, "round-trip mismatch for {}", path);
            let text = decoded.disassemble();
            assert!(text.contains("== <main>"));
        }
    }
}

#[test]
fn compiles_nested_multi_level_upvalue_chains() {
    let src = "\
fn outer(a):
    fn middle(b):
        return fn(c): a + b + c
    return middle
print(outer(1)(2)(3))
";
    let module = compile_checked(src, false);

    let outer = module
        .main
        .constants
        .iter()
        .find_map(|c| match c {
            Constant::Function(f) if f.name == "outer" => Some(f),
            _ => None,
        })
        .expect("outer missing");

    let middle = outer
        .constants
        .iter()
        .find_map(|c| match c {
            Constant::Function(f) if f.name == "middle" => Some(f),
            _ => None,
        })
        .expect("middle missing");

    let lambda = middle
        .constants
        .iter()
        .find_map(|c| match c {
            Constant::Function(f) if f.name == "<lambda>" => Some(f),
            _ => None,
        })
        .expect("lambda missing");

    // `middle` captures `a` directly from `outer`'s local 0.
    assert_eq!(
        middle.upvalues,
        vec![UpvalueDesc {
            is_local: true,
            index: 0
        }]
    );
    // `<lambda>` captures `a` via `middle`'s upvalue 0 (is_local: false) and `b` from `middle`'s local 0.
    assert_eq!(
        lambda.upvalues,
        vec![
            UpvalueDesc {
                is_local: false,
                index: 0
            },
            UpvalueDesc {
                is_local: true,
                index: 0
            },
        ]
    );
}

#[test]
fn compiles_compound_index_assign_and_try_inside_loop() {
    let src = "\
let d = {\"a\": 1}
d[\"a\"] += 2
for i in range(3):
    try:
        if i == 1:
            break
    catch err:
        print(err)
";
    let module = compile_checked(src, false);
    assert!(module.main.instructions.contains(&Instruction::Dup2));
    assert!(module.main.instructions.contains(&Instruction::SetIndex));
    assert!(module.main.instructions.contains(&Instruction::PopTry));
}

#[test]
fn rejects_corrupt_truncated_and_trailing_lbc_bytes() {
    let module = compile_checked("let x = 1\nprint(x)\n", false);
    let mut bytes = module.encode();

    // Truncated stream
    assert_eq!(
        BytecodeModule::decode(&bytes[..bytes.len() - 3]),
        Err(BytecodeError::UnexpectedEof)
    );

    // Unsupported version
    let mut bad_ver = bytes.clone();
    bad_ver[4] = 99;
    bad_ver[5] = 0;
    assert_eq!(
        BytecodeModule::decode(&bad_ver),
        Err(BytecodeError::UnsupportedVersion(99))
    );

    // Trailing garbage
    bytes.push(0xFF);
    assert!(matches!(
        BytecodeModule::decode(&bytes),
        Err(BytecodeError::CorruptData(_))
    ));
}
