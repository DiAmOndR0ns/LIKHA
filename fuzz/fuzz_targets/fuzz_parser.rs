#![no_main]

use libfuzzer_sys::fuzz_target;
use likha::lexer::Lexer;
use likha::parser::Parser;

fuzz_target!(|data: &[u8]| {
    if let Ok(src) = std::str::from_utf8(data) {
        if let Ok(tokens) = Lexer::new(src).scan_tokens() {
            let _ = Parser::new(tokens).parse();
        }
    }
});
