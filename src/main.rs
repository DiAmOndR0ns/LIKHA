use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs, process};

use likha::target::{EmitKind, Target};
use likha::{
    ast, bytecode, compiler, diagnostic, interpreter, lexer, llvm_ir, loader, lsp, native, parser,
    project, repl, sema, token, vm,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct CliLoader {
    running: Arc<AtomicBool>,
    message: Arc<Mutex<String>>,
    started: Instant,
    interactive: bool,
    handle: Option<thread::JoinHandle<()>>,
}

impl CliLoader {
    fn start(initial_message: impl Into<String>) -> Self {
        let interactive = io::stderr().is_terminal();
        let running = Arc::new(AtomicBool::new(interactive));
        let message = Arc::new(Mutex::new(initial_message.into()));
        let started = Instant::now();

        let handle = if interactive {
            let flag = Arc::clone(&running);
            let msg = Arc::clone(&message);
            Some(thread::spawn(move || {
                const FRAMES: [&str; 6] =
                    ["[=   ]", "[==  ]", "[=== ]", "[ ===]", "[  ==]", "[   =]"];
                let mut idx = 0usize;
                let mut last_len = 0usize;
                let mut stderr = io::stderr();
                while flag.load(Ordering::Relaxed) {
                    let text = msg.lock().map(|m| m.clone()).unwrap_or_default();
                    let line = format!("{} {}", FRAMES[idx % FRAMES.len()], text);
                    let pad = last_len.saturating_sub(line.len());
                    let _ = write!(stderr, "\r{}{}", line, " ".repeat(pad));
                    let _ = stderr.flush();
                    last_len = line.len();
                    idx += 1;
                    thread::sleep(Duration::from_millis(70));
                }
                if last_len > 0 {
                    let _ = write!(stderr, "\r{}\r", " ".repeat(last_len));
                    let _ = stderr.flush();
                }
            }))
        } else {
            None
        };

        Self {
            running,
            message,
            started,
            interactive,
            handle,
        }
    }

    fn set_message(&self, new_message: impl Into<String>) {
        if let Ok(mut guard) = self.message.lock() {
            *guard = new_message.into();
        }
    }

    fn finish_with_min_duration(&mut self, min_ms: u64) -> Duration {
        let elapsed = self.started.elapsed();
        if self.interactive {
            let min_dur = Duration::from_millis(min_ms);
            if elapsed < min_dur {
                thread::sleep(min_dur - elapsed);
            }
        }
        self.stop();
        elapsed
    }

    fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CliLoader {
    fn drop(&mut self) {
        self.stop();
    }
}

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

fn load_program_or_exit(path: &str) -> (String, ast::Program) {
    match loader::load_file_with_imports(Path::new(path)) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("{}", error);
            process::exit(1);
        }
    }
}

