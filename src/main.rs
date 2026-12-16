use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs, process};

use likha::target::{EmitKind, Target};
use likha::{
    ast, bytecode, compiler, dap, diagnostic, formatter, interpreter, lexer, llvm_ir, loader, lsp,
    native, package, parser, project, repl, runtime, sema, token, vm,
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
                eprintln!(
                    "{}",
                    diagnostic::format_lex_error(source, Some(path), error)
                );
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
    let mut progress = CliLoader::start(format!(
        "Checking '{}' (parsing & resolving imports)...",
        path
    ));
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

fn run_command(args: &[&str]) {
    let mut use_vm = false;
    let mut optimize = false;
    let mut input_path: Option<&str> = None;
    let mut script_args: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--" => {
                script_args = args[i + 1..].iter().map(|s| (*s).to_string()).collect();
                break;
            }
            "--vm" => use_vm = true,
            "--release" => optimize = true,
            flag if flag.starts_with('-') => {
                eprintln!("Unknown run flag '{}'.", flag);
                print_usage();
                process::exit(1);
            }
            path => {
                if input_path.is_some() {
                    eprintln!(
                        "Unexpected extra argument '{}'. Use '--' before passing arguments to the script.",
                        path
                    );
                    process::exit(1);
                }
                input_path = Some(path);
            }
        }
        i += 1;
    }

    if optimize && !use_vm {
        eprintln!("The '--release' flag with 'likha run' requires '--vm'.");
        process::exit(1);
    }

    runtime::set_script_args(script_args);

    let resolved_path = match input_path {
        Some(p) => p.to_string(),
        None => {
            let cmd = match (use_vm, optimize) {
                (true, true) => "run --vm --release",
                (true, false) => "run --vm",
                _ => "run",
            };
            resolve_manifest_entry_or_exit(cmd)
        }
    };

    if use_vm {
        if Path::new(&resolved_path)
            .extension()
            .and_then(|e| e.to_str())
            == Some("lbc")
        {
            run_lbc_file(&resolved_path);
        } else {
            run_src_on_vm(&resolved_path, optimize);
        }
    } else {
        run_file(&resolved_path);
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
            let ir = match llvm_ir::LlvmEmitter::new(resolved_target, path).emit_program(&program) {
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
            let ir = match llvm_ir::LlvmEmitter::new(resolved_target, path).emit_program(&program) {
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

fn init_command(args: &[&str]) {
    let mut is_lib = false;
    let mut project_arg: Option<&str> = None;

    for &arg in args {
        match arg {
            "--lib" => is_lib = true,
            other if other.starts_with('-') => {
                eprintln!("Unknown option '{}' for 'likha init'.", other);
                eprintln!("Usage: likha init [--lib] [project-name]");
                process::exit(1);
            }
            name => {
                if project_arg.is_some() {
                    eprintln!("Unexpected extra argument '{}'.", name);
                    process::exit(1);
                }
                project_arg = Some(name);
            }
        }
    }

    let (target_dir, explicit_name) = match project_arg {
        Some(name) => (PathBuf::from(name), Some(name)),
        None => (PathBuf::from("."), None),
    };
    let result = if is_lib {
        project::init_library_project(&target_dir, explicit_name)
    } else {
        project::init_project(&target_dir, explicit_name)
    };
    match result {
        Ok(summary) => {
            let kind = if is_lib { "library" } else { "backend project" };
            println!(
                "Initialized Likha {} '{}' in '{}':",
                kind,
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
            if is_lib {
                println!("  likha check");
                println!("  likha publish");
            } else {
                println!("  likha check");
                println!("  likha run --vm --release");
                println!("  likha build --emit exe --release");
            }
        }
        Err(err) => {
            eprintln!("{}", err);
            process::exit(1);
        }
    }
}

fn add_command(args: &[&str]) {
    let mut pkg_arg: Option<&str> = None;
    let mut path_opt: Option<&str> = None;
    let mut registry_opt: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--path" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Expected directory path after '--path'.");
                    process::exit(1);
                }
                path_opt = Some(args[i]);
            }
            "--registry" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Expected registry directory after '--registry'.");
                    process::exit(1);
                }
                registry_opt = Some(PathBuf::from(args[i]));
            }
            other if other.starts_with('-') => {
                eprintln!("Unknown option '{}' for 'likha add'.", other);
                eprintln!("Usage: likha add <pkg>[@<version>] [--path <dir>] [--registry <dir>]");
                process::exit(1);
            }
            spec => {
                if pkg_arg.is_some() {
                    eprintln!("Unexpected extra argument '{}'.", spec);
                    process::exit(1);
                }
                pkg_arg = Some(spec);
            }
        }
        i += 1;
    }

    match package::add_dependency(Path::new("."), pkg_arg, path_opt, registry_opt) {
        Ok((name, summary)) => {
            if let Some(pkg) = summary.packages.iter().find(|p| p.name == name) {
                println!(
                    "Added '{}@{}' ({}, {}).",
                    pkg.name,
                    pkg.version,
                    pkg.source,
                    &pkg.checksum[..pkg.checksum.len().min(19)]
                );
            } else {
                println!("Added dependency '{}'.", name);
            }
            println!(
                "Installed {} package(s) and updated '{}'.",
                summary.packages.len(),
                package::LOCKFILE_NAME
            );
        }
        Err(err) => {
            eprintln!("Package error: {}", err);
            process::exit(1);
        }
    }
}

