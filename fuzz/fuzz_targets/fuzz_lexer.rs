#![no_main]

use libfuzzer_sys::fuzz_target;
use likha::lexer::Lexer;

fuzz_target!(|data: &[u8]| {
    if let Ok(src) = std::str::from_utf8(data) {
        let _ = Lexer::new(src).scan_tokens();
    }
});