fn check_file(path: &str) {
    let mut progress = CliLoader::start(format!("Checking '{}' (parsing & resolving imports)...", path));
    let (source, program) = match loader::load_file_with_imports(Path::new(path)) {
        Ok(loaded) => loaded,
        Err(error) => {
            progress.stop();
            eprintln!("{}", error);
            process::exit(1);
        }
    };

    progress.set_message(format!("Checking '{}' (semantic analysis)...", path));
    if let Err(errors) = sema::SemanticAnalyzer::new().analyze(&program) {
        progress.stop();
        for error in &errors {
            eprintln!(
                "{}",
                diagnostic::format_semantic_error(&source, Some(path), error)
            );
        }
        process::exit(1);
    }

    let elapsed = progress.finish_with_min_duration(350);
    println!(
        "OK: '{}' passed syntax and semantic checks ({:.1} ms).",
        path,
        elapsed.as_secs_f64() * 1000.0
    );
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
    let (source, program) = load_program_or_exit(path);
    let module =
        match compiler::Compiler::new(compiler::CompileOptions { optimize }).compile(&program) {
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

    let (source, program) = load_program_or_exit(path);
    let mut interp = interpreter::Interpreter::new();
    if let Err(error) = interp.execute(&program) {
        eprintln!(
            "{}",
            diagnostic::format_runtime_error(&source, Some(path), &error)
        );
        process::exit(1);
    }
}

fn default_output_path(input_path: &str, emit: EmitKind, target: Target) -> PathBuf {
    let mut path = PathBuf::from(input_path);
    match emit {
        EmitKind::Lbc => {
            path.set_extension("lbc");
        }
        EmitKind::LlvmIr => {
            path.set_extension("ll");
        }
        EmitKind::Exe | EmitKind::LlvmExe => {
            let ext = target.exe_extension();
            if ext.is_empty() {
                path.set_extension("");
            } else {
                path.set_extension(ext);
            }
        }
    }
    path
}

fn build_command(args: &[&str]) {
    let mut input_path: Option<&str> = None;
    let mut output_path: Option<PathBuf> = None;
    let mut optimize = false;
    let mut emit = EmitKind::Lbc;
    let mut target: Option<Target> = None;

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
            "--emit" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Expected emit kind after '--emit' (lbc, exe, ll, llvm-exe).");
                    process::exit(1);
                }
                emit = match EmitKind::parse(args[i]) {
                    Ok(kind) => kind,
                    Err(msg) => {
                        eprintln!("{}", msg);
                        process::exit(1);
                    }
                };
            }
            "--target" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Expected target triple after '--target'.");
                    process::exit(1);
                }
                target = match Target::parse(args[i]) {
                    Ok(t) => Some(t),
                    Err(msg) => {
                        eprintln!("{}", msg);
                        process::exit(1);
                    }
                };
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

    let manifest = match project::ProjectManifest::load_from_dir(Path::new(".")) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("{}", err);
            process::exit(1);
        }
    };

    let (path_owned, project_name) = match input_path {
        Some(p) => (p.to_string(), None),
        None => match manifest {
            Some(m) => (m.entry, Some(m.name)),
            None => {
                eprintln!("Usage: likha build [file.src] [--emit lbc|exe|ll|llvm-exe] [--target <triple>] [--release] [-o <output>]");
                eprintln!("Hint: Run inside a project with 'likha.toml' or specify a .src file.");
                process::exit(1);
            }
        },
    };
    let path = path_owned.as_str();

    let resolved_target = target.unwrap_or(match emit {
        EmitKind::Lbc => Target::LbcVm,
        EmitKind::Exe | EmitKind::LlvmIr | EmitKind::LlvmExe => Target::host(),
    });

    let mut progress = CliLoader::start(format!("Building '{}' (parsing & checking)...", path));
    let (source, program) = match loader::load_file_with_imports(Path::new(path)) {
        Ok(loaded) => loaded,
        Err(error) => {
            progress.stop();
            eprintln!("{}", error);
            process::exit(1);
        }
    };
    if let Err(errors) = sema::SemanticAnalyzer::new().analyze(&program) {
        progress.stop();
        for error in &errors {
            eprintln!(
                "{}",
                diagnostic::format_semantic_error(&source, Some(path), error)
            );
        }
        process::exit(1);
    }

    let out_file = output_path.unwrap_or_else(|| {
        if let Some(ref pkg_name) = project_name {
            default_output_path(pkg_name, emit, resolved_target)
        } else {
            default_output_path(path, emit, resolved_target)
        }
    });
    progress.set_message(format!("Building '{}'...", out_file.display()));

    match emit {
        EmitKind::Lbc => {
            let module = match compiler::Compiler::new(compiler::CompileOptions { optimize })
                .compile(&program)
            {
                Ok(module) => module,
                Err(error) => {
                    progress.stop();
                    eprintln!(
                        "{}",
                        diagnostic::format_compile_error(&source, Some(path), &error)
                    );
                    process::exit(1);
                }
            };
            let encoded = module.encode();
            if let Err(error) = fs::write(&out_file, &encoded) {
                progress.stop();
                eprintln!("Could not write '{}': {}", out_file.display(), error);
                process::exit(1);
            }
            let elapsed = progress.finish_with_min_duration(300);
            println!(
                "Built '{}' ({} bytes, {} mode, target {}, {:.1} ms).",
                out_file.display(),
                encoded.len(),
                if optimize { "release" } else { "debug" },
                resolved_target,
                elapsed.as_secs_f64() * 1000.0
            );
        }
        EmitKind::Exe => {
            let host = Target::host();
            if resolved_target != Target::LbcVm && resolved_target != host {
                progress.stop();
                eprintln!(
                    "Standalone '--emit exe' currently builds for the host target ({}).\nFor cross-target output ({}), use '--emit ll --target {}' or build on a {} runner.",
                    host, resolved_target, resolved_target, resolved_target
                );
                process::exit(1);
            }
            let module = match compiler::Compiler::new(compiler::CompileOptions { optimize })
                .compile(&program)
            {
                Ok(module) => module,
                Err(error) => {
                    progress.stop();
                    eprintln!(
                        "{}",
                        diagnostic::format_compile_error(&source, Some(path), &error)
                    );
                    process::exit(1);
                }
            };
            let host_exe = match env::current_exe() {
                Ok(exe) => exe,
                Err(error) => {
                    progress.stop();
                    eprintln!("Could not locate Likha runtime executable: {}", error);
                    process::exit(1);
                }
            };
            match native::build_standalone_executable(&host_exe, &module, &out_file) {
                Ok(size) => {
                    let elapsed = progress.finish_with_min_duration(300);
                    println!(
                        "Built standalone native executable '{}' ({} bytes, {} mode, target {}, {:.1} ms).",
                        out_file.display(),
                        size,
                        if optimize { "release" } else { "debug" },
                        host,
                        elapsed.as_secs_f64() * 1000.0
                    );
                }
                Err(error) => {
                    progress.stop();
                    eprintln!("{}", error);
                    process::exit(1);
                }
            }
        }
        EmitKind::LlvmIr => {
            let ir = match llvm_ir::LlvmEmitter::new(resolved_target, path).emit_program(&program)
            {
                Ok(ir) => ir,
                Err(error) => {
                    progress.stop();
                    eprintln!(
                        "{}",
                        diagnostic::format_llvm_error(&source, Some(path), &error)
                    );
                    process::exit(1);
                }
            };
            if let Err(error) = fs::write(&out_file, &ir) {
                progress.stop();
                eprintln!("Could not write '{}': {}", out_file.display(), error);
                process::exit(1);
            }
            let elapsed = progress.finish_with_min_duration(300);
            println!(
                "Emitted LLVM IR '{}' ({} bytes, target {}, {:.1} ms).",
                out_file.display(),
                ir.len(),
                resolved_target,
                elapsed.as_secs_f64() * 1000.0
            );
        }
        EmitKind::LlvmExe => {
            let ir = match llvm_ir::LlvmEmitter::new(resolved_target, path).emit_program(&program)
            {
                Ok(ir) => ir,
                Err(error) => {
                    progress.stop();
                    eprintln!(
                        "{}",
                        diagnostic::format_llvm_error(&source, Some(path), &error)
                    );
                    process::exit(1);
                }
            };
            let mut ll_path = out_file.clone();
            ll_path.set_extension("ll");
            if let Err(error) = fs::write(&ll_path, &ir) {
                progress.stop();
                eprintln!("Could not write '{}': {}", ll_path.display(), error);
                process::exit(1);
            }
            if let Err(error) =
                llvm_ir::compile_ll_with_clang(&ll_path, &out_file, resolved_target, optimize)
            {
                progress.stop();
                eprintln!("{}", error);
                process::exit(1);
            }
            let elapsed = progress.finish_with_min_duration(300);
            println!(
                "Compiled LLVM native executable '{}' (via clang, target {}, {:.1} ms).",
                out_file.display(),
                resolved_target,
                elapsed.as_secs_f64() * 1000.0
            );
        }
    }
}

