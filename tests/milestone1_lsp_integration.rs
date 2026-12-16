use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use likha::json;
use likha::lsp::analysis::path_to_uri;
use likha::value::Value;

fn send_frame(stdin: &mut impl Write, body: &str) {
    write!(stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
    stdin.flush().unwrap();
}

fn read_frame(reader: &mut impl BufRead) -> Value {
    let mut len: usize = 0;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        assert!(n > 0, "unexpected EOF from likha lsp");
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().unwrap();
            }
        }
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).unwrap();
    let text = String::from_utf8(buf).unwrap();
    json::parse(&text).expect("valid JSON-RPC from LSP")
}

#[test]
fn likha_lsp_supports_diagnostics_completion_hover_definition_and_signature_help() {
    let base = std::env::temp_dir().join(format!("likha_m1_lsp_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    let helper_path = base.join("helper.src");
    fs::write(
        &helper_path,
        "\
fn square(n):
    return n * n

let FACTOR = 2
",
    )
    .unwrap();

    let main_path = base.join("main.src");
    let main_uri = path_to_uri(&main_path);
    let helper_uri = path_to_uri(&helper_path);

    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let mut child = Command::new(likha_bin)
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to launch `likha lsp`");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    // 1. Initialize handshake
    send_frame(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    );
    let init_resp = read_frame(&mut stdout);
    let init_str = json::stringify(&init_resp).unwrap();
    assert!(init_str.contains("\"hoverProvider\":true"), "{}", init_str);
    assert!(
        init_str.contains("\"definitionProvider\":true"),
        "{}",
        init_str
    );
    assert!(
        init_str.contains("\"signatureHelpProvider\""),
        "{}",
        init_str
    );

    send_frame(
        &mut stdin,
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
    );

    // 2. Open document with an undefined variable -> real-time semantic diagnostic published
    let broken_src = "import database\nimport \"helper.src\" as h\nlet db = database.connect(\"sqlite://:memory:\")\nfn add_pair(a, b):\n    return a + b\nprint(not_defined)\n";
    let did_open = json::stringify(&Value::new_dict(vec![
        ("jsonrpc".into(), Value::String("2.0".into())),
        (
            "method".into(),
            Value::String("textDocument/didOpen".into()),
        ),
        (
            "params".into(),
            Value::new_dict(vec![(
                "textDocument".into(),
                Value::new_dict(vec![
                    ("uri".into(), Value::String(main_uri.clone())),
                    ("languageId".into(), Value::String("likha".into())),
                    ("version".into(), Value::Number(1.0)),
                    ("text".into(), Value::String(broken_src.into())),
                ]),
            )]),
        ),
    ]))
    .unwrap();
    send_frame(&mut stdin, &did_open);
    let diag1 = json::stringify(&read_frame(&mut stdout)).unwrap();
    assert!(
        diag1.contains("Undefined variable 'not_defined'"),
        "expected semantic diagnostic, got: {}",
        diag1
    );

    // 3. Edit document to fix error -> diagnostics cleared to []
    let clean_src = "import database\nimport \"helper.src\" as h\nlet db = database.connect(\"sqlite://:memory:\")\nfn add_pair(a, b):\n    return a + b\nlet res = add_pair(10, h.square(4))\ndb.execute(\"SELECT 1\", [])\n";
    let did_change = json::stringify(&Value::new_dict(vec![
        ("jsonrpc".into(), Value::String("2.0".into())),
        (
            "method".into(),
            Value::String("textDocument/didChange".into()),
        ),
        (
            "params".into(),
            Value::new_dict(vec![
                (
                    "textDocument".into(),
                    Value::new_dict(vec![
                        ("uri".into(), Value::String(main_uri.clone())),
                        ("version".into(), Value::Number(2.0)),
                    ]),
                ),
                (
                    "contentChanges".into(),
                    Value::new_list(vec![Value::new_dict(vec![(
                        "text".into(),
                        Value::String(clean_src.into()),
                    )])]),
                ),
            ]),
        ),
    ]))
    .unwrap();
    send_frame(&mut stdin, &did_change);
    let diag2 = json::stringify(&read_frame(&mut stdout)).unwrap();
    assert!(
        diag2.contains("\"diagnostics\":[]"),
        "expected cleared diagnostics, got: {}",
        diag2
    );

    // 4. Hover on `db.execute` (line 6, char 5)
    send_frame(
        &mut stdin,
        &format!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{{"textDocument":{{"uri":"{}"}},"position":{{"line":6,"character":5}}}}}}"#,
            main_uri
        ),
    );
    let hover_resp = json::stringify(&read_frame(&mut stdout)).unwrap();
    assert!(
        hover_resp.contains("db.execute(sql[, params])"),
        "hover got: {}",
        hover_resp
    );

    // 5. Go-to-definition on `h.square` (line 5, char 27) -> jumps cross-file to helper.src line 0!
    send_frame(
        &mut stdin,
        &format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"textDocument/definition","params":{{"textDocument":{{"uri":"{}"}},"position":{{"line":5,"character":27}}}}}}"#,
            main_uri
        ),
    );
    let def_resp = json::stringify(&read_frame(&mut stdout)).unwrap();
    assert!(
        def_resp.contains(&helper_uri),
        "expected cross-file jump to {}, got: {}",
        helper_uri,
        def_resp
    );
    assert!(def_resp.contains("\"line\":0"), "def got: {}", def_resp);

    // 6. Signature help inside `add_pair(10, ...)` (line 5, char 24 -> activeParameter = 1)
    send_frame(
        &mut stdin,
        &format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"textDocument/signatureHelp","params":{{"textDocument":{{"uri":"{}"}},"position":{{"line":5,"character":24}}}}}}"#,
            main_uri
        ),
    );
    let sig_resp = json::stringify(&read_frame(&mut stdout)).unwrap();
    assert!(
        sig_resp.contains("fn add_pair(a, b)"),
        "sig got: {}",
        sig_resp
    );
    assert!(
        sig_resp.contains("\"activeParameter\":1"),
        "sig got: {}",
        sig_resp
    );

    // 7. Mid-keystroke completion after `db.` (even with temporary syntax error!)
    let typing_dot = format!("{}\ndb.", clean_src);
    let did_change_dot = json::stringify(&Value::new_dict(vec![
        ("jsonrpc".into(), Value::String("2.0".into())),
        (
            "method".into(),
            Value::String("textDocument/didChange".into()),
        ),
        (
            "params".into(),
            Value::new_dict(vec![
                (
                    "textDocument".into(),
                    Value::new_dict(vec![
                        ("uri".into(), Value::String(main_uri.clone())),
                        ("version".into(), Value::Number(3.0)),
                    ]),
                ),
                (
                    "contentChanges".into(),
                    Value::new_list(vec![Value::new_dict(vec![(
                        "text".into(),
                        Value::String(typing_dot),
                    )])]),
                ),
            ]),
        ),
    ]))
    .unwrap();
    send_frame(&mut stdin, &did_change_dot);
    let _diag3 = read_frame(&mut stdout); // consumes publishDiagnostics

    send_frame(
        &mut stdin,
        &format!(
            r#"{{"jsonrpc":"2.0","id":5,"method":"textDocument/completion","params":{{"textDocument":{{"uri":"{}"}},"position":{{"line":8,"character":3}}}}}}"#,
            main_uri
        ),
    );
    let comp_resp = json::stringify(&read_frame(&mut stdout)).unwrap();
    assert!(
        comp_resp.contains("\"label\":\"query_one\""),
        "comp got: {}",
        comp_resp
    );
    assert!(
        comp_resp.contains("\"label\":\"migrate\""),
        "comp got: {}",
        comp_resp
    );

    // 8. Clean shutdown + exit
    send_frame(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":6,"method":"shutdown","params":null}"#,
    );
    let _shutdown_resp = read_frame(&mut stdout);
    send_frame(
        &mut stdin,
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#,
    );
    drop(stdin);

    let status = child.wait().expect("likha lsp wait failed");
    let _ = fs::remove_dir_all(&base);
    assert!(status.success(), "likha lsp exited with {:?}", status);
}

#[test]
fn standalone_likha_lsp_binary_initializes_and_exits_cleanly() {
    let lsp_bin = env!("CARGO_BIN_EXE_likha-lsp");
    let mut child = Command::new(lsp_bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("failed to launch standalone `likha-lsp`");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    send_frame(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    );
    let resp = json::stringify(&read_frame(&mut stdout)).unwrap();
    assert!(resp.contains("\"name\":\"likha-lsp\""), "got: {}", resp);

    send_frame(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown","params":null}"#,
    );
    let _ = read_frame(&mut stdout);
    send_frame(
        &mut stdin,
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#,
    );
    drop(stdin);

    assert!(child.wait().unwrap().success());
}