fn remove_command(args: &[&str]) {
    if args.len() != 1 || args[0].starts_with('-') {
        eprintln!("Usage: likha remove <package>");
        process::exit(1);
    }
    let pkg_name = args[0];
    match package::remove_dependency(Path::new("."), pkg_name) {
        Ok(summary) => {
            println!(
                "Removed '{}'. {} package(s) remaining ({} pruned); updated '{}'.",
                pkg_name,
                summary.packages.len(),
                summary.pruned,
                package::LOCKFILE_NAME
            );
        }
        Err(err) => {
            eprintln!("Package error: {}", err);
            process::exit(1);
        }
    }
}

fn install_command(args: &[&str]) {
    let mut opts = package::InstallOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--frozen" | "--locked" => opts.frozen = true,
            "--registry" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Expected registry directory after '--registry'.");
                    process::exit(1);
                }
                opts.registry_override = Some(PathBuf::from(args[i]));
            }
            other => {
                eprintln!("Unknown option '{}' for 'likha install'.", other);
                eprintln!("Usage: likha install [--frozen] [--registry <dir>]");
                process::exit(1);
            }
        }
        i += 1;
    }

    match package::install_dependencies(Path::new("."), &opts) {
        Ok(summary) => {
            if summary.packages.is_empty() {
                println!("No dependencies listed in '{}'.", project::MANIFEST_FILE);
            } else {
                for pkg in &summary.packages {
                    println!("  + {}@{} ({})", pkg.name, pkg.version, pkg.source);
                }
                println!(
                    "Installed {} package(s) with verified SHA-256 integrity.",
                    summary.packages.len()
                );
            }
        }
        Err(err) => {
            eprintln!("Install failed: {}", err);
            process::exit(1);
        }
    }
}

fn update_command(args: &[&str]) {
    let mut opts = package::InstallOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--registry" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Expected registry directory after '--registry'.");
                    process::exit(1);
                }
                opts.registry_override = Some(PathBuf::from(args[i]));
            }
            other if other.starts_with('-') => {
                eprintln!("Unknown option '{}' for 'likha update'.", other);
                eprintln!("Usage: likha update [package] [--registry <dir>]");
                process::exit(1);
            }
            pkg => {
                opts.update_target = Some(pkg.to_string());
            }
        }
        i += 1;
    }
    if opts.update_target.is_none() {
        opts.update_all = true;
    }

    match package::install_dependencies(Path::new("."), &opts) {
        Ok(summary) => {
            for pkg in &summary.packages {
                println!("  ^ {}@{} ({})", pkg.name, pkg.version, pkg.source);
            }
            println!(
                "Updated {} package(s) and wrote '{}'.",
                summary.packages.len(),
                package::LOCKFILE_NAME
            );
        }
        Err(err) => {
            eprintln!("Update failed: {}", err);
            process::exit(1);
        }
    }
}

