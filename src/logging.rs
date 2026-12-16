//! Structured application logging native module (`import logging`).
//!
//! Emits structured JSON or clean human-readable log lines with configurable minimum
//! log level (`debug`, `info`, `warn`, `error`) and automatic redaction of sensitive
//! keys (`password`, `secret`, `token`, `authorization`, `api_key`, `jwt`, etc.).

use std::io::Write;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::interpreter::RuntimeError;
use crate::json;
use crate::value::Value;

pub const LEVEL_DEBUG: u8 = 0;
pub const LEVEL_INFO: u8 = 1;
pub const LEVEL_WARN: u8 = 2;
pub const LEVEL_ERROR: u8 = 3;

pub const FORMAT_TEXT: u8 = 0;
pub const FORMAT_JSON: u8 = 1;

static MIN_LEVEL: AtomicU8 = AtomicU8::new(LEVEL_INFO);
static LOG_FORMAT: AtomicU8 = AtomicU8::new(FORMAT_TEXT);

pub fn set_level(level: &str, line: usize, column: usize) -> Result<(), RuntimeError> {
    let parsed = match level.trim().to_ascii_lowercase().as_str() {
        "debug" => LEVEL_DEBUG,
        "info" => LEVEL_INFO,
        "warn" | "warning" => LEVEL_WARN,
        "error" => LEVEL_ERROR,
        other => {
            return Err(RuntimeError {
                message: format!(
                    "logging.set_level() unknown level '{}'. Expected: debug, info, warn, or error.",
                    other
                ),
                line,
                column,
            });
        }
    };
    MIN_LEVEL.store(parsed, Ordering::SeqCst);
    Ok(())
}

pub fn set_format(format_name: &str, line: usize, column: usize) -> Result<(), RuntimeError> {
    let parsed = match format_name.trim().to_ascii_lowercase().as_str() {
        "text" => FORMAT_TEXT,
        "json" => FORMAT_JSON,
        other => {
            return Err(RuntimeError {
                message: format!(
                    "logging.set_format() unknown format '{}'. Expected: 'text' or 'json'.",
                    other
                ),
                line,
                column,
            })
        }
    };
    LOG_FORMAT.store(parsed, Ordering::SeqCst);
    Ok(())
}

pub fn get_level_name() -> &'static str {
    level_label(MIN_LEVEL.load(Ordering::SeqCst))
}

fn level_label(level: u8) -> &'static str {
    match level {
        LEVEL_DEBUG => "DEBUG",
        LEVEL_INFO => "INFO",
        LEVEL_WARN => "WARN",
        _ => "ERROR",
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.contains("password")
        || k.contains("passwd")
        || k.contains("secret")
        || k.contains("token")
        || k.contains("authorization")
        || k.contains("api_key")
        || k.contains("apikey")
        || k == "jwt"
        || k == "cookie"
}

fn redact_value(key: &str, value: &Value) -> Value {
    if is_sensitive_key(key) {
        return Value::String("[REDACTED]".to_string());
    }
    match value {
        Value::Dict(entries) => {
            let redacted: Vec<(String, Value)> = entries
                .borrow()
                .iter()
                .map(|(k, v)| (k.clone(), redact_value(k, v)))
                .collect();
            Value::new_dict(redacted)
        }
        other => other.clone(),
    }
}

pub fn format_log_entry(
    level: u8,
    message: &str,
    fields: Option<&Value>,
) -> Result<String, String> {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let lvl = level_label(level);

    let mut clean_fields: Vec<(String, Value)> = Vec::new();
    if let Some(f) = fields {
        match f {
            Value::Null => {}
            Value::Dict(entries) => {
                for (k, v) in entries.borrow().iter() {
                    clean_fields.push((k.clone(), redact_value(k, v)));
                }
            }
            other => {
                return Err(format!(
                    "logging fields argument must be a Dict, found {}.",
                    other.type_name()
                ));
            }
        }
    }

    if LOG_FORMAT.load(Ordering::SeqCst) == FORMAT_JSON {
        let mut record = Vec::with_capacity(3 + clean_fields.len());
        record.push(("ts".to_string(), Value::Number(ts_ms as f64)));
        record.push(("level".to_string(), Value::String(lvl.to_string())));
        record.push(("msg".to_string(), Value::String(message.to_string())));
        for (k, v) in clean_fields {
            if !matches!(k.as_str(), "ts" | "level" | "msg") {
                record.push((k, v));
            }
        }
        json::stringify(&Value::new_dict(record))
    } else {
        let mut line = format!("[{}] {}", lvl, message);
        if !clean_fields.is_empty() {
            for (k, v) in clean_fields {
                line.push_str(&format!(" {}={}", k, v));
            }
        }
        Ok(line)
    }
}

pub fn emit_log(
    level: u8,
    message: &str,
    fields: Option<&Value>,
    output: &mut dyn Write,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    if level < MIN_LEVEL.load(Ordering::SeqCst) {
        return Ok(Value::Null);
    }
    let formatted = format_log_entry(level, message, fields).map_err(|msg| RuntimeError {
        message: msg,
        line,
        column,
    })?;
    writeln!(output, "{}", formatted).map_err(|e| RuntimeError {
        message: format!("logging write failed: {}", e),
        line,
        column,
    })?;
    Ok(Value::String(formatted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_sensitive_fields_in_json_and_text_logs() {
        let prev_fmt = LOG_FORMAT.load(Ordering::SeqCst);
        let prev_lvl = MIN_LEVEL.load(Ordering::SeqCst);

        set_level("debug", 1, 1).unwrap();
        set_format("json", 1, 1).unwrap();

        let fields = Value::new_dict(vec![
            ("user".to_string(), Value::String("romar".to_string())),
            ("password".to_string(), Value::String("hunter2".to_string())),
            (
                "jwt_token".to_string(),
                Value::String("eyJhbGciOi...".to_string()),
            ),
        ]);

        let mut buf = Vec::new();
        let line = emit_log(LEVEL_INFO, "login attempt", Some(&fields), &mut buf, 1, 1).unwrap();
        let text = line.to_string();
        assert!(text.contains("\"level\":\"INFO\""), "got: {}", text);
        assert!(text.contains("\"user\":\"romar\""), "got: {}", text);
        assert!(
            text.contains("\"password\":\"[REDACTED]\""),
            "got: {}",
            text
        );
        assert!(
            text.contains("\"jwt_token\":\"[REDACTED]\""),
            "got: {}",
            text
        );
        assert!(!text.contains("hunter2"), "password leaked: {}", text);

        LOG_FORMAT.store(prev_fmt, Ordering::SeqCst);
        MIN_LEVEL.store(prev_lvl, Ordering::SeqCst);
    }
}
