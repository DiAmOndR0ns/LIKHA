use std::path::{Path, PathBuf};
use std::{env, fs, process};

use likha::{ast, bytecode, compiler, diagnostic, interpreter, lexer, parser, repl, sema, token, vm};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn read_source(path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("Could not read '{}': {}", path, error);
            process::exit(1);
        }
    }
}

fn lex_or_exit(source: &str, path: &str) -> Vec<token::Token> {
    match lexer::Lexer::new(source).scan_tokens() {
        Ok(tokens) => tokens,
        Err(errors) => {
            for error in &errors {
                eprintln!("{}", diagnostic::format_lex_error(source, Some(path), error));
            }
            process::exit(1);
        }
    }
}

fn parse_or_exit(tokens: Vec<token::Token>, source: &str, path: &str) -> ast::Program {
    match parser::Parser::new(tokens).parse() {
        Ok(program) => program,
        Err(errors) => {
            for error in &errors {
                eprintln!(
                    "{}",
                    diagnostic::format_parse_error(source, Some(path), error)
                );
            }
            process::exit(1);
        }
    }
}

fn sema_or_exit(program: &ast::Program, source: &str, path: &str) {
    if let Err(errors) = sema::SemanticAnalyzer::new().analyze(program) {
        for error in &errors {
            eprintln!(
                "{}",
                diagnostic::format_semantic_error(source, Some(path), error)
            );
        }
        process::exit(1);
    }
}

fn check_file(path: &str) {
    let source = read_source(path);
    let tokens = lex_or_exit(&source, path);
    let program = parse_or_exit(tokens, &source, path);
    sema_or_exit(&program, &source, path);
    println!("OK: '{}' passed syntax and semantic checks.", path);
}

fn run_lbc_file(path: &str) {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("Could not read '{}': {}", path, error);
            process::exit(1);
        }
    };
    let module = match bytecode::BytecodeModule::decode(&bytes) {
        Ok(m) => m,
        Err(error) => {
            eprintln!("{}", error);
            process::exit(1);
        }
    };
    let mut machine = vm::Vm::new();
    if let Err(error) = machine.run(&module) {
        eprintln!("{}", error);
        process::exit(1);
    }
}

fn run_src_on_vm(path: &str, optimize: bool) {
    let source = read_source(path);
    let tokens = lex_or_exit(&source, path);
    let program = parse_or_exit(tokens, &source, path);
    let module = match compiler::Compiler::new(compiler::CompileOptions { optimize }).compile(&program) {
        Ok(m) => m,
        Err(error) => {
            eprintln!(
                "{}",
                diagnostic::format_compile_error(&source, Some(path), &error)
            );
            process::exit(1);
        }
    };
    let mut machine = vm::Vm::new();
    if let Err(error) = machine.run(&module) {
        eprintln!(
            "{}",
            diagnostic::format_runtime_error(&source, Some(path), &error)
        );
        process::exit(1);
    }
}

fn run_file(path: &str) {
    if Path::new(path).extension().and_then(|e| e.to_str()) == Some("lbc") {
        run_lbc_file(path);
        return;
    }

    let source = read_source(path);
    let tokens = lex_or_exit(&source, path);
    let program = parse_or_exit(tokens, &source, path);
    let mut interp = interpreter::Interpreter::new();
    if let Err(error) = interp.execute(&program) {
        eprintln!(
            "{}",
            diagnostic::format_runtime_error(&source, Some(path), &error)
        );
        process::exit(1);
    }
}

fn default_lbc_path(input_path: &str) -> PathBuf {
    let mut path = PathBuf::from(input_path);
    path.set_extension("lbc");
    path
}

fn build_command(args: &[&str]) {
    let mut input_path: Option<&str> = None;
    let mut output_path: Option<PathBuf> = None;
    let mut optimize = false;

    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--release" => optimize = true,
            "-o" | "--output" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Expected output path after '-o'.");
                    process::exit(1);
                }
                output_path = Some(PathBuf::from(args[i]));
            }
            flag if flag.starts_with('-') => {
                eprintln!("Unknown build flag '{}'.", flag);
                process::exit(1);
            }
            path => {
                if input_path.is_some() {
                    eprintln!("Unexpected extra input file '{}'.", path);
                    process::exit(1);
                }
                input_path = Some(path);
            }
        }
        i += 1;
    }

    let path = match input_path {
        Some(p) => p,
        None => {
            eprintln!("Usage: likha build <file.src> [--release] [-o <output.lbc>]");
            process::exit(1);
        }
    };

    let source = read_source(path);
    let tokens = lex_or_exit(&source, path);
    let program = parse_or_exit(tokens, &source, path);
    sema_or_exit(&program, &source, path);

    let module = match compiler::Compiler::new(compiler::CompileOptions { optimize }).compile(&program) {
        Ok(module) => module,
        Err(error) => {
            eprintln!(
                "{}",
                diagnostic::format_compile_error(&source, Some(path), &error)
            );
            process::exit(1);
        }
    };

    let encoded = module.encode();
    let out_file = output_path.unwrap_or_else(|| default_lbc_path(path));
    if let Err(error) = fs::write(&out_file, &encoded) {
        eprintln!("Could not write '{}': {}", out_file.display(), error);
        process::exit(1);
    }

    println!(
        "Built '{}' ({} bytes, {} mode).",
        out_file.display(),
        encoded.len(),
        if optimize { "release" } else { "debug" }
    );
}