fn publish_command(args: &[&str]) {
    let mut registry_opt: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--registry" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Expected registry directory after '--registry'.");
                    process::exit(1);
                }
                registry_opt = Some(PathBuf::from(args[i]));
            }
            other => {
                eprintln!("Unknown option '{}' for 'likha publish'.", other);
                eprintln!("Usage: likha publish [--registry <dir>]");
                process::exit(1);
            }
        }
        i += 1;
    }

    match package::publish_package(Path::new("."), registry_opt.as_deref()) {
        Ok(summary) => {
            println!(
                "Published '{}@{}' to '{}'",
                summary.name,
                summary.version,
                summary.destination.display()
            );
            println!("  checksum: {}", summary.checksum);
        }
        Err(err) => {
            eprintln!("Publish failed: {}", err);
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

fn collect_src_files(path: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    if path.is_file() {
        if path.extension().and_then(|e| e.to_str()) == Some("src") {
            out.push(path.to_path_buf());
        }
        return Ok(());
    }
    if !path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Path '{}' does not exist.", path.display()),
        ));
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(path)?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();
    for entry in entries {
        let name = entry
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if entry.is_dir() {
            if matches!(name, "target" | ".git" | "node_modules" | "dist") || name.starts_with('.')
            {
                continue;
            }
            collect_src_files(&entry, out)?;
        } else if entry.extension().and_then(|e| e.to_str()) == Some("src") {
            out.push(entry);
        }
    }
    Ok(())
}

fn fmt_command(args: &[&str]) {
    let mut check_only = false;
    let mut targets: Vec<&str> = Vec::new();

    for &arg in args {
        match arg {
            "--check" => check_only = true,
            other if other.starts_with('-') => {
                eprintln!("Unknown option '{}' for 'likha fmt'.", other);
                eprintln!("Usage: likha fmt [--check] [file.src|dir ...]");
                process::exit(1);
            }
            path => targets.push(path),
        }
    }

    let mut files: Vec<PathBuf> = Vec::new();
    if targets.is_empty() {
        // Auto-discover files from likha.toml project or current directory
        if let Ok(Some(manifest)) = project::ProjectManifest::load_from_dir(Path::new(".")) {
            let entry_path = PathBuf::from(&manifest.entry);
            if entry_path.is_file() {
                files.push(entry_path);
            }
            for dir_name in ["src", "config"] {
                let dir = Path::new(dir_name);
                if dir.is_dir() {
                    let _ = collect_src_files(dir, &mut files);
                }
            }
        } else if let Err(err) = collect_src_files(Path::new("."), &mut files) {
            eprintln!("Could not scan current directory: {}", err);
            process::exit(1);
        }
    } else {
        for target in targets {
            let path = Path::new(target);
            if path.is_file() {
                files.push(path.to_path_buf());
            } else if let Err(err) = collect_src_files(path, &mut files) {
                eprintln!("Could not scan '{}': {}", target, err);
                process::exit(1);
            }
        }
    }

    // Deduplicate while keeping sorted deterministic order
    files.sort();
    files.dedup();

    if files.is_empty() {
        println!("No .src files found to format.");
        return;
    }

    let mut changed = 0usize;
    let mut had_errors = false;

    for file in &files {
        let source = match fs::read_to_string(file) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("Could not read '{}': {}", file.display(), err);
                had_errors = true;
                continue;
            }
        };
        let formatted = match formatter::format_source(&source) {
            Ok(f) => f,
            Err(err) => {
                eprintln!("Format error in '{}': {}", file.display(), err);
                had_errors = true;
                continue;
            }
        };
        if formatted != source.replace("\r\n", "\n") {
            changed += 1;
            if check_only {
                println!("Needs formatting: {}", file.display());
            } else if let Err(err) = fs::write(file, &formatted) {
                eprintln!("Could not write '{}': {}", file.display(), err);
                had_errors = true;
            } else {
                println!("Formatted {}", file.display());
            }
        }
    }

    if had_errors {
        process::exit(1);
    }
    if check_only {
        if changed > 0 {
            eprintln!(
                "{} of {} file(s) need formatting. Run 'likha fmt' to format them.",
                changed,
                files.len()
            );
            process::exit(1);
        } else {
            println!("All {} file(s) are properly formatted.", files.len());
        }
    } else if changed == 0 {
        println!("All {} file(s) already formatted.", files.len());
    } else {
        println!("Formatted {} of {} file(s).", changed, files.len());
    }
}

