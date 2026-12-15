use std::process;

fn main() {
    match likha::lsp::run_stdio_server() {
        Ok(clean) => {
            if !clean {
                process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("likha-lsp I/O error: {}", error);
            process::exit(1);
        }
    }
}
