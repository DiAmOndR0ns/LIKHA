//! Built-in testing & assertion utilities native module (`import testing`).

use crate::interpreter::RuntimeError;
use crate::value::Value;

pub fn assert_true(
    cond: &Value,
    msg: Option<&str>,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    if cond.is_truthy() {
        Ok(Value::Null)
    } else {
        let detail = msg.unwrap_or("assertion failed (condition was falsy)");
        Err(RuntimeError {
            message: format!("AssertionError: {}", detail),
            line,
            column,
        })
    }
}

pub fn assert_eq(
    actual: &Value,
    expected: &Value,
    msg: Option<&str>,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    if actual == expected {
        Ok(Value::Null)
    } else {
        let prefix = msg
            .map(|m| format!("{}: ", m))
            .unwrap_or_default();
        Err(RuntimeError {
            message: format!(
                "AssertionError: {}expected {} ({}), got {} ({}).",
                prefix,
                expected,
                expected.type_name(),
                actual,
                actual.type_name()
            ),
            line,
            column,
        })
    }
}

pub fn assert_ne(
    actual: &Value,
    unexpected: &Value,
    msg: Option<&str>,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    if actual != unexpected {
        Ok(Value::Null)
    } else {
        let prefix = msg
            .map(|m| format!("{}: ", m))
            .unwrap_or_default();
        Err(RuntimeError {
            message: format!(
                "AssertionError: {}expected value not equal to {}.",
                prefix, unexpected
            ),
            line,
            column,
        })
    }
}

pub fn assert_contains(
    haystack: &Value,
    needle: &Value,
    msg: Option<&str>,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    let found = match haystack {
        Value::String(s) => match needle {
            Value::String(sub) => s.contains(sub.as_str()),
            other => {
                return Err(RuntimeError {
                    message: format!(
                        "testing.assert_contains() on String requires String needle, found {}.",
                        other.type_name()
                    ),
                    line,
                    column,
                })
            }
        },
        Value::List(items) => items.borrow().iter().any(|x| x == needle),
        Value::Tuple(items) => items.iter().any(|x| x == needle),
        Value::Dict(entries) => match needle {
            Value::String(key) => entries.borrow().iter().any(|(k, _)| k == key),
            other => {
                return Err(RuntimeError {
                    message: format!(
                        "testing.assert_contains() on Dict requires String key, found {}.",
                        other.type_name()
                    ),
                    line,
                    column,
                })
            }
        },
        other => {
            return Err(RuntimeError {
                message: format!(
                    "testing.assert_contains() expects String, List, Tuple, or Dict, found {}.",
                    other.type_name()
                ),
                line,
                column,
            })
        }
    };

    if found {
        Ok(Value::Null)
    } else {
        let prefix = msg
            .map(|m| format!("{}: ", m))
            .unwrap_or_default();
        Err(RuntimeError {
            message: format!(
                "AssertionError: {}expected {} to contain {}.",
                prefix, haystack, needle
            ),
            line,
            column,
        })
    }
}

pub fn fail(msg: &str, line: usize, column: usize) -> Result<Value, RuntimeError> {
    Err(RuntimeError {
        message: format!("AssertionError: {}", msg),
        line,
        column,
    })
}