fn is_likha_test_file(path: &Path) -> bool {
    if path.extension().and_then(|e| e.to_str()) != Some("src") {
        return false;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    stem.ends_with("_test") || stem.starts_with("test_")
}

fn test_command(args: &[&str]) {
    let mut use_vm = false;
    let mut targets: Vec<&str> = Vec::new();

    for &arg in args {
        match arg {
            "--vm" => use_vm = true,
            other if other.starts_with('-') => {
                eprintln!("Unknown option '{}' for 'likha test'.", other);
                eprintln!("Usage: likha test [--vm] [file.src|dir ...]");
                process::exit(1);
            }
            path => targets.push(path),
        }
    }

    let mut test_files: Vec<PathBuf> = Vec::new();
    if targets.is_empty() {
        let search_root = if Path::new("tests").is_dir() {
            Path::new("tests")
        } else {
            Path::new(".")
        };
        let mut all_src = Vec::new();
        if let Err(err) = collect_src_files(search_root, &mut all_src) {
            eprintln!("Could not scan '{}': {}", search_root.display(), err);
            process::exit(1);
        }
        test_files = all_src
            .into_iter()
            .filter(|p| is_likha_test_file(p))
            .collect();
    } else {
        for t in targets {
            let p = Path::new(t);
            if p.is_file() {
                test_files.push(p.to_path_buf());
            } else if p.is_dir() {
                let mut all_src = Vec::new();
                if let Err(err) = collect_src_files(p, &mut all_src) {
                    eprintln!("Could not scan '{}': {}", t, err);
                    process::exit(1);
                }
                test_files.extend(all_src.into_iter().filter(|f| is_likha_test_file(f)));
            } else {
                eprintln!("Test path '{}' does not exist.", t);
                process::exit(1);
            }
        }
    }

    test_files.sort();
    test_files.dedup();

    if test_files.is_empty() {
        println!("No Likha test files (*_test.src or test_*.src) found.");
        return;
    }

    let engine_label = if use_vm { "VM" } else { "Interpreter" };
    println!(
        "Running {} Likha test file(s) ({})...",
        test_files.len(),
        engine_label
    );

    let mut passed = 0usize;
    let mut failed = 0usize;
    let suite_start = Instant::now();

    for file in &test_files {
        let start = Instant::now();
        let file_str = file.to_string_lossy().to_string();
        let outcome: Result<(), String> = (|| {
            let (source, program) =
                loader::load_file_with_imports(file).map_err(|e| e.to_string())?;
            if let Err(errors) = sema::SemanticAnalyzer::new().analyze(&program) {
                let rendered: Vec<String> = errors
                    .iter()
                    .map(|e| diagnostic::format_semantic_error(&source, Some(&file_str), e))
                    .collect();
                return Err(rendered.join("\n"));
            }
            if use_vm {
                let module = compiler::Compiler::new(compiler::CompileOptions { optimize: false })
                    .compile(&program)
                    .map_err(|e| diagnostic::format_compile_error(&source, Some(&file_str), &e))?;
                let mut machine = vm::Vm::with_writer(Vec::new());
                machine
                    .run(&module)
                    .map_err(|e| diagnostic::format_runtime_error(&source, Some(&file_str), &e))?;
            } else {
                let mut interp = interpreter::Interpreter::with_writer(Vec::new());
                interp
                    .execute(&program)
                    .map_err(|e| diagnostic::format_runtime_error(&source, Some(&file_str), &e))?;
            }
            Ok(())
        })();

        let ms = start.elapsed().as_secs_f64() * 1000.0;
        match outcome {
            Ok(()) => {
                passed += 1;
                println!("  ok   {} ({:.1} ms)", file.display(), ms);
            }
            Err(err) => {
                failed += 1;
                println!("  FAIL {} ({:.1} ms)", file.display(), ms);
                eprintln!("{}", err);
            }
        }
    }

    println!(
        "\nLikha test result: {} passed, {} failed ({:.1} ms).",
        passed,
        failed,
        suite_start.elapsed().as_secs_f64() * 1000.0
    );
    if failed > 0 {
        process::exit(1);
    }
}

fn count_chunk_instructions(chunk: &bytecode::FunctionChunk) -> usize {
    let mut total = chunk.instructions.len();
    for c in &chunk.constants {
        if let bytecode::Constant::Function(sub) = c {
            total += count_chunk_instructions(sub);
        }
    }
    total
}

struct BenchStats {
    min: f64,
    median: f64,
    max: f64,
}

fn summarize_ms(samples: &[f64]) -> BenchStats {
    if samples.is_empty() {
        return BenchStats {
            min: 0.0,
            median: 0.0,
            max: 0.0,
        };
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = sorted.len() / 2;
    let median = if !sorted.len().is_multiple_of(2) {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    };
    BenchStats {
        min: sorted[0],
        median,
        max: *sorted.last().unwrap_or(&0.0),
    }
}

fn current_rss_kb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    if let Some(num) = rest.split_whitespace().next() {
                        if let Ok(kb) = num.parse::<u64>() {
                            return Some(kb);
                        }
                    }
                }
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

struct SingleBenchResult {
    file: String,
    runs: usize,
    frontend_ms: f64,
    compile_debug_ms: f64,
    compile_release_ms: f64,
    dbg_ops: usize,
    rel_ops: usize,
    lbc_debug_bytes: usize,
    lbc_release_bytes: usize,
    interp: BenchStats,
    vm_dbg: BenchStats,
    vm_rel: BenchStats,
    speedup: f64,
    rss_kb: Option<u64>,
}

fn run_single_benchmark(target_path: &str, runs: usize) -> SingleBenchResult {
    let t_front = Instant::now();
    let (source, program) = load_program_or_exit(target_path);
    let frontend_ms = t_front.elapsed().as_secs_f64() * 1000.0;

    let t_dbg_cmp = Instant::now();
    let dbg_mod = match compiler::Compiler::new(compiler::CompileOptions { optimize: false })
        .compile(&program)
    {
        Ok(m) => m,
        Err(err) => {
            eprintln!(
                "{}",
                diagnostic::format_compile_error(&source, Some(target_path), &err)
            );
            process::exit(1);
        }
    };
    let compile_debug_ms = t_dbg_cmp.elapsed().as_secs_f64() * 1000.0;

    let t_rel_cmp = Instant::now();
    let rel_mod = match compiler::Compiler::new(compiler::CompileOptions { optimize: true })
        .compile(&program)
    {
        Ok(m) => m,
        Err(err) => {
            eprintln!(
                "{}",
                diagnostic::format_compile_error(&source, Some(target_path), &err)
            );
            process::exit(1);
        }
    };
    let compile_release_ms = t_rel_cmp.elapsed().as_secs_f64() * 1000.0;

    let dbg_ops = count_chunk_instructions(&dbg_mod.main);
    let rel_ops = count_chunk_instructions(&rel_mod.main);
    let lbc_debug_bytes = dbg_mod.encode().len();
    let lbc_release_bytes = rel_mod.encode().len();

    let mut interp_samples = Vec::with_capacity(runs);
    let mut vm_dbg_samples = Vec::with_capacity(runs);
    let mut vm_rel_samples = Vec::with_capacity(runs);

    for _ in 0..runs {
        let t0 = Instant::now();
        let mut interp = interpreter::Interpreter::with_writer(Vec::new());
        if let Err(err) = interp.execute(&program) {
            eprintln!(
                "{}",
                diagnostic::format_runtime_error(&source, Some(target_path), &err)
            );
            process::exit(1);
        }
        interp_samples.push(t0.elapsed().as_secs_f64() * 1000.0);

        let t1 = Instant::now();
        let mut vm_dbg = vm::Vm::with_writer(Vec::new());
        if let Err(err) = vm_dbg.run(&dbg_mod) {
            eprintln!(
                "{}",
                diagnostic::format_runtime_error(&source, Some(target_path), &err)
            );
            process::exit(1);
        }
        vm_dbg_samples.push(t1.elapsed().as_secs_f64() * 1000.0);

        let t2 = Instant::now();
        let mut vm_rel = vm::Vm::with_writer(Vec::new());
        if let Err(err) = vm_rel.run(&rel_mod) {
            eprintln!(
                "{}",
                diagnostic::format_runtime_error(&source, Some(target_path), &err)
            );
            process::exit(1);
        }
        vm_rel_samples.push(t2.elapsed().as_secs_f64() * 1000.0);
    }

    let interp = summarize_ms(&interp_samples);
    let vm_dbg = summarize_ms(&vm_dbg_samples);
    let vm_rel = summarize_ms(&vm_rel_samples);
    let speedup = if vm_rel.median > 0.0001 {
        interp.median / vm_rel.median
    } else {
        1.0
    };

    SingleBenchResult {
        file: target_path.replace('\\', "/"),
        runs,
        frontend_ms,
        compile_debug_ms,
        compile_release_ms,
        dbg_ops,
        rel_ops,
        lbc_debug_bytes,
        lbc_release_bytes,
        interp,
        vm_dbg,
        vm_rel,
        speedup,
        rss_kb: current_rss_kb(),
    }
}

fn format_bench_json(res: &SingleBenchResult) -> String {
    let build_profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let cpu_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let rss_json = match res.rss_kb {
        Some(kb) => kb.to_string(),
        None => "null".to_string(),
    };
    format!(
        "{{\"version\":\"{}\",\"build_profile\":\"{}\",\"host\":\"{}\",\"os\":\"{}\",\"arch\":\"{}\",\"cpu_count\":{},\"file\":\"{}\",\"runs\":{},\"frontend_ms\":{:.3},\"compile_debug_ms\":{:.3},\"compile_release_ms\":{:.3},\"debug_instructions\":{},\"release_instructions\":{},\"lbc_debug_bytes\":{},\"lbc_release_bytes\":{},\"rss_kb\":{},\"interpreter_min_ms\":{:.3},\"interpreter_median_ms\":{:.3},\"interpreter_max_ms\":{:.3},\"vm_debug_min_ms\":{:.3},\"vm_debug_median_ms\":{:.3},\"vm_debug_max_ms\":{:.3},\"vm_release_min_ms\":{:.3},\"vm_release_median_ms\":{:.3},\"vm_release_max_ms\":{:.3},\"vm_release_speedup\":{:.2}}}",
        VERSION,
        build_profile,
        Target::host(),
        env::consts::OS,
        env::consts::ARCH,
        cpu_count,
        res.file,
        res.runs,
        res.frontend_ms,
        res.compile_debug_ms,
        res.compile_release_ms,
        res.dbg_ops,
        res.rel_ops,
        res.lbc_debug_bytes,
        res.lbc_release_bytes,
        rss_json,
        res.interp.min,
        res.interp.median,
        res.interp.max,
        res.vm_dbg.min,
        res.vm_dbg.median,
        res.vm_dbg.max,
        res.vm_rel.min,
        res.vm_rel.median,
        res.vm_rel.max,
        res.speedup
    )
}

fn print_bench_human(res: &SingleBenchResult) {
    let build_profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let cpu_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    println!(
        "Likha v{} Benchmark — '{}' ({} run(s), host: {}, profile: {}, cpus: {})",
        VERSION,
        res.file,
        res.runs,
        Target::host(),
        build_profile,
        cpu_count
    );
    println!("  Frontend (lex+parse):    {:>8.2} ms", res.frontend_ms);
    println!(
        "  Compile (debug/release): {:>8.2} ms / {:.2} ms  ({} -> {} ops, {} -> {} bytes .lbc)",
        res.compile_debug_ms,
        res.compile_release_ms,
        res.dbg_ops,
        res.rel_ops,
        res.lbc_debug_bytes,
        res.lbc_release_bytes
    );
    println!(
        "  Interpreter (median):    {:>8.2} ms  [min {:.2} / max {:.2} ms]",
        res.interp.median, res.interp.min, res.interp.max
    );
    println!(
        "  VM debug    (median):    {:>8.2} ms  [min {:.2} / max {:.2} ms]",
        res.vm_dbg.median, res.vm_dbg.min, res.vm_dbg.max
    );
    println!(
        "  VM release  (median):    {:>8.2} ms  [min {:.2} / max {:.2} ms]  ({:.2}x vs Interpreter)",
        res.vm_rel.median, res.vm_rel.min, res.vm_rel.max, res.speedup
    );
    if let Some(kb) = res.rss_kb {
        println!("  Process RSS:             {:>8} KB", kb);
    }
}

fn bench_command(args: &[&str]) {
    let mut file_arg: Option<&str> = None;
    let mut runs: usize = 3;
    let mut json_output = false;
    let mut suite_mode = false;

    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--runs" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Expected positive integer after '--runs'.");
                    process::exit(1);
                }
                runs = match args[i].parse::<usize>() {
                    Ok(n) if n >= 1 => n,
                    _ => {
                        eprintln!("Invalid --runs value '{}': expected integer >= 1.", args[i]);
                        process::exit(1);
                    }
                };
            }
            "--json" => json_output = true,
            "--suite" => suite_mode = true,
            other if other.starts_with('-') => {
                eprintln!("Unknown option '{}' for 'likha bench'.", other);
                eprintln!("Usage: likha bench [file.src|--suite] [--runs N] [--json]");
                process::exit(1);
            }
            path => file_arg = Some(path),
        }
        i += 1;
    }

    if suite_mode {
        let suite_dir = Path::new(file_arg.unwrap_or("examples/benchmarks"));
        if !suite_dir.is_dir() {
            eprintln!(
                "Benchmark suite directory '{}' does not exist.",
                suite_dir.display()
            );
            process::exit(1);
        }
        let mut workloads: Vec<PathBuf> = fs::read_dir(suite_dir)
            .unwrap_or_else(|e| {
                eprintln!("Could not read '{}': {}", suite_dir.display(), e);
                process::exit(1);
            })
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .filter(|p| {
                p.is_file()
                    && p.extension().and_then(|s| s.to_str()) == Some("src")
                    && !p
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .starts_with("helper_")
            })
            .collect();
        workloads.sort();

        let results: Vec<SingleBenchResult> = workloads
            .iter()
            .map(|p| run_single_benchmark(&p.to_string_lossy(), runs))
            .collect();

        if json_output {
            let items: Vec<String> = results.iter().map(format_bench_json).collect();
            println!("[{}]", items.join(","));
        } else {
            println!(
                "Likha v{} Benchmark Suite — {} workload(s), {} run(s) each (host: {})",
                VERSION,
                results.len(),
                runs,
                Target::host()
            );
            for res in &results {
                println!();
                print_bench_human(res);
            }
        }
        return;
    }

    let target_path = match file_arg {
        Some(p) => p.to_string(),
        None => {
            if Path::new("examples/benchmark.src").is_file() {
                "examples/benchmark.src".to_string()
            } else {
                resolve_manifest_entry_or_exit("bench")
            }
        }
    };

    let res = run_single_benchmark(&target_path, runs);
    if json_output {
        println!("{}", format_bench_json(&res));
    } else {
        print_bench_human(&res);
    }
}

