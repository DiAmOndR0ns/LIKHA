#![no_main]

use libfuzzer_sys::fuzz_target;
use likha::lexer::Lexer;
use likha::parser::Parser;
use likha::sema::SemanticAnalyzer;

fuzz_target!(|data: &[u8]| {
    if let Ok(src) = std::str::from_utf8(data) {
        if let Ok(tokens) = Lexer::new(src).scan_tokens() {
            if let Ok(program) = Parser::new(tokens).parse() {
                let _ = SemanticAnalyzer::new().analyze(&program);
            }
        }
    }
});
