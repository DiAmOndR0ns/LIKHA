//! Debug Adapter Protocol (DAP) server for Likha (`likha dap`).
//!
//! Speaks standard DAP JSON over `Content-Length`-framed stdio with zero external
//! dependencies, powering interactive debugging (breakpoints, stepping, stack traces,
//! local/global variable inspection, and expression evaluation) in VS Code and
//! other DAP-compatible editors.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::diagnostic;
use crate::interpreter::{DebugAction, DebugFrame, Interpreter};
use crate::json;
use crate::loader;
use crate::value::Value;

/// Runs the Likha Debug Adapter over standard input/output until disconnect or EOF.
pub fn run_stdio_dap() -> io::Result<()> {
    let reader = BufReader::new(io::stdin());
    let writer = io::stdout();
    let _ = serve_dap(reader, writer)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepMode {
    Run,
    Entry,
    StepIn,
    StepOver { target_depth: usize },
    StepOut { target_depth: usize },
}

struct SharedOutput {
    buf: Rc<RefCell<Vec<u8>>>,
}

impl Write for SharedOutput {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.borrow_mut().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct DapTransport<R: BufRead, W: Write> {
    reader: R,
    writer: W,
    next_seq: usize,
    program_path: Option<PathBuf>,
    stop_on_entry: bool,
    breakpoints: HashMap<String, HashSet<usize>>,
    step_mode: StepMode,
    disconnected: bool,
    terminated: bool,
}

impl<R: BufRead, W: Write> DapTransport<R, W> {
    fn new(reader: R, writer: W) -> Self {
        Self {
            reader,
            writer,
            next_seq: 1,
            program_path: None,
            stop_on_entry: false,
            breakpoints: HashMap::new(),
            step_mode: StepMode::Run,
            disconnected: false,
            terminated: false,
        }
    }

    fn take_seq(&mut self) -> usize {
        let s = self.next_seq;
        self.next_seq += 1;
        s
    }

    fn send_response(
        &mut self,
        request_seq: usize,
        command: &str,
        body: Option<Value>,
    ) -> io::Result<()> {
        let seq = self.take_seq();
        let mut fields = vec![
            ("seq".to_string(), Value::Number(seq as f64)),
            ("type".to_string(), Value::String("response".to_string())),
            ("request_seq".to_string(), Value::Number(request_seq as f64)),
            ("success".to_string(), Value::Bool(true)),
            ("command".to_string(), Value::String(command.to_string())),
        ];
        if let Some(b) = body {
            fields.push(("body".to_string(), b));
        }
        write_dap_message(&mut self.writer, &Value::new_dict(fields))
    }

    fn send_error_response(
        &mut self,
        request_seq: usize,
        command: &str,
        message: &str,
    ) -> io::Result<()> {
        let seq = self.take_seq();
        let msg = Value::new_dict(vec![
            ("seq".to_string(), Value::Number(seq as f64)),
            ("type".to_string(), Value::String("response".to_string())),
            ("request_seq".to_string(), Value::Number(request_seq as f64)),
            ("success".to_string(), Value::Bool(false)),
            ("command".to_string(), Value::String(command.to_string())),
            ("message".to_string(), Value::String(message.to_string())),
        ]);
        write_dap_message(&mut self.writer, &msg)
    }

    fn send_event(&mut self, event: &str, body: Option<Value>) -> io::Result<()> {
        let seq = self.take_seq();
        let mut fields = vec![
            ("seq".to_string(), Value::Number(seq as f64)),
            ("type".to_string(), Value::String("event".to_string())),
            ("event".to_string(), Value::String(event.to_string())),
        ];
        if let Some(b) = body {
            fields.push(("body".to_string(), b));
        }
        write_dap_message(&mut self.writer, &Value::new_dict(fields))
    }

    fn flush_program_output(&mut self, out_buf: &Rc<RefCell<Vec<u8>>>) -> io::Result<()> {
        let bytes: Vec<u8> = {
            let mut guard = out_buf.borrow_mut();
            if guard.is_empty() {
                return Ok(());
            }
            std::mem::take(&mut *guard)
        };
        let text = String::from_utf8_lossy(&bytes).to_string();
        self.send_event(
            "output",
            Some(Value::new_dict(vec![
                ("category".to_string(), Value::String("stdout".to_string())),
                ("output".to_string(), Value::String(text)),
            ])),
        )
    }

    fn handle_set_breakpoints(&mut self, req_seq: usize, args: &Value) -> io::Result<()> {
        let source_path = dict_get(args, "source")
            .and_then(|s| dict_get_string(&s, "path"))
            .unwrap_or_default();
        let norm_key = normalize_path_key(&source_path);

        let mut lines = HashSet::new();
        let mut verified = Vec::new();
        if let Some(Value::List(bps)) = dict_get(args, "breakpoints") {
            for bp in bps.borrow().iter() {
                if let Some(line) = dict_get_usize(bp, "line") {
                    lines.insert(line);
                    verified.push(Value::new_dict(vec![
                        ("verified".to_string(), Value::Bool(true)),
                        ("line".to_string(), Value::Number(line as f64)),
                    ]));
                }
            }
        }
        self.breakpoints.insert(norm_key, lines);
        self.send_response(
            req_seq,
            "setBreakpoints",
            Some(Value::new_dict(vec![(
                "breakpoints".to_string(),
                Value::new_list(verified),
            )])),
        )
    }

    fn has_breakpoint_at(&self, line: usize) -> bool {
        if let Some(ref prog) = self.program_path {
            let prog_key = normalize_path_key(&prog.to_string_lossy());
            if let Some(set) = self.breakpoints.get(&prog_key) {
                if set.contains(&line) {
                    return true;
                }
            }
            // Also check by canonicalized path or filename fallback for relative vs absolute paths
            if let Ok(canon) = std::fs::canonicalize(prog) {
                let canon_key = normalize_path_key(&canon.to_string_lossy());
                if let Some(set) = self.breakpoints.get(&canon_key) {
                    if set.contains(&line) {
                        return true;
                    }
                }
            }
            if let Some(file_name) = prog.file_name().and_then(|n| n.to_str()) {
                let lower_name = file_name.to_ascii_lowercase();
                for (key, set) in &self.breakpoints {
                    if (key.ends_with(&format!("/{}", lower_name)) || key == &lower_name)
                        && set.contains(&line)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn should_pause(&self, frames: &[DebugFrame]) -> Option<&'static str> {
        let top = frames.last()?;
        let depth = frames.len();
        match self.step_mode {
            StepMode::Entry => Some("entry"),
            StepMode::StepIn => Some("step"),
            StepMode::StepOver { target_depth } => {
                if depth <= target_depth {
                    Some("step")
                } else if self.has_breakpoint_at(top.line) {
                    Some("breakpoint")
                } else {
                    None
                }
            }
            StepMode::StepOut { target_depth } => {
                if depth <= target_depth {
                    Some("step")
                } else if self.has_breakpoint_at(top.line) {
                    Some("breakpoint")
                } else {
                    None
                }
            }
            StepMode::Run => {
                if self.has_breakpoint_at(top.line) {
                    Some("breakpoint")
                } else {
                    None
                }
            }
        }
    }

    /// Blocks while paused at a breakpoint or step, handling DAP inspection requests
    /// until the client issues `continue`, `next`, `stepIn`, `stepOut`, or `disconnect`.
    fn pause_loop(
        &mut self,
        reason: &str,
        frames: &[DebugFrame],
        out_buf: &Rc<RefCell<Vec<u8>>>,
    ) -> DebugAction {
        if self.flush_program_output(out_buf).is_err() {
            self.disconnected = true;
            return DebugAction::Stop;
        }
        let stopped_body = Value::new_dict(vec![
            ("reason".to_string(), Value::String(reason.to_string())),
            ("threadId".to_string(), Value::Number(1.0)),
            ("allThreadsStopped".to_string(), Value::Bool(true)),
        ]);
        if self.send_event("stopped", Some(stopped_body)).is_err() {
            self.disconnected = true;
            return DebugAction::Stop;
        }

        loop {
            let raw = match read_dap_message(&mut self.reader) {
                Ok(Some(body)) => body,
                _ => {
                    self.disconnected = true;
                    return DebugAction::Stop;
                }
            };
            let Ok(msg) = json::parse(&raw) else {
                continue;
            };
            let req_seq = dict_get_usize(&msg, "seq").unwrap_or(0);
            let command = dict_get_string(&msg, "command").unwrap_or_default();
            let args = dict_get(&msg, "arguments").unwrap_or(Value::Null);

            match command.as_str() {
                "threads" => {
                    let body = Value::new_dict(vec![(
                        "threads".to_string(),
                        Value::new_list(vec![Value::new_dict(vec![
                            ("id".to_string(), Value::Number(1.0)),
                            ("name".to_string(), Value::String("main".to_string())),
                        ])]),
                    )]);
                    let _ = self.send_response(req_seq, &command, Some(body));
                }
                "stackTrace" => {
                    let source_obj = self.build_source_object();
                    // DAP stack frames are ordered innermost (top of stack) first.
                    let mut dap_frames = Vec::with_capacity(frames.len());
                    for (rev_idx, frame) in frames.iter().rev().enumerate() {
                        let frame_id = rev_idx + 1;
                        dap_frames.push(Value::new_dict(vec![
                            ("id".to_string(), Value::Number(frame_id as f64)),
                            ("name".to_string(), Value::String(frame.name.clone())),
                            ("source".to_string(), source_obj.clone()),
                            ("line".to_string(), Value::Number(frame.line as f64)),
                            ("column".to_string(), Value::Number(frame.column as f64)),
                        ]));
                    }
                    let total = dap_frames.len();
                    let body = Value::new_dict(vec![
                        ("stackFrames".to_string(), Value::new_list(dap_frames)),
                        ("totalFrames".to_string(), Value::Number(total as f64)),
                    ]);
                    let _ = self.send_response(req_seq, &command, Some(body));
                }
                "scopes" => {
                    let frame_id = dict_get_usize(&args, "frameId").unwrap_or(1).max(1);
                    let locals_ref = frame_id * 2;
                    let globals_ref = frame_id * 2 + 1;
                    let body = Value::new_dict(vec![(
                        "scopes".to_string(),
                        Value::new_list(vec![
                            Value::new_dict(vec![
                                ("name".to_string(), Value::String("Locals".to_string())),
                                (
                                    "variablesReference".to_string(),
                                    Value::Number(locals_ref as f64),
                                ),
                                ("expensive".to_string(), Value::Bool(false)),
                            ]),
                            Value::new_dict(vec![
                                ("name".to_string(), Value::String("Globals".to_string())),
                                (
                                    "variablesReference".to_string(),
                                    Value::Number(globals_ref as f64),
                                ),
                                ("expensive".to_string(), Value::Bool(false)),
                            ]),
                        ]),
                    )]);
                    let _ = self.send_response(req_seq, &command, Some(body));
                }
                "variables" => {
                    let var_ref = dict_get_usize(&args, "variablesReference").unwrap_or(0);
                    let frame_id = var_ref / 2;
                    let is_globals = (var_ref % 2) == 1;
                    let target_frame = frame_from_dap_id(frames, frame_id);
                    let vars = if let Some(frame) = target_frame {
                        let pairs = if is_globals {
                            frame.env.borrow().collect_global_bindings()
                        } else {
                            frame.env.borrow().collect_local_bindings()
                        };
                        pairs
                            .into_iter()
                            .map(|(name, val)| {
                                Value::new_dict(vec![
                                    ("name".to_string(), Value::String(name)),
                                    ("value".to_string(), Value::String(val.to_string())),
                                    (
                                        "type".to_string(),
                                        Value::String(val.type_name().to_string()),
                                    ),
                                    ("variablesReference".to_string(), Value::Number(0.0)),
                                ])
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let body =
                        Value::new_dict(vec![("variables".to_string(), Value::new_list(vars))]);
                    let _ = self.send_response(req_seq, &command, Some(body));
                }
                "evaluate" => {
                    let expr_src = dict_get_string(&args, "expression").unwrap_or_default();
                    let frame_id = dict_get_usize(&args, "frameId").unwrap_or(1);
                    if let Some(frame) = frame_from_dap_id(frames, frame_id) {
                        match Interpreter::<io::Stdout>::eval_expr_in_env(&expr_src, &frame.env) {
                            Ok(val) => {
                                let body = Value::new_dict(vec![
                                    ("result".to_string(), Value::String(val.to_string())),
                                    (
                                        "type".to_string(),
                                        Value::String(val.type_name().to_string()),
                                    ),
                                    ("variablesReference".to_string(), Value::Number(0.0)),
                                ]);
                                let _ = self.send_response(req_seq, &command, Some(body));
                            }
                            Err(err) => {
                                let _ = self.send_error_response(req_seq, &command, &err);
                            }
                        }
                    } else {
                        let _ = self.send_error_response(
                            req_seq,
                            &command,
                            "No active stack frame for evaluation.",
                        );
                    }
                }
                "setBreakpoints" => {
                    let _ = self.handle_set_breakpoints(req_seq, &args);
                }
                "continue" => {
                    self.step_mode = StepMode::Run;
                    let body = Value::new_dict(vec![(
                        "allThreadsContinued".to_string(),
                        Value::Bool(true),
                    )]);
                    let _ = self.send_response(req_seq, &command, Some(body));
                    return DebugAction::Continue;
                }
                "next" => {
                    self.step_mode = StepMode::StepOver {
                        target_depth: frames.len(),
                    };
                    let _ = self.send_response(req_seq, &command, None);
                    return DebugAction::Continue;
                }
                "stepIn" => {
                    self.step_mode = StepMode::StepIn;
                    let _ = self.send_response(req_seq, &command, None);
                    return DebugAction::Continue;
                }
                "stepOut" => {
                    self.step_mode = StepMode::StepOut {
                        target_depth: frames.len().saturating_sub(1),
                    };
                    let _ = self.send_response(req_seq, &command, None);
                    return DebugAction::Continue;
                }
                "terminate" | "disconnect" => {
                    self.disconnected = true;
                    let _ = self.send_response(req_seq, &command, None);
                    return DebugAction::Stop;
                }
                _ => {
                    let _ = self.send_response(req_seq, &command, None);
                }
            }
        }
    }

    fn build_source_object(&self) -> Value {
        let path_str = self
            .program_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let name = self
            .program_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("program.src")
            .to_string();
        Value::new_dict(vec![
            ("name".to_string(), Value::String(name)),
            ("path".to_string(), Value::String(path_str)),
        ])
    }
}

/// Serves a DAP session over `reader` and `writer`, returning `writer` upon disconnect or EOF.
pub fn serve_dap<R: BufRead + 'static, W: Write + 'static>(reader: R, writer: W) -> io::Result<W> {
    let transport = Rc::new(RefCell::new(DapTransport::new(reader, writer)));

    loop {
        let raw = {
            let mut t = transport.borrow_mut();
            if t.disconnected {
                break;
            }
            match read_dap_message(&mut t.reader)? {
                Some(body) => body,
                None => break,
            }
        };

        let Ok(msg) = json::parse(&raw) else {
            continue;
        };
        let req_seq = dict_get_usize(&msg, "seq").unwrap_or(0);
        let command = dict_get_string(&msg, "command").unwrap_or_default();
        let args = dict_get(&msg, "arguments").unwrap_or(Value::Null);

        match command.as_str() {
            "initialize" => {
                let mut t = transport.borrow_mut();
                let caps = Value::new_dict(vec![
                    (
                        "supportsConfigurationDoneRequest".to_string(),
                        Value::Bool(true),
                    ),
                    ("supportsEvaluateForHovers".to_string(), Value::Bool(true)),
                    ("supportsTerminateRequest".to_string(), Value::Bool(true)),
                    ("supportsRestartRequest".to_string(), Value::Bool(false)),
                ]);
                t.send_response(req_seq, &command, Some(caps))?;
                t.send_event("initialized", None)?;
            }
            "launch" => {
                let mut t = transport.borrow_mut();
                match dict_get_string(&args, "program") {
                    Some(prog) if !prog.trim().is_empty() => {
                        t.program_path = Some(PathBuf::from(prog));
                        t.stop_on_entry = dict_get_bool(&args, "stopOnEntry").unwrap_or(false);
                        t.send_response(req_seq, &command, None)?;
                    }
                    _ => {
                        t.send_error_response(
                            req_seq,
                            &command,
                            "Launch configuration requires a 'program' path to a .src file.",
                        )?;
                    }
                }
            }
            "setBreakpoints" => {
                let mut t = transport.borrow_mut();
                t.handle_set_breakpoints(req_seq, &args)?;
            }
            "setExceptionBreakpoints" => {
                let mut t = transport.borrow_mut();
                t.send_response(req_seq, &command, None)?;
            }
            "configurationDone" => {
                let program_path = {
                    let mut t = transport.borrow_mut();
                    t.send_response(req_seq, &command, None)?;
                    t.step_mode = if t.stop_on_entry {
                        StepMode::Entry
                    } else {
                        StepMode::Run
                    };
                    t.program_path.clone()
                };

                if let Some(path) = program_path {
                    run_debugged_program(&transport, &path)?;
                }
            }
            "threads" => {
                let mut t = transport.borrow_mut();
                let threads = if t.terminated {
                    Vec::new()
                } else {
                    vec![Value::new_dict(vec![
                        ("id".to_string(), Value::Number(1.0)),
                        ("name".to_string(), Value::String("main".to_string())),
                    ])]
                };
                let body = Value::new_dict(vec![("threads".to_string(), Value::new_list(threads))]);
                t.send_response(req_seq, &command, Some(body))?;
            }
            "terminate" | "disconnect" => {
                let mut t = transport.borrow_mut();
                t.disconnected = true;
                t.send_response(req_seq, &command, None)?;
                break;
            }
            _ => {
                let mut t = transport.borrow_mut();
                t.send_response(req_seq, &command, None)?;
            }
        }
    }

    let inner = match Rc::try_unwrap(transport) {
        Ok(cell) => cell.into_inner(),
        Err(_) => unreachable!("debug hook is dropped before serve_dap returns"),
    };
    Ok(inner.writer)
}

fn run_debugged_program<R: BufRead + 'static, W: Write + 'static>(
    transport: &Rc<RefCell<DapTransport<R, W>>>,
    path: &Path,
) -> io::Result<()> {
    let path_str = path.to_string_lossy().to_string();
    let (source, program) = match loader::load_file_with_imports(path) {
        Ok(loaded) => loaded,
        Err(err) => {
            let mut t = transport.borrow_mut();
            t.send_event(
                "output",
                Some(Value::new_dict(vec![
                    ("category".to_string(), Value::String("stderr".to_string())),
                    ("output".to_string(), Value::String(format!("{}\n", err))),
                ])),
            )?;
            t.terminated = true;
            t.send_event(
                "exited",
                Some(Value::new_dict(vec![(
                    "exitCode".to_string(),
                    Value::Number(1.0),
                )])),
            )?;
            t.send_event("terminated", None)?;
            return Ok(());
        }
    };

    let out_buf = Rc::new(RefCell::new(Vec::<u8>::new()));
    let mut interp = Interpreter::with_writer(SharedOutput {
        buf: Rc::clone(&out_buf),
    });

    let hook_transport = Rc::clone(transport);
    let hook_out = Rc::clone(&out_buf);
    interp.set_debug_hook(Some(Box::new(move |frames: &[DebugFrame]| {
        let mut t = hook_transport.borrow_mut();
        if t.disconnected {
            return DebugAction::Stop;
        }
        if let Some(reason) = t.should_pause(frames) {
            t.pause_loop(reason, frames, &hook_out)
        } else {
            DebugAction::Continue
        }
    })));

    let exec_result = interp.execute(&program);
    // Drop the hook before unwrapping `transport` at session end.
    interp.set_debug_hook(None);

    let mut t = transport.borrow_mut();
    let _ = t.flush_program_output(&out_buf);
    let exit_code = match exec_result {
        Ok(()) => 0,
        Err(err) => {
            let formatted = diagnostic::format_runtime_error(&source, Some(&path_str), &err);
            let _ = t.send_event(
                "output",
                Some(Value::new_dict(vec![
                    ("category".to_string(), Value::String("stderr".to_string())),
                    (
                        "output".to_string(),
                        Value::String(format!("{}\n", formatted)),
                    ),
                ])),
            );
            1
        }
    };
    t.terminated = true;
    if !t.disconnected {
        t.send_event(
            "exited",
            Some(Value::new_dict(vec![(
                "exitCode".to_string(),
                Value::Number(exit_code as f64),
            )])),
        )?;
        t.send_event("terminated", None)?;
    }
    Ok(())
}

fn frame_from_dap_id(frames: &[DebugFrame], frame_id: usize) -> Option<&DebugFrame> {
    if frame_id == 0 || frame_id > frames.len() {
        return None;
    }
    frames.get(frames.len() - frame_id)
}

fn normalize_path_key(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    if cfg!(windows) {
        normalized = normalized.to_ascii_lowercase();
    }
    normalized
}

fn read_dap_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((key, val)) = trimmed.split_once(':') {
            if key.eq_ignore_ascii_case("Content-Length") {
                if let Ok(len) = val.trim().parse::<usize>() {
                    content_length = Some(len);
                }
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

fn write_dap_message<W: Write>(writer: &mut W, payload: &Value) -> io::Result<()> {
    let body = json::stringify(payload).unwrap_or_else(|_| "{}".to_string());
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

fn dict_get(value: &Value, key: &str) -> Option<Value> {
    if let Value::Dict(map) = value {
        for (k, v) in map.borrow().iter() {
            if k == key {
                return Some(v.clone());
            }
        }
    }
    None
}

fn dict_get_string(value: &Value, key: &str) -> Option<String> {
    match dict_get(value, key) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

fn dict_get_bool(value: &Value, key: &str) -> Option<bool> {
    match dict_get(value, key) {
        Some(Value::Bool(b)) => Some(b),
        _ => None,
    }
}

fn dict_get_usize(value: &Value, key: &str) -> Option<usize> {
    match dict_get(value, key) {
        Some(Value::Number(n)) if n >= 0.0 => Some(n as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame_req(seq: usize, command: &str, args_json: Option<&str>) -> String {
        let body = match args_json {
            Some(args) => format!(
                r#"{{"seq":{},"type":"request","command":"{}","arguments":{}}}"#,
                seq, command, args
            ),
            None => format!(
                r#"{{"seq":{},"type":"request","command":"{}"}}"#,
                seq, command
            ),
        };
        format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
    }

    fn parse_all_dap_messages(bytes: &[u8]) -> Vec<Value> {
        let mut cursor = Cursor::new(bytes);
        let mut out = Vec::new();
        while let Ok(Some(body)) = read_dap_message(&mut cursor) {
            if let Ok(val) = json::parse(&body) {
                out.push(val);
            }
        }
        out
    }

    #[test]
    fn dap_session_hits_breakpoint_inspects_stack_variables_steps_and_completes() {
        let tmp_path = std::env::temp_dir().join("likha_dap_unit_test.src");
        let script = "\
fn add(a, b):
    let sum = a + b
    return sum

let x = 10
let y = add(x, 32)
print(y)
";
        std::fs::write(&tmp_path, script).unwrap();
        let path_json =
            json::stringify(&Value::String(tmp_path.to_string_lossy().to_string())).unwrap();

        let mut input = String::new();
        input.push_str(&frame_req(
            1,
            "initialize",
            Some(r#"{"adapterID":"likha"}"#),
        ));
        input.push_str(&frame_req(
            2,
            "launch",
            Some(&format!(
                r#"{{"program":{},"stopOnEntry":false}}"#,
                path_json
            )),
        ));
        // Break on line 3 (`return sum` inside `add`)
        input.push_str(&frame_req(
            3,
            "setBreakpoints",
            Some(&format!(
                r#"{{"source":{{"path":{}}},"breakpoints":[{{"line":3}}]}}"#,
                path_json
            )),
        ));
        input.push_str(&frame_req(4, "configurationDone", None));
        // While stopped on line 3: inspect stack, locals, evaluate expression, then continue
        input.push_str(&frame_req(5, "stackTrace", Some(r#"{"threadId":1}"#)));
        input.push_str(&frame_req(6, "scopes", Some(r#"{"frameId":1}"#)));
        input.push_str(&frame_req(
            7,
            "variables",
            Some(r#"{"variablesReference":2}"#),
        ));
        input.push_str(&frame_req(
            8,
            "evaluate",
            Some(r#"{"expression":"sum * 2","frameId":1}"#),
        ));
        input.push_str(&frame_req(9, "continue", Some(r#"{"threadId":1}"#)));
        input.push_str(&frame_req(10, "disconnect", None));

        let output_bytes = serve_dap(Cursor::new(input.into_bytes()), Vec::new()).unwrap();
        let _ = std::fs::remove_file(&tmp_path);

        let messages = parse_all_dap_messages(&output_bytes);
        let has_event = |name: &str| {
            messages.iter().any(|m| {
                dict_get_string(m, "type").as_deref() == Some("event")
                    && dict_get_string(m, "event").as_deref() == Some(name)
            })
        };
        assert!(has_event("initialized"));
        assert!(has_event("stopped"));
        assert!(has_event("terminated"));
        assert!(has_event("exited"));

        // Verify stackTrace captured `add` on line 3 and `<main>` beneath it
        let stack_resp = messages
            .iter()
            .find(|m| dict_get_string(m, "command").as_deref() == Some("stackTrace"))
            .expect("stackTrace response");
        let stack_text = json::stringify(stack_resp).unwrap();
        assert!(
            stack_text.contains("\"name\":\"add\""),
            "stack: {}",
            stack_text
        );
        assert!(
            stack_text.contains("\"name\":\"<main>\""),
            "stack: {}",
            stack_text
        );

        // Verify variables response included `sum = 42`
        let vars_resp = messages
            .iter()
            .find(|m| dict_get_string(m, "command").as_deref() == Some("variables"))
            .expect("variables response");
        let vars_text = json::stringify(vars_resp).unwrap();
        assert!(
            vars_text.contains("\"name\":\"sum\""),
            "vars: {}",
            vars_text
        );
        assert!(
            vars_text.contains("\"value\":\"42\""),
            "vars: {}",
            vars_text
        );

        // Verify evaluate response computed `sum * 2` -> `84`
        let eval_resp = messages
            .iter()
            .find(|m| dict_get_string(m, "command").as_deref() == Some("evaluate"))
            .expect("evaluate response");
        let eval_text = json::stringify(eval_resp).unwrap();
        assert!(
            eval_text.contains("\"result\":\"84\""),
            "eval: {}",
            eval_text
        );

        // Verify stdout output event captured `print(y)` -> `42`
        let stdout_seen = messages.iter().any(|m| {
            dict_get_string(m, "event").as_deref() == Some("output")
                && dict_get(m, "body")
                    .and_then(|b| dict_get_string(&b, "output"))
                    .map(|s| s.contains("42"))
                    .unwrap_or(false)
        });
        assert!(stdout_seen, "expected stdout output event containing 42");
    }
}
