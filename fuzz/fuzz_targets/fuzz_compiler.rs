#![no_main]

use libfuzzer_sys::fuzz_target;
use likha::bytecode::BytecodeModule;
use likha::compiler::{CompileOptions, Compiler};
use likha::lexer::Lexer;
use likha::parser::Parser;
use likha::sema::SemanticAnalyzer;

fuzz_target!(|data: &[u8]| {
    if let Ok(src) = std::str::from_utf8(data) {
        if let Ok(tokens) = Lexer::new(src).scan_tokens() {
            if let Ok(program) = Parser::new(tokens).parse() {
                if SemanticAnalyzer::new().analyze(&program).is_ok() {
                    for optimize in [false, true] {
                        if let Ok(module) =
                            Compiler::new(CompileOptions { optimize }).compile(&program)
                        {
                            let encoded = module.encode();
                            let decoded = BytecodeModule::decode(&encoded)
                                .expect("compiled module must always decode");
                            decoded
                                .validate()
                                .expect("compiled module must always validate");
                        }
                    }
                }
            }
        }
    }
});
