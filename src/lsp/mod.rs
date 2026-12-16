pub mod analysis;
pub mod docs;

use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Write};

use crate::formatter;
use crate::json;
use crate::lsp::analysis::{
    call_context_at_position, dot_receiver_at_position, word_at_position, DocumentAnalysis,
    LspDiagnostic, SymbolInfo, SymbolKind,
};
use crate::lsp::docs::{
    lookup_global_doc, lookup_member_docs, DocEntry, BUILTINS, KEYWORDS, NATIVE_MODULES,
};
use crate::value::Value;

const SERVER_NAME: &str = "likha-lsp";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Starts the Likha Language Server over standard input/output (JSON-RPC 2.0).
/// Returns `Ok(true)` if shut down cleanly via LSP `shutdown` -> `exit`.
pub fn run_stdio_server() -> io::Result<bool> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut server = LspServer::new();
    server.serve(BufReader::new(stdin.lock()), stdout.lock())?;
    Ok(server.shutdown_requested)
}

pub struct LspServer {
    documents: HashMap<String, DocumentAnalysis>,
    shutdown_requested: bool,
}

impl LspServer {
    pub fn new() -> Self {
        Self {
            documents: HashMap::new(),
            shutdown_requested: false,
        }
    }

    pub fn serve<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> io::Result<()> {
        while let Some(raw_body) = read_lsp_message(&mut reader)? {
            let Ok(msg) = json::parse(&raw_body) else {
                continue;
            };
            let Some(method) = dict_get_string(&msg, "method") else {
                continue;
            };
            let id = dict_get(&msg, "id");
            let params = dict_get(&msg, "params").unwrap_or(Value::Null);

            match method.as_str() {
                "initialize" => {
                    let result = build_initialize_result();
                    if let Some(req_id) = id {
                        write_lsp_response(&mut writer, req_id, result)?;
                    }
                }
                "initialized" => {}
                "shutdown" => {
                    self.shutdown_requested = true;
                    if let Some(req_id) = id {
                        write_lsp_response(&mut writer, req_id, Value::Null)?;
                    }
                }
                "exit" => {
                    break;
                }
                "textDocument/didOpen" => {
                    if let Some(td) = dict_get(&params, "textDocument") {
                        if let (Some(uri), Some(text)) =
                            (dict_get_string(&td, "uri"), dict_get_string(&td, "text"))
                        {
                            let analysis = DocumentAnalysis::analyze(&uri, &text);
                            let diags = diagnostics_to_lsp(&analysis.diagnostics);
                            self.documents.insert(uri.clone(), analysis);
                            publish_diagnostics(&mut writer, &uri, diags)?;
                        }
                    }
                }
                "textDocument/didChange" => {
                    if let Some(td) = dict_get(&params, "textDocument") {
                        if let Some(uri) = dict_get_string(&td, "uri") {
                            if let Some(Value::List(changes)) = dict_get(&params, "contentChanges")
                            {
                                let latest_text = changes
                                    .borrow()
                                    .last()
                                    .and_then(|item| dict_get_string(item, "text"));
                                if let Some(text) = latest_text {
                                    let mut analysis = DocumentAnalysis::analyze(&uri, &text);
                                    if analysis.symbols.is_empty() {
                                        if let Some(prev) = self.documents.get(&uri) {
                                            analysis.symbols = prev.symbols.clone();
                                            analysis.class_methods = prev.class_methods.clone();
                                            analysis.module_exports = prev.module_exports.clone();
                                            analysis.imports = prev.imports.clone();
                                        }
                                    }
                                    let diags = diagnostics_to_lsp(&analysis.diagnostics);
                                    self.documents.insert(uri.clone(), analysis);
                                    publish_diagnostics(&mut writer, &uri, diags)?;
                                }
                            }
                        }
                    }
                }
                "textDocument/didSave" => {
                    if let Some(td) = dict_get(&params, "textDocument") {
                        if let Some(uri) = dict_get_string(&td, "uri") {
                            let text_opt = dict_get_string(&params, "text")
                                .or_else(|| self.documents.get(&uri).map(|d| d.text.clone()));
                            if let Some(text) = text_opt {
                                let analysis = DocumentAnalysis::analyze(&uri, &text);
                                let diags = diagnostics_to_lsp(&analysis.diagnostics);
                                self.documents.insert(uri.clone(), analysis);
                                publish_diagnostics(&mut writer, &uri, diags)?;
                            }
                        }
                    }
                }
                "textDocument/didClose" => {
                    if let Some(td) = dict_get(&params, "textDocument") {
                        if let Some(uri) = dict_get_string(&td, "uri") {
                            self.documents.remove(&uri);
                            publish_diagnostics(&mut writer, &uri, Vec::new())?;
                        }
                    }
                }
                "textDocument/completion" => {
                    let result = self.handle_completion(&params);
                    if let Some(req_id) = id {
                        write_lsp_response(&mut writer, req_id, result)?;
                    }
                }
                "textDocument/hover" => {
                    let result = self.handle_hover(&params);
                    if let Some(req_id) = id {
                        write_lsp_response(&mut writer, req_id, result)?;
                    }
                }
                "textDocument/definition" => {
                    let result = self.handle_definition(&params);
                    if let Some(req_id) = id {
                        write_lsp_response(&mut writer, req_id, result)?;
                    }
                }
                "textDocument/signatureHelp" => {
                    let result = self.handle_signature_help(&params);
                    if let Some(req_id) = id {
                        write_lsp_response(&mut writer, req_id, result)?;
                    }
                }
                "textDocument/formatting" => {
                    let result = self.handle_formatting(&params);
                    if let Some(req_id) = id {
                        write_lsp_response(&mut writer, req_id, result)?;
                    }
                }
                _ => {
                    if let Some(req_id) = id {
                        write_lsp_error(
                            &mut writer,
                            req_id,
                            -32601,
                            &format!("Method not found: {}", method),
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    fn handle_completion(&self, params: &Value) -> Value {
        let Some((uri, line, character)) = extract_text_doc_position(params) else {
            return Value::new_list(Vec::new());
        };
        let Some(doc) = self.documents.get(&uri) else {
            return Value::new_list(Vec::new());
        };

        // 1. Member completion after `<receiver>.`
        if let Some(receiver) = dot_receiver_at_position(&doc.text, line, character) {
            return self.complete_members(doc, &receiver);
        }

        // 2. General scope completion (document symbols + built-ins + native modules + keywords)
        let mut items: Vec<Value> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for sym in &doc.symbols {
            if seen.insert(sym.name.clone()) {
                items.push(completion_item(
                    &sym.name,
                    sym.kind.lsp_completion_kind(),
                    &sym.detail,
                    &format!("Declared at line {}", sym.line),
                ));
            }
        }

        for entry in BUILTINS
            .iter()
            .chain(NATIVE_MODULES.iter())
            .chain(KEYWORDS.iter())
        {
            if seen.insert(entry.name.to_string()) {
                items.push(completion_item(
                    entry.name,
                    entry.lsp_kind,
                    entry.signature,
                    entry.doc,
                ));
            }
        }

        Value::new_list(items)
    }

    fn complete_members(&self, doc: &DocumentAnalysis, receiver: &str) -> Value {
        let mut items: Vec<Value> = Vec::new();

        // Imported file module alias (e.g. `routes.`, `students_mod.`)
        if let Some(exports) = doc.module_exports.get(receiver) {
            for sym in exports {
                items.push(completion_item(
                    &sym.name,
                    sym.kind.lsp_completion_kind(),
                    &sym.detail,
                    &format!("Exported from module `{}`", receiver),
                ));
            }
            return Value::new_list(items);
        }

        // Native module or inferred native handle type (`database`, `Database`, `http`, `HttpServer`, `crypto`)
        let target_type = doc
            .lookup_type_for_ident(receiver)
            .unwrap_or_else(|| receiver.to_string());

        let native_members = lookup_member_docs(&target_type);
        if !native_members.is_empty() {
            for entry in native_members {
                items.push(completion_item(
                    entry.name,
                    entry.lsp_kind,
                    entry.signature,
                    entry.doc,
                ));
            }
            return Value::new_list(items);
        }

        // User-defined class methods (e.g. `repo.` or `self.`)
        if let Some(methods) = doc.class_methods.get(&target_type) {
            for m in methods {
                items.push(completion_item(
                    &m.name,
                    SymbolKind::Method.lsp_completion_kind(),
                    &m.detail,
                    &format!("Method of class `{}`", target_type),
                ));
            }
        }

        Value::new_list(items)
    }

    fn handle_hover(&self, params: &Value) -> Value {
        let Some((uri, line, character)) = extract_text_doc_position(params) else {
            return Value::Null;
        };
        let Some(doc) = self.documents.get(&uri) else {
            return Value::Null;
        };
        let Some(ctx) = word_at_position(&doc.text, line, character) else {
            return Value::Null;
        };

        // Member hover (`receiver.word`)
        if let Some(receiver) = ctx.receiver {
            if let Some(exports) = doc.module_exports.get(&receiver) {
                if let Some(sym) = exports.iter().find(|s| s.name == ctx.word) {
                    return hover_markdown(&format!(
                        "```likha\n{}\n```\nExported {} from module `{}` (line {}).",
                        sym.detail,
                        sym.kind.label(),
                        receiver,
                        sym.line
                    ));
                }
            }

            let target_type = doc
                .lookup_type_for_ident(&receiver)
                .unwrap_or_else(|| receiver.clone());

            if let Some(entry) = lookup_member_docs(&target_type)
                .iter()
                .find(|d| d.name == ctx.word)
            {
                return hover_markdown(&format_doc_entry_markdown(entry));
            }

            if let Some(methods) = doc.class_methods.get(&target_type) {
                if let Some(m) = methods.iter().find(|m| m.name == ctx.word) {
                    return hover_markdown(&format!(
                        "```likha\n{}\n```\nMethod on class `{}` (line {}).",
                        m.detail, target_type, m.line
                    ));
                }
            }
        }

        // Document symbol hover
        if let Some(sym) = doc.find_symbol(&ctx.word) {
            return hover_markdown(&format!(
                "```likha\n{}\n```\nLikha {} (defined at line {}).",
                sym.detail,
                sym.kind.label(),
                sym.line
            ));
        }

        // Global built-in / keyword / native module hover
        if let Some(entry) = lookup_global_doc(&ctx.word) {
            return hover_markdown(&format_doc_entry_markdown(entry));
        }

        Value::Null
    }

    fn handle_definition(&self, params: &Value) -> Value {
        let Some((uri, line, character)) = extract_text_doc_position(params) else {
            return Value::Null;
        };
        let Some(doc) = self.documents.get(&uri) else {
            return Value::Null;
        };

        // 1. Clicking on an `import "file.src"` line jumps straight to that file
        let line_1based = line + 1;
        if let Some(imp) = doc
            .imports
            .iter()
            .find(|i| i.line == line_1based && !i.is_native)
        {
            if let Some(target_uri) = &imp.resolved_uri {
                return lsp_location(target_uri, 0, 0);
            }
        }

        let Some(ctx) = word_at_position(&doc.text, line, character) else {
            return Value::Null;
        };

        // 2. Member definition (`alias.member` or `instance.method`)
        if let Some(receiver) = ctx.receiver {
            if let Some(exports) = doc.module_exports.get(&receiver) {
                if let Some(sym) = exports.iter().find(|s| s.name == ctx.word) {
                    return lsp_location(
                        &sym.uri,
                        sym.line.saturating_sub(1),
                        sym.column.saturating_sub(1),
                    );
                }
            }

            let target_type = doc
                .lookup_type_for_ident(&receiver)
                .unwrap_or_else(|| receiver.clone());
            if let Some(methods) = doc.class_methods.get(&target_type) {
                if let Some(m) = methods.iter().find(|m| m.name == ctx.word) {
                    return lsp_location(
                        &m.uri,
                        m.line.saturating_sub(1),
                        m.column.saturating_sub(1),
                    );
                }
            }
        }

        // 3. Local / top-level / unaliased-import symbol definition
        if let Some(sym) = doc.find_symbol(&ctx.word) {
            return lsp_location(
                &sym.uri,
                sym.line.saturating_sub(1),
                sym.column.saturating_sub(1),
            );
        }

        Value::Null
    }

    fn handle_signature_help(&self, params: &Value) -> Value {
        let Some((uri, line, character)) = extract_text_doc_position(params) else {
            return Value::Null;
        };
        let Some(doc) = self.documents.get(&uri) else {
            return Value::Null;
        };
        let Some(call) = call_context_at_position(&doc.text, line, character) else {
            return Value::Null;
        };

        // 1. Member call (`receiver.callee(...)`)
        if let Some(receiver) = call.receiver {
            if let Some(exports) = doc.module_exports.get(&receiver) {
                if let Some(sym) = exports.iter().find(|s| s.name == call.callee) {
                    return build_signature_help_from_sym(sym, call.active_param);
                }
            }

            let target_type = doc
                .lookup_type_for_ident(&receiver)
                .unwrap_or_else(|| receiver.clone());

            if let Some(entry) = lookup_member_docs(&target_type)
                .iter()
                .find(|d| d.name == call.callee)
            {
                return build_signature_help_from_doc(entry, call.active_param);
            }

            if let Some(methods) = doc.class_methods.get(&target_type) {
                if let Some(m) = methods.iter().find(|m| m.name == call.callee) {
                    return build_signature_help_from_sym(m, call.active_param);
                }
            }
        }

        // 2. Local function or class constructor call
        if let Some(sym) = doc.find_symbol(&call.callee) {
            if matches!(sym.kind, SymbolKind::Function | SymbolKind::Class) {
                return build_signature_help_from_sym(sym, call.active_param);
            }
        }

        // 3. Built-in function or `print(...)`
        if let Some(entry) = lookup_global_doc(&call.callee) {
            if !entry.params.is_empty() || entry.lsp_kind == 3 {
                return build_signature_help_from_doc(entry, call.active_param);
            }
        }

        Value::Null
    }

    fn handle_formatting(&self, params: &Value) -> Value {
        let Some(td) = dict_get(params, "textDocument") else {
            return Value::new_list(Vec::new());
        };
        let Some(uri) = dict_get_string(&td, "uri") else {
            return Value::new_list(Vec::new());
        };
        let Some(doc) = self.documents.get(&uri) else {
            return Value::new_list(Vec::new());
        };
        let Ok(formatted) = formatter::format_source(&doc.text) else {
            return Value::new_list(Vec::new());
        };
        if formatted == doc.text {
            return Value::new_list(Vec::new());
        }
        let line_count = doc.text.lines().count();
        let edit = Value::new_dict(vec![
            (
                "range".to_string(),
                Value::new_dict(vec![
                    (
                        "start".to_string(),
                        Value::new_dict(vec![
                            ("line".to_string(), Value::Number(0.0)),
                            ("character".to_string(), Value::Number(0.0)),
                        ]),
                    ),
                    (
                        "end".to_string(),
                        Value::new_dict(vec![
                            ("line".to_string(), Value::Number((line_count + 1) as f64)),
                            ("character".to_string(), Value::Number(0.0)),
                        ]),
                    ),
                ]),
            ),
            ("newText".to_string(), Value::String(formatted)),
        ]);
        Value::new_list(vec![edit])
    }
}

impl Default for LspServer {
    fn default() -> Self {
        Self::new()
    }
}

// --- LSP JSON-RPC 2.0 Framing & Builders ---

fn read_lsp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;

    loop {
        let mut header_line = String::new();
        let n = reader.read_line(&mut header_line)?;
        if n == 0 {
            return Ok(None); // Clean EOF
        }
        let trimmed = header_line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().ok();
            }
        }
    }

    let Some(len) = content_length else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(Some(String::from_utf8_lossy(&buf).to_string()))
}

fn write_lsp_message<W: Write>(writer: &mut W, payload: &Value) -> io::Result<()> {
    let body = json::stringify(payload).unwrap_or_else(|_| "{}".to_string());
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

fn write_lsp_response<W: Write>(writer: &mut W, id: Value, result: Value) -> io::Result<()> {
    let msg = Value::new_dict(vec![
        ("jsonrpc".to_string(), Value::String("2.0".to_string())),
        ("id".to_string(), id),
        ("result".to_string(), result),
    ]);
    write_lsp_message(writer, &msg)
}

fn write_lsp_error<W: Write>(
    writer: &mut W,
    id: Value,
    code: i32,
    message: &str,
) -> io::Result<()> {
    let msg = Value::new_dict(vec![
        ("jsonrpc".to_string(), Value::String("2.0".to_string())),
        ("id".to_string(), id),
        (
            "error".to_string(),
            Value::new_dict(vec![
                ("code".to_string(), Value::Number(code as f64)),
                ("message".to_string(), Value::String(message.to_string())),
            ]),
        ),
    ]);
    write_lsp_message(writer, &msg)
}

fn publish_diagnostics<W: Write>(
    writer: &mut W,
    uri: &str,
    diagnostics: Vec<Value>,
) -> io::Result<()> {
    let notification = Value::new_dict(vec![
        ("jsonrpc".to_string(), Value::String("2.0".to_string())),
        (
            "method".to_string(),
            Value::String("textDocument/publishDiagnostics".to_string()),
        ),
        (
            "params".to_string(),
            Value::new_dict(vec![
                ("uri".to_string(), Value::String(uri.to_string())),
                ("diagnostics".to_string(), Value::new_list(diagnostics)),
            ]),
        ),
    ]);
    write_lsp_message(writer, &notification)
}

fn build_initialize_result() -> Value {
    Value::new_dict(vec![
        (
            "capabilities".to_string(),
            Value::new_dict(vec![
                ("textDocumentSync".to_string(), Value::Number(1.0)),
                (
                    "completionProvider".to_string(),
                    Value::new_dict(vec![(
                        "triggerCharacters".to_string(),
                        Value::new_list(vec![Value::String(".".to_string())]),
                    )]),
                ),
                ("hoverProvider".to_string(), Value::Bool(true)),
                ("definitionProvider".to_string(), Value::Bool(true)),
                ("documentFormattingProvider".to_string(), Value::Bool(true)),
                (
                    "signatureHelpProvider".to_string(),
                    Value::new_dict(vec![(
                        "triggerCharacters".to_string(),
                        Value::new_list(vec![
                            Value::String("(".to_string()),
                            Value::String(",".to_string()),
                        ]),
                    )]),
                ),
            ]),
        ),
        (
            "serverInfo".to_string(),
            Value::new_dict(vec![
                ("name".to_string(), Value::String(SERVER_NAME.to_string())),
                (
                    "version".to_string(),
                    Value::String(SERVER_VERSION.to_string()),
                ),
            ]),
        ),
    ])
}

fn diagnostics_to_lsp(diags: &[LspDiagnostic]) -> Vec<Value> {
    diags
        .iter()
        .map(|d| {
            let start = Value::new_dict(vec![
                ("line".to_string(), Value::Number(d.line as f64)),
                ("character".to_string(), Value::Number(d.character as f64)),
            ]);
            let end = Value::new_dict(vec![
                ("line".to_string(), Value::Number(d.line as f64)),
                (
                    "character".to_string(),
                    Value::Number((d.character + 1) as f64),
                ),
            ]);
            Value::new_dict(vec![
                (
                    "range".to_string(),
                    Value::new_dict(vec![("start".to_string(), start), ("end".to_string(), end)]),
                ),
                ("severity".to_string(), Value::Number(d.severity as f64)),
                ("source".to_string(), Value::String("likha".to_string())),
                ("message".to_string(), Value::String(d.message.clone())),
            ])
        })
        .collect()
}

fn completion_item(label: &str, kind: u8, detail: &str, doc: &str) -> Value {
    Value::new_dict(vec![
        ("label".to_string(), Value::String(label.to_string())),
        ("kind".to_string(), Value::Number(kind as f64)),
        ("detail".to_string(), Value::String(detail.to_string())),
        (
            "documentation".to_string(),
            Value::new_dict(vec![
                ("kind".to_string(), Value::String("markdown".to_string())),
                ("value".to_string(), Value::String(doc.to_string())),
            ]),
        ),
    ])
}

fn hover_markdown(md: &str) -> Value {
    Value::new_dict(vec![(
        "contents".to_string(),
        Value::new_dict(vec![
            ("kind".to_string(), Value::String("markdown".to_string())),
            ("value".to_string(), Value::String(md.to_string())),
        ]),
    )])
}

fn format_doc_entry_markdown(entry: &DocEntry) -> String {
    format!("```likha\n{}\n```\n{}", entry.signature, entry.doc)
}

fn lsp_location(uri: &str, line: usize, character: usize) -> Value {
    let pos = Value::new_dict(vec![
        ("line".to_string(), Value::Number(line as f64)),
        ("character".to_string(), Value::Number(character as f64)),
    ]);
    Value::new_dict(vec![
        ("uri".to_string(), Value::String(uri.to_string())),
        (
            "range".to_string(),
            Value::new_dict(vec![
                ("start".to_string(), pos.clone()),
                ("end".to_string(), pos),
            ]),
        ),
    ])
}

fn build_signature_help_from_doc(entry: &DocEntry, active_param: usize) -> Value {
    let params: Vec<Value> = entry
        .params
        .iter()
        .map(|p| Value::new_dict(vec![("label".to_string(), Value::String((*p).to_string()))]))
        .collect();
    let clamped = if params.is_empty() {
        0
    } else {
        active_param.min(params.len() - 1)
    };
    let sig = Value::new_dict(vec![
        (
            "label".to_string(),
            Value::String(entry.signature.to_string()),
        ),
        (
            "documentation".to_string(),
            Value::String(entry.doc.to_string()),
        ),
        ("parameters".to_string(), Value::new_list(params)),
    ]);
    Value::new_dict(vec![
        ("signatures".to_string(), Value::new_list(vec![sig])),
        ("activeSignature".to_string(), Value::Number(0.0)),
        ("activeParameter".to_string(), Value::Number(clamped as f64)),
    ])
}

fn build_signature_help_from_sym(sym: &SymbolInfo, active_param: usize) -> Value {
    let label = if sym.kind == SymbolKind::Class {
        format!("{}({})", sym.name, sym.params.join(", "))
    } else {
        sym.detail.clone()
    };
    let params: Vec<Value> = sym
        .params
        .iter()
        .map(|p| Value::new_dict(vec![("label".to_string(), Value::String(p.clone()))]))
        .collect();
    let clamped = if params.is_empty() {
        0
    } else {
        active_param.min(params.len() - 1)
    };
    let sig = Value::new_dict(vec![
        ("label".to_string(), Value::String(label)),
        ("parameters".to_string(), Value::new_list(params)),
    ]);
    Value::new_dict(vec![
        ("signatures".to_string(), Value::new_list(vec![sig])),
        ("activeSignature".to_string(), Value::Number(0.0)),
        ("activeParameter".to_string(), Value::Number(clamped as f64)),
    ])
}

fn extract_text_doc_position(params: &Value) -> Option<(String, usize, usize)> {
    let td = dict_get(params, "textDocument")?;
    let uri = dict_get_string(&td, "uri")?;
    let pos = dict_get(params, "position")?;
    let line = match dict_get(&pos, "line")? {
        Value::Number(n) => n as usize,
        _ => return None,
    };
    let character = match dict_get(&pos, "character")? {
        Value::Number(n) => n as usize,
        _ => return None,
    };
    Some((uri, line, character))
}

fn dict_get(val: &Value, key: &str) -> Option<Value> {
    let Value::Dict(entries) = val else {
        return None;
    };
    entries
        .borrow()
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
}

fn dict_get_string(val: &Value, key: &str) -> Option<String> {
    match dict_get(val, key)? {
        Value::String(s) => Some(s),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame(json_body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{}", json_body.len(), json_body)
    }

    #[test]
    fn lsp_server_handles_initialize_diagnostics_completion_hover_and_shutdown() {
        let mut input = String::new();
        input.push_str(&frame(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        ));
        input.push_str(&frame(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///test.src","languageId":"likha","version":1,"text":"import database\nlet db = database.connect(\"sqlite://:memory:\")\nprint(missing_var)\n"}}}"#,
        ));
        input.push_str(&frame(
            r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///test.src"},"position":{"line":1,"character":20}}}"#,
        ));
        input.push_str(&frame(
            r#"{"jsonrpc":"2.0","id":3,"method":"shutdown","params":null}"#,
        ));
        input.push_str(&frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

        let mut output = Vec::new();
        let mut server = LspServer::new();
        server
            .serve(Cursor::new(input.into_bytes()), &mut output)
            .expect("lsp serve failed");

        let out_str = String::from_utf8(output).unwrap();
        assert!(
            out_str.contains("\"name\":\"likha-lsp\""),
            "got: {}",
            out_str
        );
        assert!(
            out_str.contains("Undefined variable 'missing_var'"),
            "got: {}",
            out_str
        );
        assert!(
            out_str.contains("database.connect(uri_or_path)"),
            "got: {}",
            out_str
        );
    }
}