fn disasm_file(path: &str) {
    let module = if Path::new(path).extension().and_then(|e| e.to_str()) == Some("src") {
        let (source, program) = load_program_or_exit(path);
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

fn clean_artifacts() {
    let mut removed = 0usize;
    for dir in [".", "examples", "target"] {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let ext = path.extension().and_then(|e| e.to_str());
                if matches!(ext, Some("lbc") | Some("ll")) && fs::remove_file(&path).is_ok() {
                    println!("Removed {}", path.display());
                    removed += 1;
                }
            }
        }
    }
    if removed == 0 {
        println!("No .lbc or .ll build artifacts to clean.");
    } else {
        println!("Cleaned {} build artifact(s).", removed);
    }
}

fn print_targets() {
    let host = Target::host();
    println!("Likha v{} compilation targets (host: {}):", VERSION, host);
    for &t in Target::all() {
        let status = if t == Target::LbcVm {
            "bytecode"
        } else if t == host {
            "host native (--emit exe / --emit ll)"
        } else {
            "LLVM IR (--emit ll)"
        };
        println!("  {:<26} {} [{}]", t.triple(), t.description(), status);
    }
}

fn init_command(project_arg: Option<&str>) {
    let (target_dir, explicit_name) = match project_arg {
        Some(name) => (PathBuf::from(name), Some(name)),
        None => (PathBuf::from("."), None),
    };
    match project::init_project(&target_dir, explicit_name) {
        Ok(summary) => {
            println!(
                "Initialized Likha backend project '{}' in '{}':",
                summary.project_name,
                summary.root_dir.display()
            );
            for file in &summary.created_files {
                println!("  + {}", file);
            }
            println!("\nNext steps:");
            if let Some(dir_name) = project_arg {
                println!("  cd {}", dir_name);
            }
            println!("  likha check");
            println!("  likha run --vm --release");
            println!("  likha build --emit exe --release");
        }
        Err(err) => {
            eprintln!("{}", err);
            process::exit(1);
        }
    }
}