fn print_usage() {
    println!("Likha v{} — Write once. Build anywhere.", VERSION);
    println!("Usage:");
    println!("  likha                                           Start the interactive REPL");
    println!("  likha repl                                      Start the interactive REPL");
    println!("  likha init [--lib] [project-name]               Scaffold a Likha backend project or reusable library");
    println!("  likha add <pkg>[@<ver>] [--path <dir>]          Add & install a Likha package dependency");
    println!("  likha remove <pkg>                              Remove a dependency and prune unused packages");
    println!("  likha install [--frozen]                        Install dependencies from likha.toml / likha.lock");
    println!("  likha update [pkg]                              Update dependencies to latest compatible versions");
    println!("  likha publish [--registry <dir>]                Publish the current library to the local registry");
    println!("  likha run [file.src|file.lbc] [-- <args>...]    Execute source (interpreter), bytecode (VM), or project");
    println!("  likha run --vm [--release] [file.src] [-- ...]  Compile and execute on the Likha VM (uses likha.toml if omitted)");
    println!("  likha <file.src|file.lbc>                       Execute a file (shorthand)");
    println!("  likha check [file.src]                          Validate syntax and semantics (uses likha.toml if omitted)");
    println!("  likha test [--vm] [file.src|dir]                Discover and run Likha test files (*_test.src / test_*.src)");
    println!("  likha bench [file.src|--suite] [--runs N] [--json] Profile Interpreter vs VM (min/med/max)");
    println!(
        "  likha fmt [--check] [file.src|dir]              Format Likha source files consistently"
    );
    println!("  likha build [file.src] [options]                Compile source or project (uses likha.toml if omitted)");
    println!("      --emit <lbc|exe|ll|llvm-exe>                Output format (default: lbc)");
    println!(
        "      --target <triple>                           Target triple (see 'likha target list')"
    );
    println!("      --release                                   Enable optimizations");
    println!("      -o <path>                                   Output file path");
    println!("  likha disasm <file.lbc|file.src>                Disassemble bytecode instructions");
    println!("  likha lsp                                       Start the Likha Language Server (LSP over stdio)");
    println!("  likha dap                                       Start the Likha Debug Adapter (DAP over stdio)");
    println!("  likha target list                               List compilation targets");
    println!(
        "  likha clean                                     Remove generated .lbc/.ll artifacts"
    );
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
        ["init", rest @ ..] => {
            init_command(rest);
        }
        ["add", rest @ ..] => {
            add_command(rest);
        }
        ["remove", rest @ ..] => {
            remove_command(rest);
        }
        ["install", rest @ ..] => {
            install_command(rest);
        }
        ["update", rest @ ..] => {
            update_command(rest);
        }
        ["publish", rest @ ..] => {
            publish_command(rest);
        }
        ["check"] => {
            let entry = resolve_manifest_entry_or_exit("check");
            check_file(&entry);
        }
        ["check", path] => {
            check_file(path);
        }
        ["test", rest @ ..] => {
            test_command(rest);
        }
        ["bench", rest @ ..] => {
            bench_command(rest);
        }
        ["fmt", rest @ ..] => {
            fmt_command(rest);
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
        ["dap"] => {
            if let Err(error) = dap::run_stdio_dap() {
                eprintln!("DAP I/O error: {}", error);
                process::exit(1);
            }
        }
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
        ["run", rest @ ..] => {
            run_command(rest);
        }
        [path, "--", rest @ ..] if !path.starts_with('-') => {
            runtime::set_script_args(rest.iter().map(|s| (*s).to_string()).collect());
            run_file(path);
        }
        [path] if !path.starts_with('-') => {
            runtime::set_script_args(Vec::new());
            run_file(path);
        }
        _ => {
            eprintln!("Invalid arguments.");
            print_usage();
            process::exit(1);
        }
    }
}
