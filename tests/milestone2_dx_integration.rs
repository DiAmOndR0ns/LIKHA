use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use likha::{compiler, interpreter, json, lexer, loader, parser, sema, value::Value, vm};

fn likha_bin() -> &'static str {
    env!("CARGO_BIN_EXE_likha")
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{}_{}_{}", prefix, std::process::id(), nanos));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn frame_json_rpc(body: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
}

fn read_framed_message<R: BufRead>(reader: &mut R) -> Option<String> {
    let mut len: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).ok()?;
        if n == 0 {
            return None;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("Content-Length") {
                len = v.trim().parse().ok();
            }
        }
    }
    let body_len = len?;
    let mut buf = vec![0u8; body_len];
    reader.read_exact(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).to_string())
}

#[test]
fn cli_fmt_check_and_in_place_formatting_is_idempotent() {
    let dir = unique_temp_dir("likha_fmt_cli");
    let file_path = dir.join("messy.src");
    let messy = "\
fn compute(a,b):
  let total=a+b*2
  if total>10:
    return total-1
  return total

let res=compute(4,5)
print(res)
";
    fs::write(&file_path, messy).unwrap();

    // 1. --check should report file needs formatting and exit non-zero
    let check_before = Command::new(likha_bin())
        .args(["fmt", "--check", file_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        !check_before.status.success(),
        "expected non-zero exit for unformatted file"
    );
    let stdout_before = String::from_utf8_lossy(&check_before.stdout);
    assert!(
        stdout_before.contains("Needs formatting"),
        "stdout: {}",
        stdout_before
    );

    // 2. Format in place
    let fmt_out = Command::new(likha_bin())
        .args(["fmt", file_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        fmt_out.status.success(),
        "likha fmt failed: {}",
        String::from_utf8_lossy(&fmt_out.stderr)
    );

    let formatted = fs::read_to_string(&file_path).unwrap();
    assert!(
        formatted.contains("fn compute(a, b):"),
        "got:\n{}",
        formatted
    );
    assert!(
        formatted.contains("    let total = a + b * 2"),
        "got:\n{}",
        formatted
    );
    assert!(
        formatted.contains("        return total - 1"),
        "got:\n{}",
        formatted
    );
    assert!(
        formatted.contains("let res = compute(4, 5)"),
        "got:\n{}",
        formatted
    );

    // 3. --check should now succeed (idempotent)
    let check_after = Command::new(likha_bin())
        .args(["fmt", "--check", file_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        check_after.status.success(),
        "expected clean --check after formatting: {}",
        String::from_utf8_lossy(&check_after.stderr)
    );

    // 4. Verify formatted code runs cleanly on both Interpreter and VM with identical output
    let run_interp = Command::new(likha_bin())
        .args(["run", file_path.to_str().unwrap()])
        .output()
        .unwrap();
    let run_vm = Command::new(likha_bin())
        .args(["run", "--vm", "--release", file_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(run_interp.status.success());
    assert!(run_vm.status.success());
    assert_eq!(String::from_utf8_lossy(&run_interp.stdout).trim(), "13");
    assert_eq!(String::from_utf8_lossy(&run_vm.stdout).trim(), "13");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn did_you_mean_hints_appear_for_semantic_and_runtime_typos() {
    // 1. Semantic undefined variable typo
    let src_sema = "let total_count = 10\nprint(total_cunt)\n";
    let tokens = lexer::Lexer::new(src_sema).scan_tokens().unwrap();
    let prog = parser::Parser::new(tokens).parse().unwrap();
    let errs = sema::SemanticAnalyzer::new().analyze(&prog).unwrap_err();
    assert!(
        errs[0].message.contains("Undefined variable 'total_cunt'."),
        "got: {}",
        errs[0].message
    );
    assert!(
        errs[0].message.contains("Did you mean 'total_count'?"),
        "got: {}",
        errs[0].message
    );

    // 2. Runtime instance field/method typo across BOTH Interpreter and VM
    let src_oop = "\
class User:
    fn init(self, username):
        self.username = username

let u = User(\"ronar\")
print(u.usernme)
";
    let tokens = lexer::Lexer::new(src_oop).scan_tokens().unwrap();
    let prog = parser::Parser::new(tokens).parse().unwrap();

    let mut interp = interpreter::Interpreter::with_writer(Vec::new());
    let interp_err = interp.execute(&prog).unwrap_err();
    assert!(
        interp_err.message.contains("Did you mean 'username'?"),
        "interp err: {}",
        interp_err.message
    );

    let module = compiler::Compiler::new(compiler::CompileOptions { optimize: false })
        .compile(&prog)
        .unwrap();
    let mut machine = vm::Vm::with_writer(Vec::new());
    let vm_err = machine.run(&module).unwrap_err();
    assert!(
        vm_err.message.contains("Did you mean 'username'?"),
        "vm err: {}",
        vm_err.message
    );

    // 3. Runtime Database method typo
    let src_db = "\
import database
let db = database.connect(\"sqlite://:memory:\")
db.execte(\"SELECT 1\")
";
    let dir = unique_temp_dir("likha_typo_db");
    let db_file = dir.join("typo_db.src");
    fs::write(&db_file, src_db).unwrap();
    let (_, db_prog) = loader::load_file_with_imports(&db_file).unwrap();
    let mut interp_db = interpreter::Interpreter::with_writer(Vec::new());
    let db_err = interp_db.execute(&db_prog).unwrap_err();
    assert!(
        db_err.message.contains("Did you mean 'execute'?"),
        "db err: {}",
        db_err.message
    );

    // 4. Runtime HttpServer method typo
    let src_http = "\
import http
let app = http.create_server()
app.enable_cor(\"*\")
";
    let http_file = dir.join("typo_http.src");
    fs::write(&http_file, src_http).unwrap();
    let (_, http_prog) = loader::load_file_with_imports(&http_file).unwrap();
    let mut interp_http = interpreter::Interpreter::with_writer(Vec::new());
    let http_err = interp_http.execute(&http_prog).unwrap_err();
    assert!(
        http_err.message.contains("Did you mean 'enable_cors'?"),
        "http err: {}",
        http_err.message
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lsp_stdio_supports_document_formatting() {
    let mut child = Command::new(likha_bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn likha lsp");

    let mut stdin = child.stdin.take().unwrap();
    let payload = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///tmp/fmt_lsp.src","languageId":"likha","version":1,"text":"fn add(a,b):\n  return a+b\nprint(add(1,2))\n"}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///tmp/fmt_lsp.src"},"options":{"tabSize":4,"insertSpaces":true}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"shutdown","params":null}"#,
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#,
    ];
    for msg in payload {
        stdin.write_all(frame_json_rpc(msg).as_bytes()).unwrap();
    }
    drop(stdin);

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "likha lsp exited abnormally: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("\"documentFormattingProvider\":true"),
        "missing formatting capability in:\n{}",
        stdout
    );
    assert!(
        stdout.contains("fn add(a, b):\\n    return a + b\\nprint(add(1, 2))\\n"),
        "expected formatted text edit in:\n{}",
        stdout
    );
}

#[test]
fn dap_cli_end_to_end_breakpoints_stepping_variables_and_evaluate() {
    let dir = unique_temp_dir("likha_dap_cli");
    let script_path = dir.join("debug_demo.src");
    let script = "\
fn double(n):
    let out = n * 2
    return out

let a = 7
let b = double(a)
print(b)
";
    fs::write(&script_path, script).unwrap();
    let path_json =
        json::stringify(&Value::String(script_path.to_string_lossy().to_string())).unwrap();

    let mut child = Command::new(likha_bin())
        .arg("dap")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn likha dap");

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);

    let send = |stdin: &mut std::process::ChildStdin, body: String| {
        stdin.write_all(frame_json_rpc(&body).as_bytes()).unwrap();
        stdin.flush().unwrap();
    };

    send(
        &mut stdin,
        r#"{"seq":1,"type":"request","command":"initialize","arguments":{"adapterID":"likha"}}"#
            .to_string(),
    );
    send(
        &mut stdin,
        format!(
            r#"{{"seq":2,"type":"request","command":"launch","arguments":{{"program":{},"stopOnEntry":false}}}}"#,
            path_json
        ),
    );
    // Break on line 2 (`let out = n * 2` inside `double`)
    send(
        &mut stdin,
        format!(
            r#"{{"seq":3,"type":"request","command":"setBreakpoints","arguments":{{"source":{{"path":{}}},"breakpoints":[{{"line":2}}]}}}}"#,
            path_json
        ),
    );
    send(
        &mut stdin,
        r#"{"seq":4,"type":"request","command":"configurationDone"}"#.to_string(),
    );

    // Drain messages until we receive the first `stopped` event at line 2
    let mut saw_stopped = false;
    while let Some(msg) = read_framed_message(&mut reader) {
        if msg.contains("\"event\":\"stopped\"") {
            saw_stopped = true;
            break;
        }
    }
    assert!(saw_stopped, "expected DAP stopped event at breakpoint");

    // Step over (`next`) to line 3 (`return out`), where `out` is now bound to 14
    send(
        &mut stdin,
        r#"{"seq":5,"type":"request","command":"next","arguments":{"threadId":1}}"#.to_string(),
    );
    let mut saw_step_stopped = false;
    while let Some(msg) = read_framed_message(&mut reader) {
        if msg.contains("\"event\":\"stopped\"") && msg.contains("\"reason\":\"step\"") {
            saw_step_stopped = true;
            break;
        }
    }
    assert!(saw_step_stopped, "expected DAP stopped event after next");

    // Inspect stackTrace, variables (frame 1 locals = ref 2), and evaluate `out + 1`
    send(
        &mut stdin,
        r#"{"seq":6,"type":"request","command":"stackTrace","arguments":{"threadId":1}}"#
            .to_string(),
    );
    send(
        &mut stdin,
        r#"{"seq":7,"type":"request","command":"variables","arguments":{"variablesReference":2}}"#
            .to_string(),
    );
    send(
        &mut stdin,
        r#"{"seq":8,"type":"request","command":"evaluate","arguments":{"expression":"out + 1","frameId":1}}"#
            .to_string(),
    );
    send(
        &mut stdin,
        r#"{"seq":9,"type":"request","command":"continue","arguments":{"threadId":1}}"#.to_string(),
    );
    send(
        &mut stdin,
        r#"{"seq":10,"type":"request","command":"disconnect"}"#.to_string(),
    );
    drop(stdin);

    let mut remaining = String::new();
    while let Some(msg) = read_framed_message(&mut reader) {
        remaining.push_str(&msg);
        remaining.push('\n');
    }

    let status = child.wait().unwrap();
    assert!(status.success(), "likha dap exited abnormally");
    assert!(
        remaining.contains("\"name\":\"double\"") && remaining.contains("\"line\":3"),
        "expected stackTrace at double line 3:\n{}",
        remaining
    );
    assert!(
        remaining.contains("\"name\":\"out\"") && remaining.contains("\"value\":\"14\""),
        "expected variable out=14:\n{}",
        remaining
    );
    assert!(
        remaining.contains("\"result\":\"15\""),
        "expected evaluate(out + 1) = 15:\n{}",
        remaining
    );
    assert!(
        remaining.contains("\"event\":\"output\"") && remaining.contains("14"),
        "expected stdout output event with 14:\n{}",
        remaining
    );
    assert!(
        remaining.contains("\"event\":\"terminated\""),
        "expected terminated event:\n{}",
        remaining
    );

    let _ = fs::remove_dir_all(&dir);
}