fn resolve_manifest_entry_or_exit(cmd: &str) -> String {
    match project::ProjectManifest::load_from_dir(Path::new(".")) {
        Ok(Some(manifest)) => manifest.entry,
        Ok(None) => {
            eprintln!(
                "No file specified and no '{}' found in the current directory.",
                project::MANIFEST_FILE
            );
            eprintln!(
                "Usage: likha {} <file.src>  (or run 'likha init <project>' to create a project)",
                cmd
            );
            process::exit(1);
        }
        Err(err) => {
            eprintln!("{}", err);
            process::exit(1);
        }
    }
}

fn print_usage() {
    println!("Likha v{} — Write once. Build anywhere.", VERSION);
    println!("Usage:");
    println!("  likha                                           Start the interactive REPL");
    println!("  likha repl                                      Start the interactive REPL");
    println!("  likha init [project-name]                       Scaffold a new Likha backend project");
    println!("  likha run [file.src|file.lbc]                   Execute source (interpreter), bytecode (VM), or project");
    println!("  likha run --vm [--release] [file.src]           Compile and execute on the Likha VM (uses likha.toml if omitted)");
    println!("  likha <file.src|file.lbc>                       Execute a file (shorthand)");
    println!("  likha check [file.src]                          Validate syntax and semantics (uses likha.toml if omitted)");
    println!("  likha build [file.src] [options]                Compile source or project (uses likha.toml if omitted)");
    println!("      --emit <lbc|exe|ll|llvm-exe>                Output format (default: lbc)");
    println!("      --target <triple>                           Target triple (see 'likha target list')");
    println!("      --release                                   Enable optimizations");
    println!("      -o <path>                                   Output file path");
    println!("  likha disasm <file.lbc|file.src>                Disassemble bytecode instructions");
    println!("  likha lsp                                       Start the Likha Language Server (LSP over stdio)");
    println!("  likha target list                               List compilation targets");
    println!("  likha clean                                     Remove generated .lbc/.ll artifacts");
    println!("  likha tokens <file.src>                         Print lexer tokens for a file");
    println!("  likha ast <file.src>                            Print parsed AST for a file");
    println!("  likha --help                                    Show this help message");
    println!("  likha --version                                 Show version");
}

fn main() {
    // If this binary was produced by `likha build --emit exe`, execute its embedded program.
    match native::load_self_embedded_module() {
        Ok(Some(module)) => {
            let mut machine = vm::Vm::new();
            if let Err(error) = machine.run(&module) {
                eprintln!("{}", error);
                process::exit(1);
            }
            return;
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("{}", error);
            process::exit(1);
        }
    }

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
        ["init"] => {
            init_command(None);
        }
        ["init", name] => {
            init_command(Some(name));
        }
        ["check"] => {
            let entry = resolve_manifest_entry_or_exit("check");
            check_file(&entry);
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
        ["lsp"] => match lsp::run_stdio_server() {
            Ok(clean) => {
                if !clean {
                    process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("LSP I/O error: {}", error);
                process::exit(1);
            }
        },
        ["target", "list"] => {
            print_targets();
        }
        ["clean"] => {
            clean_artifacts();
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
        ["run", "--vm", "--release"] | ["run", "--release", "--vm"] => {
            let entry = resolve_manifest_entry_or_exit("run --vm --release");
            run_src_on_vm(&entry, true);
        }
        ["run", "--vm", "--release", path] | ["run", "--release", "--vm", path] => {
            run_src_on_vm(path, true);
        }
        ["run", "--vm"] => {
            let entry = resolve_manifest_entry_or_exit("run --vm");
            run_src_on_vm(&entry, false);
        }
        ["run", "--vm", path] => {
            run_src_on_vm(path, false);
        }
        ["run"] => {
            let entry = resolve_manifest_entry_or_exit("run");
            run_file(&entry);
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
