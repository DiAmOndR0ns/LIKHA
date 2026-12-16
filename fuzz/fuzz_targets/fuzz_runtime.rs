#![no_main]

use libfuzzer_sys::fuzz_target;
use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::Interpreter;
use likha::lexer::Lexer;
use likha::parser::Parser;
use likha::sema::SemanticAnalyzer;
use likha::vm::Vm;

/// Reject source inputs that reference OS/network/filesystem side-effecting calls
/// so fuzzing runtime execution remains strictly sandboxed and deterministic.
fn is_safe_for_runtime_fuzz(src: &str) -> bool {
    const BLOCKED: &[&str] = &[
        "shell",
        "write_file",
        "delete_file",
        "make_dir",
        "read_file",
        "list_dir",
        "http_serve",
        "input",
        "sleep",
        "import",
    ];
    !BLOCKED.iter().any(|word| src.contains(word))
}

fuzz_target!(|data: &[u8]| {
    if let Ok(src) = std::str::from_utf8(data) {
        if !is_safe_for_runtime_fuzz(src) {
            return;
        }
        if let Ok(tokens) = Lexer::new(src).scan_tokens() {
            if let Ok(program) = Parser::new(tokens).parse() {
                if SemanticAnalyzer::new().analyze(&program).is_ok() {
                    let mut interp = Interpreter::with_writer(Vec::new());
                    interp.set_max_steps(Some(2_000));
                    let _ = interp.execute(&program);

                    if let Ok(module) =
                        Compiler::new(CompileOptions { optimize: true }).compile(&program)
                    {
                        let mut vm = Vm::with_writer(Vec::new());
                        vm.set_max_steps(Some(10_000));
                        let _ = vm.run(&module);
                    }
                }
            }
        }
    }
});