fn disasm_file(path: &str) {
    let module = if Path::new(path).extension().and_then(|e| e.to_str()) == Some("src") {
        let source = read_source(path);
        let tokens = lex_or_exit(&source, path);
        let program = parse_or_exit(tokens, &source, path);
        sema_or_exit(&program, &source, path);
        match compiler::Compiler::new(compiler::CompileOptions::default()).compile(&program) {
            Ok(m) => m,
            Err(error) => {
                eprintln!(
                    "{}",
                    diagnostic::format_compile_error(&source, Some(path), &error)
                );
                process::exit(1);
            }
        }
    } else {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("Could not read '{}': {}", path, error);
                process::exit(1);
            }
        };
        match bytecode::BytecodeModule::decode(&bytes) {
            Ok(m) => m,
            Err(error) => {
                eprintln!("{}", error);
                process::exit(1);
            }
        }
    };

    print!("{}", module.disassemble());
}

fn clean_lbc_artifacts() {
    let mut removed = 0usize;
    for dir in [".", "examples", "target"] {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("lbc")
                    && fs::remove_file(&path).is_ok()
                {
                    println!("Removed {}", path.display());
                    removed += 1;
                }
            }
        }
    }
    if removed == 0 {
        println!("No .lbc bytecode artifacts to clean.");
    } else {
        println!("Cleaned {} .lbc artifact(s).", removed);
    }
}

fn print_targets() {
    println!("Supported compilation targets:");
    println!("  lbc-vm                       Portable Likha bytecode (.lbc) [available]");
    println!();
    println!("Planned native targets (v0.7.0+ LLVM backend):");
    println!("  x86_64-pc-windows-msvc       Windows PE executable (.exe)   [planned]");
    println!("  x86_64-unknown-linux-gnu     Linux ELF executable           [planned]");
    println!("  aarch64-apple-darwin         macOS Apple Silicon Mach-O     [planned]");
    println!("  x86_64-apple-darwin          macOS Intel Mach-O             [planned]");
}

fn print_usage() {
    println!("Likha v{} — Write once. Build anywhere.", VERSION);
    println!("Usage:");
    println!("  likha                                    Start the interactive REPL");
    println!("  likha repl                               Start the interactive REPL");
    println!("  likha run <file.src|file.lbc>            Execute source (interpreter) or bytecode (VM)");
    println!("  likha run --vm [--release] <file.src>    Compile and execute directly on the Likha VM");
    println!("  likha <file.src|file.lbc>                Execute a file (shorthand)");
    println!("  likha check <file.src>                   Validate syntax and semantics");
    println!("  likha build <file.src> [--release] [-o]  Compile source to .lbc bytecode");
    println!("  likha disasm <file.lbc|file.src>         Disassemble bytecode instructions");
    println!("  likha target list                        List compilation targets");
    println!("  likha clean                              Remove generated .lbc artifacts");
    println!("  likha tokens <file.src>                  Print lexer tokens for a file");
    println!("  likha ast <file.src>                     Print parsed AST for a file");
    println!("  likha --help                             Show this help message");
    println!("  likha --version                          Show version");
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();

    match arg_refs.as_slice() {
        [] | ["repl"] => {
            if let Err(error) = repl::start_interactive_repl() {
                eprintln!("REPL I/O error: {}", error);
                process::exit(1);
            }
        }
        ["--help"] | ["-h"] | ["help"] => {
            print_usage();
        }
        ["--version"] | ["-V"] => {
            println!("Likha v{}", VERSION);
        }
        ["check", path] => {
            check_file(path);
        }
        ["build", rest @ ..] => {
            build_command(rest);
        }
        ["disasm", path] => {
            disasm_file(path);
        }
        ["target", "list"] => {
            print_targets();
        }
        ["clean"] => {
            clean_lbc_artifacts();
        }
        ["tokens", path] => {
            let source = read_source(path);
            for token in lex_or_exit(&source, path) {
                println!("{:?}", token);
            }
        }
        ["ast", path] => {
            let source = read_source(path);
            let tokens = lex_or_exit(&source, path);
            let program = parse_or_exit(tokens, &source, path);
            println!("{:#?}", program);
        }
        ["run", "--vm", "--release", path] | ["run", "--release", "--vm", path] => {
            run_src_on_vm(path, true);
        }
        ["run", "--vm", path] => {
            run_src_on_vm(path, false);
        }
        ["run", path] => {
            run_file(path);
        }
        [path] if !path.starts_with('-') => {
            run_file(path);
        }
        _ => {
            eprintln!("Invalid arguments.");
            print_usage();
            process::exit(1);
        }
    }
}
