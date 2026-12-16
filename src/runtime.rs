use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::ast::{BinaryOp, UnaryOp};
use crate::collections_mod;
use crate::crypto;
use crate::database::DatabaseHandle;
use crate::datetime;
use crate::diagnostic::suggest_similar;
use crate::http::{self, HttpServerHandle};
use crate::interpreter::RuntimeError;
use crate::json;
use crate::logging;
use crate::path_mod;
use crate::testing_mod;
use crate::value::{Builtin, ClassValue, Value};

const MAX_RANGE_LEN: usize = 1_000_000;

/// Shared maximum nested user-call depth enforced identically by both the
/// Tree-Walk Interpreter and the Stack Bytecode VM (safe even on Windows debug stacks).
pub const MAX_CALL_DEPTH: usize = 64;

static SCRIPT_ARGS: OnceLock<Mutex<Option<Vec<String>>>> = OnceLock::new();

/// Sets explicit script arguments returned by Likha's `args()` built-in.
/// When not set (e.g. standalone native executables), `args()` falls back to `std::env::args().skip(1)`.
pub fn set_script_args(args: Vec<String>) {
    let cell = SCRIPT_ARGS.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        *guard = Some(args);
    }
}

fn current_script_args() -> Vec<String> {
    if let Some(custom) = SCRIPT_ARGS
        .get()
        .and_then(|cell| cell.lock().ok())
        .and_then(|guard| guard.clone())
    {
        return custom;
    }
    std::env::args().skip(1).collect()
}

pub fn eval_unary(
    op: UnaryOp,
    val: Value,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    match op {
        UnaryOp::Negate => match val {
            Value::Number(n) => Ok(Value::Number(-n)),
            other => Err(RuntimeError {
                message: format!("Unary '-' requires a Number, found {}.", other.type_name()),
                line,
                column,
            }),
        },
        UnaryOp::Not => Ok(Value::Bool(!val.is_truthy())),
    }
}

pub fn eval_binary(
    op: BinaryOp,
    left: Value,
    right: Value,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    match op {
        BinaryOp::Add => match (left, right) {
            (Value::Number(a), Value::Number(b)) => Ok(Value::Number(a + b)),
            (Value::String(mut a), Value::String(b)) => {
                a.push_str(&b);
                Ok(Value::String(a))
            }
            (Value::List(a), Value::List(b)) => {
                let a_ref = a.borrow();
                let b_ref = b.borrow();
                let mut combined = Vec::with_capacity(a_ref.len() + b_ref.len());
                combined.extend(a_ref.iter().cloned());
                combined.extend(b_ref.iter().cloned());
                Ok(Value::new_list(combined))
            }
            (Value::Tuple(a), Value::Tuple(b)) => {
                let mut combined = Vec::with_capacity(a.len() + b.len());
                combined.extend(a.iter().cloned());
                combined.extend(b.iter().cloned());
                Ok(Value::new_tuple(combined))
            }
            (l, r) => Err(RuntimeError {
                message: format!("Cannot add {} and {}.", l.type_name(), r.type_name()),
                line,
                column,
            }),
        },
        BinaryOp::Sub => match (left, right) {
            (Value::Number(a), Value::Number(b)) => Ok(Value::Number(a - b)),
            (l, r) => Err(RuntimeError {
                message: format!("Cannot subtract {} and {}.", l.type_name(), r.type_name()),
                line,
                column,
            }),
        },
        BinaryOp::Mul => match (left, right) {
            (Value::Number(a), Value::Number(b)) => Ok(Value::Number(a * b)),
            (l, r) => Err(RuntimeError {
                message: format!("Cannot multiply {} and {}.", l.type_name(), r.type_name()),
                line,
                column,
            }),
        },
        BinaryOp::Div => match (left, right) {
            (Value::Number(_), Value::Number(0.0)) => Err(RuntimeError {
                message: "Division by zero.".to_string(),
                line,
                column,
            }),
            (Value::Number(a), Value::Number(b)) => Ok(Value::Number(a / b)),
            (l, r) => Err(RuntimeError {
                message: format!("Cannot divide {} by {}.", l.type_name(), r.type_name()),
                line,
                column,
            }),
        },
        BinaryOp::Mod => match (left, right) {
            (Value::Number(_), Value::Number(0.0)) => Err(RuntimeError {
                message: "Modulo by zero.".to_string(),
                line,
                column,
            }),
            (Value::Number(a), Value::Number(b)) => Ok(Value::Number(a % b)),
            (l, r) => Err(RuntimeError {
                message: format!(
                    "Cannot compute modulo of {} and {}.",
                    l.type_name(),
                    r.type_name()
                ),
                line,
                column,
            }),
        },
        BinaryOp::EqualEqual => Ok(Value::Bool(left == right)),
        BinaryOp::BangEqual => Ok(Value::Bool(left != right)),
        BinaryOp::Less => eval_order(left, right, line, column, |a, b| a < b, |a, b| a < b),
        BinaryOp::LessEqual => eval_order(left, right, line, column, |a, b| a <= b, |a, b| a <= b),
        BinaryOp::Greater => eval_order(left, right, line, column, |a, b| a > b, |a, b| a > b),
        BinaryOp::GreaterEqual => {
            eval_order(left, right, line, column, |a, b| a >= b, |a, b| a >= b)
        }
        BinaryOp::In => match right {
            Value::List(items) => Ok(Value::Bool(items.borrow().iter().any(|x| x == &left))),
            Value::Tuple(items) => Ok(Value::Bool(items.iter().any(|x| x == &left))),
            Value::String(haystack) => match left {
                Value::String(needle) => Ok(Value::Bool(haystack.contains(&needle))),
                other => Err(RuntimeError {
                    message: format!(
                        "Left operand of 'in' for String must be a String, found {}.",
                        other.type_name()
                    ),
                    line,
                    column,
                }),
            },
            Value::Dict(entries) => match left {
                Value::String(key) => {
                    Ok(Value::Bool(entries.borrow().iter().any(|(k, _)| k == &key)))
                }
                _ => Ok(Value::Bool(false)),
            },
            other => Err(RuntimeError {
                message: format!("Cannot check membership in {}.", other.type_name()),
                line,
                column,
            }),
        },
    }
}

fn eval_order<FN, FS>(
    left: Value,
    right: Value,
    line: usize,
    column: usize,
    num_cmp: FN,
    str_cmp: FS,
) -> Result<Value, RuntimeError>
where
    FN: FnOnce(f64, f64) -> bool,
    FS: FnOnce(&str, &str) -> bool,
{
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => Ok(Value::Bool(num_cmp(a, b))),
        (Value::String(a), Value::String(b)) => Ok(Value::Bool(str_cmp(&a, &b))),
        (l, r) => Err(RuntimeError {
            message: format!("Cannot compare {} and {}.", l.type_name(), r.type_name()),
            line,
            column,
        }),
    }
}

pub fn resolve_index(
    len: usize,
    index_val: &Value,
    line: usize,
    column: usize,
) -> Result<usize, RuntimeError> {
    let raw = match index_val {
        Value::Number(n) if n.is_finite() && n.fract() == 0.0 => *n as i64,
        Value::Number(_) => {
            return Err(RuntimeError {
                message: "Index must be an integer.".to_string(),
                line,
                column,
            })
        }
        other => {
            return Err(RuntimeError {
                message: format!("Index must be a Number, found {}.", other.type_name()),
                line,
                column,
            })
        }
    };

    let len_i64 = len as i64;
    let normalized = if raw < 0 { len_i64 + raw } else { raw };
    if normalized < 0 || normalized >= len_i64 {
        return Err(RuntimeError {
            message: format!("Index {} out of bounds for length {}.", raw, len),
            line,
            column,
        });
    }
    Ok(normalized as usize)
}

pub fn get_index(
    target: Value,
    index: Value,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    match target {
        Value::List(items) => {
            let borrowed = items.borrow();
            let idx = resolve_index(borrowed.len(), &index, line, column)?;
            Ok(borrowed[idx].clone())
        }
        Value::Tuple(items) => {
            let idx = resolve_index(items.len(), &index, line, column)?;
            Ok(items[idx].clone())
        }
        Value::String(s) => {
            let chars: Vec<char> = s.chars().collect();
            let idx = resolve_index(chars.len(), &index, line, column)?;
            Ok(Value::String(chars[idx].to_string()))
        }
        Value::Dict(entries) => {
            let key = match index {
                Value::String(k) => k,
                other => {
                    return Err(RuntimeError {
                        message: format!(
                            "Dictionary keys must be Strings, found {}.",
                            other.type_name()
                        ),
                        line,
                        column,
                    })
                }
            };
            entries
                .borrow()
                .iter()
                .find(|(k, _)| k == &key)
                .map(|(_, v)| v.clone())
                .ok_or_else(|| RuntimeError {
                    message: format!("Key '{}' not found.", key),
                    line,
                    column,
                })
        }
        other => Err(RuntimeError {
            message: format!("Cannot index into value of type {}.", other.type_name()),
            line,
            column,
        }),
    }
}

pub fn set_index(
    target: Value,
    index: Value,
    new_val: Value,
    line: usize,
    column: usize,
) -> Result<(), RuntimeError> {
    match target {
        Value::List(items) => {
            let len = items.borrow().len();
            let idx = resolve_index(len, &index, line, column)?;
            items.borrow_mut()[idx] = new_val;
            Ok(())
        }
        Value::Dict(entries) => {
            let key = match index {
                Value::String(k) => k,
                other => {
                    return Err(RuntimeError {
                        message: format!(
                            "Dictionary keys must be Strings, found {}.",
                            other.type_name()
                        ),
                        line,
                        column,
                    })
                }
            };
            let mut map = entries.borrow_mut();
            if let Some((_, existing)) = map.iter_mut().find(|(k, _)| k == &key) {
                *existing = new_val;
            } else {
                map.push((key, new_val));
            }
            Ok(())
        }
        other => Err(RuntimeError {
            message: format!(
                "Cannot assign by index on value of type {}.",
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

pub fn get_property(
    object: Value,
    name: &str,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    match object {
        Value::Instance(inst) => {
            if let Some(val) = inst.fields.borrow().get(name) {
                return Ok(val.clone());
            }
            if let Some(method) = inst.class.find_method(name) {
                return Ok(Value::new_bound_method(
                    Rc::clone(&inst),
                    method,
                    name.to_string(),
                ));
            }
            let mut candidates: Vec<String> = inst.fields.borrow().keys().cloned().collect();
            let mut cur_cls = Some(Rc::clone(&inst.class));
            while let Some(cls) = cur_cls {
                candidates.extend(cls.methods.keys().cloned());
                cur_cls = cls.superclass.clone();
            }
            let hint = suggest_similar(name, candidates.iter().map(String::as_str))
                .map(|s| format!(" Did you mean '{}'?", s))
                .unwrap_or_default();
            Err(RuntimeError {
                message: format!(
                    "Instance of '{}' has no property '{}'.{}",
                    inst.class.name, name, hint
                ),
                line,
                column,
            })
        }
        Value::Module(module) => module.exports.get(name).cloned().ok_or_else(|| {
            let hint = suggest_similar(name, module.exports.keys().map(String::as_str))
                .map(|s| format!(" Did you mean '{}'?", s))
                .unwrap_or_default();
            RuntimeError {
                message: format!("Module '{}' has no member '{}'.{}", module.name, name, hint),
                line,
                column,
            }
        }),
        Value::Database(db) => match name {
            "path" => Ok(Value::String(db.path.clone())),
            "execute" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbExecute,
                "db.execute",
            )),
            "query" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbQuery,
                "db.query",
            )),
            "query_one" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbQueryOne,
                "db.query_one",
            )),
            "begin" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbBegin,
                "db.begin",
            )),
            "commit" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbCommit,
                "db.commit",
            )),
            "rollback" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbRollback,
                "db.rollback",
            )),
            "close" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbClose,
                "db.close",
            )),
            "is_open" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbIsOpen,
                "db.is_open",
            )),
            "last_insert_id" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbLastInsertId,
                "db.last_insert_id",
            )),
            "migrate" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbMigrate,
                "db.migrate",
            )),
            "set_busy_timeout" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbSetBusyTimeout,
                "db.set_busy_timeout",
            )),
            "checkpoint" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbCheckpoint,
                "db.checkpoint",
            )),
            "scalar" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbScalar,
                "db.scalar",
            )),
            "tables" => Ok(Value::new_native_bound_method(
                Value::Database(db),
                Builtin::DbTables,
                "db.tables",
            )),
            _ => {
                let hint = suggest_similar(
                    name,
                    [
                        "path",
                        "execute",
                        "query",
                        "query_one",
                        "scalar",
                        "tables",
                        "migrate",
                        "begin",
                        "commit",
                        "rollback",
                        "close",
                        "is_open",
                        "last_insert_id",
                        "set_busy_timeout",
                        "checkpoint",
                    ],
                )
                .map(|s| format!(" Did you mean '{}'?", s))
                .unwrap_or_default();
                Err(RuntimeError {
                    message: format!("Database connection has no property '{}'.{}", name, hint),
                    line,
                    column,
                })
            }
        },
        Value::HttpServer(server) => match name {
            "get" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerGet,
                "server.get",
            )),
            "post" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerPost,
                "server.post",
            )),
            "put" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerPut,
                "server.put",
            )),
            "patch" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerPatch,
                "server.patch",
            )),
            "delete" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerDelete,
                "server.delete",
            )),
            "route" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerRoute,
                "server.route",
            )),
            "use" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerUse,
                "server.use",
            )),
            "after" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerAfter,
                "server.after",
            )),
            "not_found" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerNotFound,
                "server.not_found",
            )),
            "enable_cors" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerEnableCors,
                "server.enable_cors",
            )),
            "routes" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerRoutes,
                "server.routes",
            )),
            "start" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerStart,
                "server.start",
            )),
            "set_max_body_size" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerSetMaxBodySize,
                "server.set_max_body_size",
            )),
            "set_timeout" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerSetTimeout,
                "server.set_timeout",
            )),
            "set_max_concurrent" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerSetMaxConcurrent,
                "server.set_max_concurrent",
            )),
            "enable_security_headers" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerEnableSecurityHeaders,
                "server.enable_security_headers",
            )),
            "stop" => Ok(Value::new_native_bound_method(
                Value::HttpServer(server),
                Builtin::HttpServerStop,
                "server.stop",
            )),
            _ => {
                let hint = suggest_similar(
                    name,
                    [
                        "get",
                        "post",
                        "put",
                        "patch",
                        "delete",
                        "route",
                        "use",
                        "after",
                        "not_found",
                        "enable_cors",
                        "enable_security_headers",
                        "set_max_body_size",
                        "set_timeout",
                        "set_max_concurrent",
                        "routes",
                        "start",
                        "stop",
                    ],
                )
                .map(|s| format!(" Did you mean '{}'?", s))
                .unwrap_or_default();
                Err(RuntimeError {
                    message: format!("HttpServer has no property '{}'.{}", name, hint),
                    line,
                    column,
                })
            }
        },
        other => Err(RuntimeError {
            message: format!(
                "Cannot access property '{}' on value of type {}.",
                name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

pub fn set_property(
    object: Value,
    name: &str,
    value: Value,
    line: usize,
    column: usize,
) -> Result<(), RuntimeError> {
    match object {
        Value::Instance(inst) => {
            let mut fields = inst.fields.borrow_mut();
            if let Some(existing) = fields.get_mut(name) {
                *existing = value;
            } else {
                fields.insert(name.to_string(), value);
            }
            Ok(())
        }
        Value::Module(module) => Err(RuntimeError {
            message: format!(
                "Cannot assign property '{}' directly on immutable module '{}'.",
                name, module.name
            ),
            line,
            column,
        }),
        Value::Database(_) => Err(RuntimeError {
            message: format!("Cannot assign property '{}' on Database connection.", name),
            line,
            column,
        }),
        Value::HttpServer(_) => Err(RuntimeError {
            message: format!("Cannot assign property '{}' on HttpServer.", name),
            line,
            column,
        }),
        other => Err(RuntimeError {
            message: format!(
                "Cannot set property '{}' on value of type {}.",
                name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

pub fn get_super_method(
    receiver: Value,
    superclass: Value,
    method_name: &str,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    let inst = match receiver {
        Value::Instance(inst) => inst,
        other => {
            return Err(RuntimeError {
                message: format!(
                    "'super' requires an Instance receiver ('self'), found {}.",
                    other.type_name()
                ),
                line,
                column,
            })
        }
    };
    let parent: Rc<ClassValue> = match superclass {
        Value::Class(cls) => cls,
        other => {
            return Err(RuntimeError {
                message: format!("Superclass must be a Class, found {}.", other.type_name()),
                line,
                column,
            })
        }
    };
    match parent.find_method(method_name) {
        Some(method) => Ok(Value::new_bound_method(
            inst,
            method,
            method_name.to_string(),
        )),
        None => Err(RuntimeError {
            message: format!(
                "Superclass '{}' has no method '{}'.",
                parent.name, method_name
            ),
            line,
            column,
        }),
    }
}

pub fn make_iterable_items(
    value: Value,
    line: usize,
    column: usize,
) -> Result<Vec<Value>, RuntimeError> {
    match value {
        Value::List(items) => Ok(items.borrow().clone()),
        Value::Tuple(items) => Ok(items.as_ref().clone()),
        Value::String(s) => Ok(s.chars().map(|c| Value::String(c.to_string())).collect()),
        Value::Dict(entries) => Ok(entries
            .borrow()
            .iter()
            .map(|(k, _)| Value::String(k.clone()))
            .collect()),
        other => Err(RuntimeError {
            message: format!("Cannot iterate over value of type {}.", other.type_name()),
            line,
            column,
        }),
    }
}

pub fn unpack_sequence(
    value: Value,
    expected_len: usize,
    line: usize,
    column: usize,
) -> Result<Vec<Value>, RuntimeError> {
    let (kind, items) = match value {
        Value::Tuple(items) => ("Tuple", items.as_ref().clone()),
        Value::List(items) => ("List", items.borrow().clone()),
        other => {
            return Err(RuntimeError {
                message: format!("Cannot unpack value of type {}.", other.type_name()),
                line,
                column,
            })
        }
    };
    if items.len() != expected_len {
        return Err(RuntimeError {
            message: format!(
                "Cannot unpack {} of length {} into {} variable(s).",
                kind,
                items.len(),
                expected_len
            ),
            line,
            column,
        });
    }
    Ok(items)
}

pub fn call_builtin<W: Write>(
    builtin: Builtin,
    args: Vec<Value>,
    input: &mut dyn BufRead,
    output: &mut W,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    let err = |message: String| RuntimeError {
        message,
        line,
        column,
    };

    match builtin {
        Builtin::Len => {
            if args.len() != 1 {
                return Err(err(format!(
                    "len() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(s) => Ok(Value::Number(s.chars().count() as f64)),
                Value::List(items) => Ok(Value::Number(items.borrow().len() as f64)),
                Value::Tuple(items) => Ok(Value::Number(items.len() as f64)),
                Value::Dict(entries) => Ok(Value::Number(entries.borrow().len() as f64)),
                other => Err(err(format!(
                    "len() does not support type {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Str => {
            if args.len() != 1 {
                return Err(err(format!(
                    "str() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            Ok(Value::String(args[0].to_string()))
        }
        Builtin::Num => {
            if args.len() != 1 {
                return Err(err(format!(
                    "num() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::Number(n) => Ok(Value::Number(*n)),
                Value::Bool(b) => Ok(Value::Number(if *b { 1.0 } else { 0.0 })),
                Value::String(s) => s
                    .trim()
                    .parse::<f64>()
                    .map(Value::Number)
                    .map_err(|_| err(format!("Cannot convert '{}' to Number.", s))),
                other => Err(err(format!(
                    "Cannot convert {} to Number.",
                    other.type_name()
                ))),
            }
        }
        Builtin::TypeOf => {
            if args.len() != 1 {
                return Err(err(format!(
                    "type_of() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            Ok(Value::String(args[0].type_name().to_string()))
        }
        Builtin::Range => {
            let (start, end, step) = match args.len() {
                1 => (0i64, expect_int(&args[0], "range", line, column)?, 1i64),
                2 => (
                    expect_int(&args[0], "range", line, column)?,
                    expect_int(&args[1], "range", line, column)?,
                    1i64,
                ),
                3 => (
                    expect_int(&args[0], "range", line, column)?,
                    expect_int(&args[1], "range", line, column)?,
                    expect_int(&args[2], "range", line, column)?,
                ),
                n => return Err(err(format!("range() expects 1 to 3 arguments, got {}.", n))),
            };

            if step == 0 {
                return Err(err("range() step cannot be 0.".to_string()));
            }

            let mut result = Vec::new();
            let mut current = start;
            while (step > 0 && current < end) || (step < 0 && current > end) {
                if result.len() >= MAX_RANGE_LEN {
                    return Err(err(format!(
                        "range() exceeded maximum size ({}).",
                        MAX_RANGE_LEN
                    )));
                }
                result.push(Value::Number(current as f64));
                current += step;
            }
            Ok(Value::new_list(result))
        }
        Builtin::Push => {
            if args.len() != 2 {
                return Err(err(format!(
                    "push() expects 2 arguments, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::List(items) => {
                    items.borrow_mut().push(args[1].clone());
                    Ok(Value::Null)
                }
                other => Err(err(format!(
                    "push() expects a List as its first argument, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Pop => {
            if args.len() != 1 {
                return Err(err(format!(
                    "pop() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::List(items) => items
                    .borrow_mut()
                    .pop()
                    .ok_or_else(|| err("Cannot pop from an empty list.".to_string())),
                other => Err(err(format!(
                    "pop() expects a List, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Input => {
            if args.len() > 1 {
                return Err(err(format!(
                    "input() expects 0 or 1 arguments, got {}.",
                    args.len()
                )));
            }
            if let Some(prompt) = args.first() {
                write!(output, "{}", prompt)
                    .and_then(|_| output.flush())
                    .map_err(|e| err(format!("Failed to write prompt: {}", e)))?;
            }
            let mut line_buf = String::new();
            input
                .read_line(&mut line_buf)
                .map_err(|e| err(format!("Failed to read input: {}", e)))?;
            let cleaned = line_buf.trim_end_matches(&['\r', '\n'][..]).to_string();
            Ok(Value::String(cleaned))
        }
        Builtin::Keys => {
            if args.len() != 1 {
                return Err(err(format!(
                    "keys() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::Dict(entries) => {
                    let ks = entries
                        .borrow()
                        .iter()
                        .map(|(k, _)| Value::String(k.clone()))
                        .collect();
                    Ok(Value::new_list(ks))
                }
                other => Err(err(format!(
                    "keys() expects a Dict, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Values => {
            if args.len() != 1 {
                return Err(err(format!(
                    "values() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::Dict(entries) => {
                    let vs = entries.borrow().iter().map(|(_, v)| v.clone()).collect();
                    Ok(Value::new_list(vs))
                }
                other => Err(err(format!(
                    "values() expects a Dict, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Remove => {
            if args.len() != 2 {
                return Err(err(format!(
                    "remove() expects 2 arguments, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::Dict(entries) => {
                    let key = match &args[1] {
                        Value::String(k) => k,
                        other => {
                            return Err(err(format!(
                                "remove() on Dict expects a String key, found {}.",
                                other.type_name()
                            )))
                        }
                    };
                    let mut map = entries.borrow_mut();
                    if let Some(pos) = map.iter().position(|(k, _)| k == key) {
                        let (_, removed) = map.remove(pos);
                        Ok(removed)
                    } else {
                        Err(err(format!("Key '{}' not found.", key)))
                    }
                }
                Value::List(items) => {
                    let len = items.borrow().len();
                    let idx = resolve_index(len, &args[1], line, column)?;
                    Ok(items.borrow_mut().remove(idx))
                }
                other => Err(err(format!(
                    "remove() expects a List or Dict, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Split => {
            if args.len() != 2 {
                return Err(err(format!(
                    "split() expects 2 arguments, got {}.",
                    args.len()
                )));
            }
            match (&args[0], &args[1]) {
                (Value::String(s), Value::String(sep)) => {
                    let parts: Vec<Value> = if sep.is_empty() {
                        s.chars().map(|c| Value::String(c.to_string())).collect()
                    } else {
                        s.split(sep.as_str())
                            .map(|p| Value::String(p.to_string()))
                            .collect()
                    };
                    Ok(Value::new_list(parts))
                }
                (l, r) => Err(err(format!(
                    "split() expects (String, String), found ({}, {}).",
                    l.type_name(),
                    r.type_name()
                ))),
            }
        }
        Builtin::Join => {
            if args.len() != 2 {
                return Err(err(format!(
                    "join() expects 2 arguments, got {}.",
                    args.len()
                )));
            }
            match (&args[0], &args[1]) {
                (Value::List(items), Value::String(sep)) => {
                    let parts: Vec<String> = items.borrow().iter().map(Value::to_string).collect();
                    Ok(Value::String(parts.join(sep)))
                }
                (Value::Tuple(items), Value::String(sep)) => {
                    let parts: Vec<String> = items.iter().map(Value::to_string).collect();
                    Ok(Value::String(parts.join(sep)))
                }
                (l, r) => Err(err(format!(
                    "join() expects (List|Tuple, String), found ({}, {}).",
                    l.type_name(),
                    r.type_name()
                ))),
            }
        }
        Builtin::Abs => {
            if args.len() != 1 {
                return Err(err(format!(
                    "abs() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::Number(n) => Ok(Value::Number(n.abs())),
                other => Err(err(format!(
                    "abs() expects a Number, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Min => eval_extremum("min", &args, true, line, column),
        Builtin::Max => eval_extremum("max", &args, false, line, column),
        Builtin::ReadFile => {
            if args.len() != 1 {
                return Err(err(format!(
                    "read_file() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(path) => fs::read_to_string(path)
                    .map(Value::String)
                    .map_err(|e| err(format!("Could not read file '{}': {}", path, e))),
                other => Err(err(format!(
                    "read_file() expects a String path, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::WriteFile => {
            if args.len() != 2 {
                return Err(err(format!(
                    "write_file() expects 2 arguments, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(path) => {
                    let content = args[1].to_string();
                    fs::write(path, content)
                        .map(|_| Value::Null)
                        .map_err(|e| err(format!("Could not write file '{}': {}", path, e)))
                }
                other => Err(err(format!(
                    "write_file() expects a String path, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::FileExists => {
            if args.len() != 1 {
                return Err(err(format!(
                    "file_exists() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(path) => Ok(Value::Bool(Path::new(path).exists())),
                other => Err(err(format!(
                    "file_exists() expects a String path, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Args => {
            if !args.is_empty() {
                return Err(err(format!(
                    "args() expects 0 arguments, got {}.",
                    args.len()
                )));
            }
            let cli_args: Vec<Value> = current_script_args()
                .into_iter()
                .map(Value::String)
                .collect();
            Ok(Value::new_list(cli_args))
        }
        Builtin::EnvGet => {
            if args.len() != 1 {
                return Err(err(format!(
                    "env_get() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(name) => match std::env::var(name) {
                    Ok(val) => Ok(Value::String(val)),
                    Err(_) => Ok(Value::Null),
                },
                other => Err(err(format!(
                    "env_get() expects a String variable name, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Slice => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err(format!(
                    "slice() expects 2 or 3 arguments, got {}.",
                    args.len()
                )));
            }
            let start_raw = expect_int(&args[1], "slice", line, column)?;
            match &args[0] {
                Value::List(items) => {
                    let borrowed = items.borrow();
                    let len = borrowed.len();
                    let end_raw = if args.len() == 3 {
                        expect_int(&args[2], "slice", line, column)?
                    } else {
                        len as i64
                    };
                    let (start, end) = clamp_slice_bounds(len, start_raw, end_raw);
                    Ok(Value::new_list(borrowed[start..end].to_vec()))
                }
                Value::Tuple(items) => {
                    let len = items.len();
                    let end_raw = if args.len() == 3 {
                        expect_int(&args[2], "slice", line, column)?
                    } else {
                        len as i64
                    };
                    let (start, end) = clamp_slice_bounds(len, start_raw, end_raw);
                    Ok(Value::new_tuple(items[start..end].to_vec()))
                }
                Value::String(s) => {
                    let chars: Vec<char> = s.chars().collect();
                    let len = chars.len();
                    let end_raw = if args.len() == 3 {
                        expect_int(&args[2], "slice", line, column)?
                    } else {
                        len as i64
                    };
                    let (start, end) = clamp_slice_bounds(len, start_raw, end_raw);
                    let sliced: String = chars[start..end].iter().collect();
                    Ok(Value::String(sliced))
                }
                other => Err(err(format!(
                    "slice() expects a List or String, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Trim => {
            if args.len() != 1 {
                return Err(err(format!(
                    "trim() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(s) => Ok(Value::String(s.trim().to_string())),
                other => Err(err(format!(
                    "trim() expects a String, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Upper => {
            if args.len() != 1 {
                return Err(err(format!(
                    "upper() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(s) => Ok(Value::String(s.to_uppercase())),
                other => Err(err(format!(
                    "upper() expects a String, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Lower => {
            if args.len() != 1 {
                return Err(err(format!(
                    "lower() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(s) => Ok(Value::String(s.to_lowercase())),
                other => Err(err(format!(
                    "lower() expects a String, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Replace => {
            if args.len() != 3 {
                return Err(err(format!(
                    "replace() expects 3 arguments, got {}.",
                    args.len()
                )));
            }
            match (&args[0], &args[1], &args[2]) {
                (Value::String(s), Value::String(from), Value::String(to)) => {
                    Ok(Value::String(s.replace(from.as_str(), to.as_str())))
                }
                (a, b, c) => Err(err(format!(
                    "replace() expects (String, String, String), found ({}, {}, {}).",
                    a.type_name(),
                    b.type_name(),
                    c.type_name()
                ))),
            }
        }
        Builtin::IsInstance => {
            if args.len() != 2 {
                return Err(err(format!(
                    "is_instance() expects 2 arguments, got {}.",
                    args.len()
                )));
            }
            let target_cls = match &args[1] {
                Value::Class(cls) => cls,
                other => {
                    return Err(err(format!(
                        "is_instance() expects a Class as second argument, found {}.",
                        other.type_name()
                    )))
                }
            };
            match &args[0] {
                Value::Instance(inst) => Ok(Value::Bool(inst.class.is_subclass_of(target_cls))),
                _ => Ok(Value::Bool(false)),
            }
        }
        Builtin::Items => {
            if args.len() != 1 {
                return Err(err(format!(
                    "items() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::Dict(entries) => {
                    let pairs: Vec<Value> = entries
                        .borrow()
                        .iter()
                        .map(|(k, v)| Value::new_tuple(vec![Value::String(k.clone()), v.clone()]))
                        .collect();
                    Ok(Value::new_list(pairs))
                }
                other => Err(err(format!(
                    "items() expects a Dict, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Enumerate => {
            if args.len() != 1 {
                return Err(err(format!(
                    "enumerate() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let elems = make_iterable_items(args[0].clone(), line, column)?;
            let pairs: Vec<Value> = elems
                .into_iter()
                .enumerate()
                .map(|(i, v)| Value::new_tuple(vec![Value::Number(i as f64), v]))
                .collect();
            Ok(Value::new_list(pairs))
        }
        Builtin::Tuple => {
            if args.len() != 1 {
                return Err(err(format!(
                    "tuple() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let elems = make_iterable_items(args[0].clone(), line, column)?;
            Ok(Value::new_tuple(elems))
        }
        Builtin::List => {
            if args.len() != 1 {
                return Err(err(format!(
                    "list() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let elems = make_iterable_items(args[0].clone(), line, column)?;
            Ok(Value::new_list(elems))
        }
        Builtin::JsonParse => {
            if args.len() != 1 {
                return Err(err(format!(
                    "json_parse() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(text) => json::parse(text).map_err(err),
                other => Err(err(format!(
                    "json_parse() expects a String, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::JsonStringify => {
            if args.len() != 1 {
                return Err(err(format!(
                    "json_stringify() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            json::stringify(&args[0]).map(Value::String).map_err(err)
        }
        Builtin::Cwd => {
            if !args.is_empty() {
                return Err(err(format!(
                    "cwd() expects 0 arguments, got {}.",
                    args.len()
                )));
            }
            std::env::current_dir()
                .map(|p| Value::String(p.to_string_lossy().to_string()))
                .map_err(|e| err(format!("cwd() failed: {}", e)))
        }
        Builtin::ListDir => {
            if args.len() != 1 {
                return Err(err(format!(
                    "list_dir() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(path) => {
                    let entries = fs::read_dir(path)
                        .map_err(|e| err(format!("Could not read directory '{}': {}", path, e)))?;
                    let mut names: Vec<String> = Vec::new();
                    for entry in entries {
                        let entry =
                            entry.map_err(|e| err(format!("Failed to read dir entry: {}", e)))?;
                        names.push(entry.file_name().to_string_lossy().to_string());
                    }
                    names.sort();
                    Ok(Value::new_list(
                        names.into_iter().map(Value::String).collect(),
                    ))
                }
                other => Err(err(format!(
                    "list_dir() expects a String path, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::MakeDir => {
            if args.len() != 1 {
                return Err(err(format!(
                    "make_dir() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(path) => fs::create_dir_all(path)
                    .map(|_| Value::Null)
                    .map_err(|e| err(format!("Could not create directory '{}': {}", path, e))),
                other => Err(err(format!(
                    "make_dir() expects a String path, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::DeleteFile => {
            if args.len() != 1 {
                return Err(err(format!(
                    "delete_file() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::String(path) => fs::remove_file(path)
                    .map(|_| Value::Null)
                    .map_err(|e| err(format!("Could not delete file '{}': {}", path, e))),
                other => Err(err(format!(
                    "delete_file() expects a String path, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::TimeMs => {
            if !args.is_empty() {
                return Err(err(format!(
                    "time_ms() expects 0 arguments, got {}.",
                    args.len()
                )));
            }
            let ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as f64)
                .unwrap_or(0.0);
            Ok(Value::Number(ms))
        }
        Builtin::Sleep => {
            if args.len() != 1 {
                return Err(err(format!(
                    "sleep() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            match &args[0] {
                Value::Number(ms) if ms.is_finite() && *ms >= 0.0 => {
                    std::thread::sleep(Duration::from_millis(*ms as u64));
                    Ok(Value::Null)
                }
                Value::Number(_) => {
                    Err(err("sleep() requires a non-negative finite Number.".into()))
                }
                other => Err(err(format!(
                    "sleep() expects a Number of milliseconds, found {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Shell => {
            if args.len() != 1 {
                return Err(err(format!(
                    "shell() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let cmd_str = match &args[0] {
                Value::String(s) => s,
                other => {
                    return Err(err(format!(
                        "shell() expects a String command, found {}.",
                        other.type_name()
                    )))
                }
            };
            #[cfg(windows)]
            let output = Command::new("cmd").args(["/C", cmd_str]).output();
            #[cfg(not(windows))]
            let output = Command::new("sh").args(["-c", cmd_str]).output();

            let out = output.map_err(|e| err(format!("shell() failed to run command: {}", e)))?;
            let code = out.status.code().unwrap_or(-1) as f64;
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            Ok(Value::new_dict(vec![
                ("code".to_string(), Value::Number(code)),
                ("stdout".to_string(), Value::String(stdout)),
                ("stderr".to_string(), Value::String(stderr)),
            ]))
        }
        Builtin::HttpServe => Err(err(
            "http_serve() must be invoked through the Likha interpreter or VM.".to_string(),
        )),
        Builtin::NativeModule => {
            if args.len() != 1 {
                return Err(err(format!(
                    "__native_module() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let mod_name = match &args[0] {
                Value::String(s) => s.as_str(),
                other => {
                    return Err(err(format!(
                        "__native_module() expects a String module name, found {}.",
                        other.type_name()
                    )))
                }
            };
            match mod_name {
                "database" => {
                    let mut exports = HashMap::new();
                    exports.insert("connect".to_string(), Value::Builtin(Builtin::DbConnect));
                    Ok(Value::new_module("database".to_string(), exports))
                }
                "http" => {
                    let mut exports = HashMap::new();
                    exports.insert(
                        "create_server".to_string(),
                        Value::Builtin(Builtin::HttpCreateServer),
                    );
                    exports.insert("json".to_string(), Value::Builtin(Builtin::HttpJson));
                    exports.insert("text".to_string(), Value::Builtin(Builtin::HttpText));
                    exports.insert("html".to_string(), Value::Builtin(Builtin::HttpHtml));
                    exports.insert(
                        "response".to_string(),
                        Value::Builtin(Builtin::HttpResponse),
                    );
                    exports.insert("get".to_string(), Value::Builtin(Builtin::HttpClientGet));
                    exports.insert("post".to_string(), Value::Builtin(Builtin::HttpClientPost));
                    exports.insert("put".to_string(), Value::Builtin(Builtin::HttpClientPut));
                    exports.insert(
                        "patch".to_string(),
                        Value::Builtin(Builtin::HttpClientPatch),
                    );
                    exports.insert(
                        "delete".to_string(),
                        Value::Builtin(Builtin::HttpClientDelete),
                    );
                    exports.insert(
                        "request".to_string(),
                        Value::Builtin(Builtin::HttpClientRequest),
                    );
                    Ok(Value::new_module("http".to_string(), exports))
                }
                "crypto" => {
                    let mut exports = HashMap::new();
                    exports.insert("sha256".to_string(), Value::Builtin(Builtin::CryptoSha256));
                    exports.insert(
                        "hmac_sha256".to_string(),
                        Value::Builtin(Builtin::CryptoHmacSha256),
                    );
                    exports.insert(
                        "random_hex".to_string(),
                        Value::Builtin(Builtin::CryptoRandomHex),
                    );
                    exports.insert(
                        "hash_password".to_string(),
                        Value::Builtin(Builtin::CryptoHashPassword),
                    );
                    exports.insert(
                        "verify_password".to_string(),
                        Value::Builtin(Builtin::CryptoVerifyPassword),
                    );
                    exports.insert(
                        "jwt_sign".to_string(),
                        Value::Builtin(Builtin::CryptoJwtSign),
                    );
                    exports.insert(
                        "jwt_verify".to_string(),
                        Value::Builtin(Builtin::CryptoJwtVerify),
                    );
                    exports.insert(
                        "constant_time_eq".to_string(),
                        Value::Builtin(Builtin::CryptoConstantTimeEq),
                    );
                    Ok(Value::new_module("crypto".to_string(), exports))
                }
                "logging" => {
                    let mut exports = HashMap::new();
                    exports.insert(
                        "set_level".to_string(),
                        Value::Builtin(Builtin::LogSetLevel),
                    );
                    exports.insert(
                        "set_format".to_string(),
                        Value::Builtin(Builtin::LogSetFormat),
                    );
                    exports.insert("debug".to_string(), Value::Builtin(Builtin::LogDebug));
                    exports.insert("info".to_string(), Value::Builtin(Builtin::LogInfo));
                    exports.insert("warn".to_string(), Value::Builtin(Builtin::LogWarn));
                    exports.insert("error".to_string(), Value::Builtin(Builtin::LogError));
                    Ok(Value::new_module("logging".to_string(), exports))
                }
                "datetime" => {
                    let mut exports = HashMap::new();
                    exports.insert("now".to_string(), Value::Builtin(Builtin::DtNow));
                    exports.insert("now_ms".to_string(), Value::Builtin(Builtin::DtNowMs));
                    exports.insert("now_iso".to_string(), Value::Builtin(Builtin::DtNowIso));
                    exports.insert(
                        "format_iso".to_string(),
                        Value::Builtin(Builtin::DtFormatIso),
                    );
                    exports.insert("parse_iso".to_string(), Value::Builtin(Builtin::DtParseIso));
                    exports.insert("parts".to_string(), Value::Builtin(Builtin::DtParts));
                    exports.insert(
                        "from_parts".to_string(),
                        Value::Builtin(Builtin::DtFromParts),
                    );
                    exports.insert(
                        "add_seconds".to_string(),
                        Value::Builtin(Builtin::DtAddSeconds),
                    );
                    exports.insert(
                        "diff_seconds".to_string(),
                        Value::Builtin(Builtin::DtDiffSeconds),
                    );
                    Ok(Value::new_module("datetime".to_string(), exports))
                }
                "path" => {
                    let mut exports = HashMap::new();
                    exports.insert("join".to_string(), Value::Builtin(Builtin::PathJoin));
                    exports.insert(
                        "normalize".to_string(),
                        Value::Builtin(Builtin::PathNormalize),
                    );
                    exports.insert(
                        "basename".to_string(),
                        Value::Builtin(Builtin::PathBasename),
                    );
                    exports.insert("dirname".to_string(), Value::Builtin(Builtin::PathDirname));
                    exports.insert(
                        "extension".to_string(),
                        Value::Builtin(Builtin::PathExtension),
                    );
                    exports.insert("stem".to_string(), Value::Builtin(Builtin::PathStem));
                    exports.insert("is_abs".to_string(), Value::Builtin(Builtin::PathIsAbs));
                    exports.insert("resolve".to_string(), Value::Builtin(Builtin::PathResolve));
                    exports.insert("exists".to_string(), Value::Builtin(Builtin::PathExists));
                    exports.insert("is_file".to_string(), Value::Builtin(Builtin::PathIsFile));
                    exports.insert("is_dir".to_string(), Value::Builtin(Builtin::PathIsDir));
                    Ok(Value::new_module("path".to_string(), exports))
                }
                "collections" => {
                    let mut exports = HashMap::new();
                    exports.insert("unique".to_string(), Value::Builtin(Builtin::ColUnique));
                    exports.insert("sort".to_string(), Value::Builtin(Builtin::ColSort));
                    exports.insert("reverse".to_string(), Value::Builtin(Builtin::ColReverse));
                    exports.insert("flatten".to_string(), Value::Builtin(Builtin::ColFlatten));
                    exports.insert("chunk".to_string(), Value::Builtin(Builtin::ColChunk));
                    exports.insert("zip".to_string(), Value::Builtin(Builtin::ColZip));
                    exports.insert("counter".to_string(), Value::Builtin(Builtin::ColCounter));
                    exports.insert("merge".to_string(), Value::Builtin(Builtin::ColMerge));
                    exports.insert(
                        "set_union".to_string(),
                        Value::Builtin(Builtin::ColSetUnion),
                    );
                    exports.insert(
                        "set_intersect".to_string(),
                        Value::Builtin(Builtin::ColSetIntersect),
                    );
                    exports.insert("set_diff".to_string(), Value::Builtin(Builtin::ColSetDiff));
                    Ok(Value::new_module("collections".to_string(), exports))
                }
                "testing" => {
                    let mut exports = HashMap::new();
                    exports.insert("assert".to_string(), Value::Builtin(Builtin::TestAssert));
                    exports.insert(
                        "assert_eq".to_string(),
                        Value::Builtin(Builtin::TestAssertEq),
                    );
                    exports.insert(
                        "assert_ne".to_string(),
                        Value::Builtin(Builtin::TestAssertNe),
                    );
                    exports.insert(
                        "assert_contains".to_string(),
                        Value::Builtin(Builtin::TestAssertContains),
                    );
                    exports.insert("fail".to_string(), Value::Builtin(Builtin::TestFail));
                    Ok(Value::new_module("testing".to_string(), exports))
                }
                other => Err(err(format!("Unknown native module '{}'.", other))),
            }
        }
        Builtin::DbConnect => {
            if args.len() != 1 {
                return Err(err(format!(
                    "database.connect() expects 1 argument (connection URI or file path), got {}.",
                    args.len()
                )));
            }
            let target = match &args[0] {
                Value::String(s) => s.as_str(),
                other => {
                    return Err(err(format!(
                        "database.connect() expects a String path/URI, found {}.",
                        other.type_name()
                    )))
                }
            };
            let handle = DatabaseHandle::connect(target, line, column)?;
            Ok(Value::new_database(handle))
        }
        Builtin::DbExecute => {
            let (db, sql, params) = extract_db_sql_args(&args, "execute", line, column)?;
            db.execute(&sql, &params, line, column)
        }
        Builtin::DbQuery => {
            let (db, sql, params) = extract_db_sql_args(&args, "query", line, column)?;
            db.query(&sql, &params, line, column)
        }
        Builtin::DbQueryOne => {
            let (db, sql, params) = extract_db_sql_args(&args, "query_one", line, column)?;
            db.query_one(&sql, &params, line, column)
        }
        Builtin::DbBegin => {
            let db = extract_db_receiver_only(&args, "begin", line, column)?;
            db.begin(line, column)?;
            Ok(Value::Null)
        }
        Builtin::DbCommit => {
            let db = extract_db_receiver_only(&args, "commit", line, column)?;
            db.commit(line, column)?;
            Ok(Value::Null)
        }
        Builtin::DbRollback => {
            let db = extract_db_receiver_only(&args, "rollback", line, column)?;
            db.rollback(line, column)?;
            Ok(Value::Null)
        }
        Builtin::DbClose => {
            let db = extract_db_receiver_only(&args, "close", line, column)?;
            db.close();
            Ok(Value::Null)
        }
        Builtin::DbIsOpen => {
            let db = extract_db_receiver_only(&args, "is_open", line, column)?;
            Ok(Value::Bool(db.is_open()))
        }
        Builtin::DbLastInsertId => {
            let db = extract_db_receiver_only(&args, "last_insert_id", line, column)?;
            Ok(Value::Number(db.last_insert_id(line, column)?))
        }
        Builtin::DbMigrate => {
            if args.len() != 2 {
                return Err(err(format!(
                    "db.migrate() expects 1 argument (list of migration dicts), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let db = match &args[0] {
                Value::Database(db) => Rc::clone(db),
                other => {
                    return Err(err(format!(
                        "db.migrate() requires a Database receiver, found {}.",
                        other.type_name()
                    )))
                }
            };
            let list = match &args[1] {
                Value::List(items) => items.borrow().clone(),
                Value::Tuple(items) => items.as_ref().clone(),
                other => {
                    return Err(err(format!(
                        "db.migrate() expects a List of migration Dicts, found {}.",
                        other.type_name()
                    )))
                }
            };
            db.migrate(&list, line, column)
        }
        Builtin::HttpCreateServer => {
            if !args.is_empty() {
                return Err(err(format!(
                    "http.create_server() expects 0 arguments, got {}.",
                    args.len()
                )));
            }
            Ok(Value::new_http_server(HttpServerHandle::new()))
        }
        Builtin::HttpJson => build_http_helper_response(
            &args,
            "http.json",
            "application/json; charset=utf-8",
            true,
            line,
            column,
        ),
        Builtin::HttpText => build_http_helper_response(
            &args,
            "http.text",
            "text/plain; charset=utf-8",
            false,
            line,
            column,
        ),
        Builtin::HttpHtml => build_http_helper_response(
            &args,
            "http.html",
            "text/html; charset=utf-8",
            false,
            line,
            column,
        ),
        Builtin::HttpResponse => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err(format!(
                    "http.response() expects 2 or 3 arguments (status, body[, headers]), got {}.",
                    args.len()
                )));
            }
            let status = expect_http_status(&args[0], "http.response", line, column)?;
            let body = args[1].to_string();
            let headers = if args.len() == 3 {
                extract_headers_dict(&args[2], "http.response", line, column)?
            } else {
                Vec::new()
            };
            Ok(Value::new_dict(vec![
                ("status".to_string(), Value::Number(status as f64)),
                ("headers".to_string(), Value::new_dict(headers)),
                ("body".to_string(), Value::String(body)),
            ]))
        }
        Builtin::HttpServerGet => register_server_method_route(&args, "GET", "get", line, column),
        Builtin::HttpServerPost => {
            register_server_method_route(&args, "POST", "post", line, column)
        }
        Builtin::HttpServerPut => register_server_method_route(&args, "PUT", "put", line, column),
        Builtin::HttpServerPatch => {
            register_server_method_route(&args, "PATCH", "patch", line, column)
        }
        Builtin::HttpServerDelete => {
            register_server_method_route(&args, "DELETE", "delete", line, column)
        }
        Builtin::HttpServerRoute => {
            if args.len() != 4 {
                return Err(err(format!(
                    "server.route() expects 3 arguments (method, pattern, handler), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server = extract_http_server_receiver(&args[0], "route", line, column)?;
            let method = match &args[1] {
                Value::String(s) => s.as_str(),
                other => {
                    return Err(err(format!(
                        "server.route() expects a String method, found {}.",
                        other.type_name()
                    )))
                }
            };
            let pattern = match &args[2] {
                Value::String(s) => s.as_str(),
                other => {
                    return Err(err(format!(
                        "server.route() expects a String path pattern, found {}.",
                        other.type_name()
                    )))
                }
            };
            ensure_callable(&args[3], "server.route", line, column)?;
            server.add_route(method, pattern, args[3].clone(), line, column)?;
            Ok(Value::HttpServer(server))
        }
        Builtin::HttpServerNotFound => {
            if args.len() != 2 {
                return Err(err(format!(
                    "server.not_found() expects 1 argument (handler), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server = extract_http_server_receiver(&args[0], "not_found", line, column)?;
            ensure_callable(&args[1], "server.not_found", line, column)?;
            server.set_not_found(args[1].clone());
            Ok(Value::HttpServer(server))
        }
        Builtin::HttpServerEnableCors => {
            if args.is_empty() || args.len() > 2 {
                return Err(err(format!(
                    "server.enable_cors() expects 0 or 1 argument ([origin]), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server = extract_http_server_receiver(&args[0], "enable_cors", line, column)?;
            let origin = if args.len() == 2 {
                match &args[1] {
                    Value::String(s) => s.clone(),
                    other => {
                        return Err(err(format!(
                            "server.enable_cors() expects a String origin, found {}.",
                            other.type_name()
                        )))
                    }
                }
            } else {
                "*".to_string()
            };
            server.enable_cors(origin);
            Ok(Value::HttpServer(server))
        }
        Builtin::HttpServerRoutes => {
            if args.len() != 1 {
                return Err(err(format!(
                    "server.routes() expects 0 arguments, got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server = extract_http_server_receiver(&args[0], "routes", line, column)?;
            Ok(server.list_routes())
        }
        Builtin::HttpServerStart => Err(err(
            "server.start() must be invoked through the Likha interpreter or VM.".to_string(),
        )),
        Builtin::HttpServerUse => {
            if args.len() != 2 {
                return Err(err(format!(
                    "server.use() expects 1 argument (middleware handler), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server = extract_http_server_receiver(&args[0], "use", line, column)?;
            ensure_callable(&args[1], "server.use", line, column)?;
            server.add_before_middleware(args[1].clone());
            Ok(Value::HttpServer(server))
        }
        Builtin::HttpServerAfter => {
            if args.len() != 2 {
                return Err(err(format!(
                    "server.after() expects 1 argument (post-response handler), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server = extract_http_server_receiver(&args[0], "after", line, column)?;
            ensure_callable(&args[1], "server.after", line, column)?;
            server.add_after_middleware(args[1].clone());
            Ok(Value::HttpServer(server))
        }
        Builtin::HttpClientGet => {
            if args.is_empty() || args.len() > 2 {
                return Err(err(format!(
                    "http.get() expects 1 or 2 arguments (url[, headers]), got {}.",
                    args.len()
                )));
            }
            let url = expect_str_arg(&args[0], "http.get", "url", line, column)?;
            let hdrs = if args.len() == 2 {
                extract_string_headers(&args[1], "http.get", line, column)?
            } else {
                Vec::new()
            };
            http::send_http_request("GET", url, None, &hdrs, line, column)
        }
        Builtin::HttpClientPost => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err(format!(
                    "http.post() expects 2 or 3 arguments (url, body[, headers]), got {}.",
                    args.len()
                )));
            }
            let url = expect_str_arg(&args[0], "http.post", "url", line, column)?;
            let hdrs = if args.len() == 3 {
                extract_string_headers(&args[2], "http.post", line, column)?
            } else {
                Vec::new()
            };
            http::send_http_request("POST", url, Some(&args[1]), &hdrs, line, column)
        }
        Builtin::HttpClientRequest => {
            if args.len() < 2 || args.len() > 4 {
                return Err(err(format!(
                    "http.request() expects 2 to 4 arguments (method, url[, body[, headers]]), got {}.",
                    args.len()
                )));
            }
            let method = expect_str_arg(&args[0], "http.request", "method", line, column)?;
            let url = expect_str_arg(&args[1], "http.request", "url", line, column)?;
            let body = args.get(2);
            let hdrs = if args.len() == 4 {
                extract_string_headers(&args[3], "http.request", line, column)?
            } else {
                Vec::new()
            };
            http::send_http_request(method, url, body, &hdrs, line, column)
        }
        Builtin::CryptoSha256 => {
            if args.len() != 1 {
                return Err(err(format!(
                    "crypto.sha256() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let text = expect_str_arg(&args[0], "crypto.sha256", "text", line, column)?;
            Ok(Value::String(crypto::sha256_hex(text.as_bytes())))
        }
        Builtin::CryptoHmacSha256 => {
            if args.len() != 2 {
                return Err(err(format!(
                    "crypto.hmac_sha256() expects 2 arguments (secret, message), got {}.",
                    args.len()
                )));
            }
            let secret = expect_str_arg(&args[0], "crypto.hmac_sha256", "secret", line, column)?;
            let msg = expect_str_arg(&args[1], "crypto.hmac_sha256", "message", line, column)?;
            Ok(Value::String(crypto::hmac_sha256_hex(
                secret.as_bytes(),
                msg.as_bytes(),
            )))
        }
        Builtin::CryptoRandomHex => {
            if args.len() > 1 {
                return Err(err(format!(
                    "crypto.random_hex() expects 0 or 1 argument ([num_bytes]), got {}.",
                    args.len()
                )));
            }
            let n = if args.is_empty() {
                16usize
            } else {
                let raw = expect_int(&args[0], "crypto.random_hex", line, column)?;
                if !(1..=1024).contains(&raw) {
                    return Err(err(
                        "crypto.random_hex() byte length must be between 1 and 1024.".to_string(),
                    ));
                }
                raw as usize
            };
            Ok(Value::String(crypto::random_hex(n)))
        }
        Builtin::CryptoHashPassword => {
            if args.len() != 1 {
                return Err(err(format!(
                    "crypto.hash_password() expects 1 argument (password), got {}.",
                    args.len()
                )));
            }
            let password =
                expect_str_arg(&args[0], "crypto.hash_password", "password", line, column)?;
            Ok(Value::String(crypto::hash_password(password)))
        }
        Builtin::CryptoVerifyPassword => {
            if args.len() != 2 {
                return Err(err(format!(
                    "crypto.verify_password() expects 2 arguments (password, hash), got {}.",
                    args.len()
                )));
            }
            let password =
                expect_str_arg(&args[0], "crypto.verify_password", "password", line, column)?;
            let stored = expect_str_arg(&args[1], "crypto.verify_password", "hash", line, column)?;
            Ok(Value::Bool(crypto::verify_password(password, stored)))
        }
        Builtin::CryptoJwtSign => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err(format!(
                    "crypto.jwt_sign() expects 2 or 3 arguments (payload, secret[, ttl_seconds]), got {}.",
                    args.len()
                )));
            }
            let secret = expect_str_arg(&args[1], "crypto.jwt_sign", "secret", line, column)?;
            let ttl = if args.len() == 3 {
                let n = expect_int(&args[2], "crypto.jwt_sign", line, column)?;
                if n < 0 {
                    return Err(err(
                        "crypto.jwt_sign() ttl_seconds must be >= 0.".to_string()
                    ));
                }
                Some(n as u64)
            } else {
                None
            };
            let token = crypto::jwt_sign(&args[0], secret, ttl, line, column)?;
            Ok(Value::String(token))
        }
        Builtin::CryptoJwtVerify => {
            if args.len() != 2 {
                return Err(err(format!(
                    "crypto.jwt_verify() expects 2 arguments (token, secret), got {}.",
                    args.len()
                )));
            }
            let token = expect_str_arg(&args[0], "crypto.jwt_verify", "token", line, column)?;
            let secret = expect_str_arg(&args[1], "crypto.jwt_verify", "secret", line, column)?;
            crypto::jwt_verify(token, secret, line, column)
        }
        Builtin::CryptoConstantTimeEq => {
            if args.len() != 2 {
                return Err(err(format!(
                    "crypto.constant_time_eq() expects 2 arguments (a, b), got {}.",
                    args.len()
                )));
            }
            let a = expect_str_arg(&args[0], "crypto.constant_time_eq", "a", line, column)?;
            let b = expect_str_arg(&args[1], "crypto.constant_time_eq", "b", line, column)?;
            Ok(Value::Bool(crypto::constant_time_eq(
                a.as_bytes(),
                b.as_bytes(),
            )))
        }
        Builtin::EnvRequire => {
            if args.len() != 1 {
                return Err(err(format!(
                    "env_require() expects 1 argument (name), got {}.",
                    args.len()
                )));
            }
            let name = expect_str_arg(&args[0], "env_require", "name", line, column)?;
            match std::env::var(name) {
                Ok(v) if !v.is_empty() => Ok(Value::String(v)),
                _ => Err(err(format!(
                    "Required environment variable '{}' is missing or empty.",
                    name
                ))),
            }
        }
        Builtin::EnvLoad => {
            if args.len() > 1 {
                return Err(err(format!(
                    "env_load() expects 0 or 1 argument ([path]), got {}.",
                    args.len()
                )));
            }
            let path_str = if args.is_empty() {
                ".env"
            } else {
                expect_str_arg(&args[0], "env_load", "path", line, column)?
            };
            let content = fs::read_to_string(path_str)
                .map_err(|e| err(format!("env_load() could not read '{}': {}", path_str, e)))?;
            let mut loaded = 0usize;
            for raw_line in content.lines() {
                let mut line_txt = raw_line.trim();
                if line_txt.is_empty() || line_txt.starts_with('#') {
                    continue;
                }
                if let Some(rest) = line_txt.strip_prefix("export ") {
                    line_txt = rest.trim();
                }
                if let Some((raw_k, raw_v)) = line_txt.split_once('=') {
                    let key = raw_k.trim();
                    if key.is_empty() {
                        continue;
                    }
                    let mut val = raw_v.trim().to_string();
                    if val.len() >= 2
                        && ((val.starts_with('"') && val.ends_with('"'))
                            || (val.starts_with('\'') && val.ends_with('\'')))
                    {
                        val = val[1..val.len() - 1].to_string();
                    }
                    // Never overwrite already-configured deployment environment variables.
                    if std::env::var_os(key).is_none() {
                        std::env::set_var(key, val);
                        loaded += 1;
                    }
                }
            }
            Ok(Value::Number(loaded as f64))
        }
        Builtin::DbSetBusyTimeout => {
            if args.len() != 2 {
                return Err(err(format!(
                    "db.set_busy_timeout() expects 1 argument (ms), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let db = match &args[0] {
                Value::Database(d) => Rc::clone(d),
                other => {
                    return Err(err(format!(
                        "db.set_busy_timeout() requires a Database receiver, found {}.",
                        other.type_name()
                    )))
                }
            };
            let ms = expect_int(&args[1], "db.set_busy_timeout", line, column)?;
            if ms < 0 {
                return Err(err("db.set_busy_timeout() ms must be >= 0.".to_string()));
            }
            db.set_busy_timeout(ms as u64, line, column)?;
            Ok(Value::Null)
        }
        Builtin::DbCheckpoint => {
            let db = extract_db_receiver_only(&args, "checkpoint", line, column)?;
            db.checkpoint(line, column)?;
            Ok(Value::Null)
        }
        Builtin::HttpServerSetMaxBodySize => {
            if args.len() != 2 {
                return Err(err(format!(
                    "server.set_max_body_size() expects 1 argument (bytes), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server = extract_http_server_receiver(&args[0], "set_max_body_size", line, column)?;
            let bytes = expect_int(&args[1], "server.set_max_body_size", line, column)?;
            if bytes < 1 {
                return Err(err(
                    "server.set_max_body_size() bytes must be >= 1.".to_string()
                ));
            }
            server.set_max_body_size(bytes as usize);
            Ok(Value::HttpServer(server))
        }
        Builtin::HttpServerSetTimeout => {
            if args.len() != 2 {
                return Err(err(format!(
                    "server.set_timeout() expects 1 argument (ms), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server = extract_http_server_receiver(&args[0], "set_timeout", line, column)?;
            let ms = expect_int(&args[1], "server.set_timeout", line, column)?;
            if ms < 50 {
                return Err(err(
                    "server.set_timeout() timeout must be >= 50 ms.".to_string()
                ));
            }
            server.set_timeout_ms(ms as u64);
            Ok(Value::HttpServer(server))
        }
        Builtin::HttpServerSetMaxConcurrent => {
            if args.len() != 2 {
                return Err(err(format!(
                    "server.set_max_concurrent() expects 1 argument (limit), got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server =
                extract_http_server_receiver(&args[0], "set_max_concurrent", line, column)?;
            let limit = expect_int(&args[1], "server.set_max_concurrent", line, column)?;
            if limit < 1 {
                return Err(err(
                    "server.set_max_concurrent() limit must be >= 1.".to_string()
                ));
            }
            server.set_max_concurrent(limit as usize);
            Ok(Value::HttpServer(server))
        }
        Builtin::HttpServerEnableSecurityHeaders => {
            if args.len() != 1 {
                return Err(err(format!(
                    "server.enable_security_headers() expects 0 arguments, got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server =
                extract_http_server_receiver(&args[0], "enable_security_headers", line, column)?;
            server.enable_security_headers();
            Ok(Value::HttpServer(server))
        }
        Builtin::HttpServerStop => {
            if args.len() != 1 {
                return Err(err(format!(
                    "server.stop() expects 0 arguments, got {}.",
                    args.len().saturating_sub(1)
                )));
            }
            let server = extract_http_server_receiver(&args[0], "stop", line, column)?;
            server.request_stop();
            Ok(Value::Null)
        }
        Builtin::LogSetLevel => {
            if args.len() != 1 {
                return Err(err(format!(
                    "logging.set_level() expects 1 argument (level), got {}.",
                    args.len()
                )));
            }
            let lvl = expect_str_arg(&args[0], "logging.set_level", "level", line, column)?;
            logging::set_level(lvl, line, column)?;
            Ok(Value::Null)
        }
        Builtin::LogSetFormat => {
            if args.len() != 1 {
                return Err(err(format!(
                    "logging.set_format() expects 1 argument (format), got {}.",
                    args.len()
                )));
            }
            let fmt = expect_str_arg(&args[0], "logging.set_format", "format", line, column)?;
            logging::set_format(fmt, line, column)?;
            Ok(Value::Null)
        }
        Builtin::LogDebug => {
            dispatch_log_builtin(logging::LEVEL_DEBUG, "debug", &args, output, line, column)
        }
        Builtin::LogInfo => {
            dispatch_log_builtin(logging::LEVEL_INFO, "info", &args, output, line, column)
        }
        Builtin::LogWarn => {
            dispatch_log_builtin(logging::LEVEL_WARN, "warn", &args, output, line, column)
        }
        Builtin::LogError => {
            dispatch_log_builtin(logging::LEVEL_ERROR, "error", &args, output, line, column)
        }
        Builtin::HttpClientPut => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err(format!(
                    "http.put() expects 2 or 3 arguments (url, body[, headers]), got {}.",
                    args.len()
                )));
            }
            let url = expect_str_arg(&args[0], "http.put", "url", line, column)?;
            let hdrs = if args.len() == 3 {
                extract_string_headers(&args[2], "http.put", line, column)?
            } else {
                Vec::new()
            };
            http::send_http_request("PUT", url, Some(&args[1]), &hdrs, line, column)
        }
        Builtin::HttpClientPatch => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err(format!(
                    "http.patch() expects 2 or 3 arguments (url, body[, headers]), got {}.",
                    args.len()
                )));
            }
            let url = expect_str_arg(&args[0], "http.patch", "url", line, column)?;
            let hdrs = if args.len() == 3 {
                extract_string_headers(&args[2], "http.patch", line, column)?
            } else {
                Vec::new()
            };
            http::send_http_request("PATCH", url, Some(&args[1]), &hdrs, line, column)
        }
        Builtin::HttpClientDelete => {
            if args.is_empty() || args.len() > 2 {
                return Err(err(format!(
                    "http.delete() expects 1 or 2 arguments (url[, headers]), got {}.",
                    args.len()
                )));
            }
            let url = expect_str_arg(&args[0], "http.delete", "url", line, column)?;
            let hdrs = if args.len() == 2 {
                extract_string_headers(&args[1], "http.delete", line, column)?
            } else {
                Vec::new()
            };
            http::send_http_request("DELETE", url, None, &hdrs, line, column)
        }
        Builtin::DbScalar => {
            let (db, sql, params) = extract_db_sql_args(&args, "scalar", line, column)?;
            db.scalar(&sql, &params, line, column)
        }
        Builtin::DbTables => {
            let db = extract_db_receiver_only(&args, "tables", line, column)?;
            db.tables(line, column)
        }
        Builtin::DtNow => {
            if !args.is_empty() {
                return Err(err(format!(
                    "datetime.now() expects 0 arguments, got {}.",
                    args.len()
                )));
            }
            Ok(Value::Number(datetime::now_secs()))
        }
        Builtin::DtNowMs => {
            if !args.is_empty() {
                return Err(err(format!(
                    "datetime.now_ms() expects 0 arguments, got {}.",
                    args.len()
                )));
            }
            Ok(Value::Number(datetime::now_ms()))
        }
        Builtin::DtNowIso => {
            if !args.is_empty() {
                return Err(err(format!(
                    "datetime.now_iso() expects 0 arguments, got {}.",
                    args.len()
                )));
            }
            Ok(Value::String(datetime::now_iso()))
        }
        Builtin::DtFormatIso => {
            if args.len() != 1 {
                return Err(err(format!(
                    "datetime.format_iso() expects 1 argument (unix_secs), got {}.",
                    args.len()
                )));
            }
            let secs = expect_int(&args[0], "datetime.format_iso", line, column)?;
            Ok(Value::String(datetime::format_iso_from_secs(secs)))
        }
        Builtin::DtParseIso => {
            if args.len() != 1 {
                return Err(err(format!(
                    "datetime.parse_iso() expects 1 argument (iso_string), got {}.",
                    args.len()
                )));
            }
            let s = expect_str_arg(&args[0], "datetime.parse_iso", "iso_string", line, column)?;
            let ts = datetime::parse_iso(s, line, column)?;
            Ok(Value::Number(ts as f64))
        }
        Builtin::DtParts => {
            if args.len() != 1 {
                return Err(err(format!(
                    "datetime.parts() expects 1 argument (unix_secs), got {}.",
                    args.len()
                )));
            }
            let secs = expect_int(&args[0], "datetime.parts", line, column)?;
            Ok(datetime::parts_value(secs))
        }
        Builtin::DtFromParts => {
            if args.len() < 3 || args.len() > 6 {
                return Err(err(format!(
                    "datetime.from_parts() expects 3 to 6 arguments (year, month, day[, hour, minute, second]), got {}.",
                    args.len()
                )));
            }
            let y = expect_int(&args[0], "datetime.from_parts", line, column)?;
            let m = expect_int(&args[1], "datetime.from_parts", line, column)?;
            let d = expect_int(&args[2], "datetime.from_parts", line, column)?;
            let hh = if args.len() >= 4 {
                expect_int(&args[3], "datetime.from_parts", line, column)?
            } else {
                0
            };
            let mm = if args.len() >= 5 {
                expect_int(&args[4], "datetime.from_parts", line, column)?
            } else {
                0
            };
            let ss = if args.len() >= 6 {
                expect_int(&args[5], "datetime.from_parts", line, column)?
            } else {
                0
            };
            let ts = datetime::from_parts(y, m, d, hh, mm, ss, line, column)?;
            Ok(Value::Number(ts as f64))
        }
        Builtin::DtAddSeconds => {
            if args.len() != 2 {
                return Err(err(format!(
                    "datetime.add_seconds() expects 2 arguments (unix_secs, delta_secs), got {}.",
                    args.len()
                )));
            }
            let ts = expect_int(&args[0], "datetime.add_seconds", line, column)?;
            let delta = expect_int(&args[1], "datetime.add_seconds", line, column)?;
            Ok(Value::Number((ts.saturating_add(delta)) as f64))
        }
        Builtin::DtDiffSeconds => {
            if args.len() != 2 {
                return Err(err(format!(
                    "datetime.diff_seconds() expects 2 arguments (ts_a, ts_b), got {}.",
                    args.len()
                )));
            }
            let a = expect_int(&args[0], "datetime.diff_seconds", line, column)?;
            let b = expect_int(&args[1], "datetime.diff_seconds", line, column)?;
            Ok(Value::Number((a.saturating_sub(b)) as f64))
        }
        Builtin::PathJoin => {
            if args.is_empty() {
                return Err(err("path.join() expects at least 1 argument.".to_string()));
            }
            let mut segs = Vec::new();
            if args.len() == 1 {
                match &args[0] {
                    Value::List(list) => {
                        for item in list.borrow().iter() {
                            segs.push(
                                expect_str_arg(item, "path.join", "segment", line, column)?
                                    .to_string(),
                            );
                        }
                    }
                    Value::Tuple(tuple) => {
                        for item in tuple.iter() {
                            segs.push(
                                expect_str_arg(item, "path.join", "segment", line, column)?
                                    .to_string(),
                            );
                        }
                    }
                    Value::String(s) => segs.push(s.clone()),
                    other => {
                        return Err(err(format!(
                            "path.join() expects Strings or a List of Strings, found {}.",
                            other.type_name()
                        )))
                    }
                }
            } else {
                for arg in &args {
                    segs.push(
                        expect_str_arg(arg, "path.join", "segment", line, column)?.to_string(),
                    );
                }
            }
            Ok(Value::String(path_mod::join_segments(&segs)))
        }
        Builtin::PathNormalize => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.normalize() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.normalize", "path", line, column)?;
            Ok(Value::String(path_mod::normalize(p)))
        }
        Builtin::PathBasename => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.basename() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.basename", "path", line, column)?;
            Ok(Value::String(path_mod::basename(p)))
        }
        Builtin::PathDirname => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.dirname() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.dirname", "path", line, column)?;
            Ok(Value::String(path_mod::dirname(p)))
        }
        Builtin::PathExtension => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.extension() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.extension", "path", line, column)?;
            Ok(Value::String(path_mod::extension(p)))
        }
        Builtin::PathStem => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.stem() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.stem", "path", line, column)?;
            Ok(Value::String(path_mod::stem(p)))
        }
        Builtin::PathIsAbs => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.is_abs() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.is_abs", "path", line, column)?;
            Ok(Value::Bool(path_mod::is_abs(p)))
        }
        Builtin::PathResolve => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.resolve() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.resolve", "path", line, column)?;
            Ok(Value::String(path_mod::resolve(p)))
        }
        Builtin::PathExists => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.exists() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.exists", "path", line, column)?;
            Ok(Value::Bool(path_mod::exists(p)))
        }
        Builtin::PathIsFile => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.is_file() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.is_file", "path", line, column)?;
            Ok(Value::Bool(path_mod::is_file(p)))
        }
        Builtin::PathIsDir => {
            if args.len() != 1 {
                return Err(err(format!(
                    "path.is_dir() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            let p = expect_str_arg(&args[0], "path.is_dir", "path", line, column)?;
            Ok(Value::Bool(path_mod::is_dir(p)))
        }
        Builtin::ColUnique => {
            if args.len() != 1 {
                return Err(err(format!(
                    "collections.unique() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            collections_mod::unique(&args[0], line, column)
        }
        Builtin::ColSort => {
            if args.is_empty() || args.len() > 2 {
                return Err(err(format!(
                    "collections.sort() expects 1 or 2 arguments (list[, reverse]), got {}.",
                    args.len()
                )));
            }
            let rev = args.get(1).map(|v| v.is_truthy()).unwrap_or(false);
            collections_mod::sort(&args[0], rev, line, column)
        }
        Builtin::ColReverse => {
            if args.len() != 1 {
                return Err(err(format!(
                    "collections.reverse() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            collections_mod::reverse(&args[0], line, column)
        }
        Builtin::ColFlatten => {
            if args.len() != 1 {
                return Err(err(format!(
                    "collections.flatten() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            collections_mod::flatten(&args[0], line, column)
        }
        Builtin::ColChunk => {
            if args.len() != 2 {
                return Err(err(format!(
                    "collections.chunk() expects 2 arguments (list, size), got {}.",
                    args.len()
                )));
            }
            let size = expect_int(&args[1], "collections.chunk", line, column)?;
            collections_mod::chunk(&args[0], size, line, column)
        }
        Builtin::ColZip => {
            if args.len() != 2 {
                return Err(err(format!(
                    "collections.zip() expects 2 arguments (list_a, list_b), got {}.",
                    args.len()
                )));
            }
            collections_mod::zip(&args[0], &args[1], line, column)
        }
        Builtin::ColCounter => {
            if args.len() != 1 {
                return Err(err(format!(
                    "collections.counter() expects 1 argument, got {}.",
                    args.len()
                )));
            }
            collections_mod::counter(&args[0], line, column)
        }
        Builtin::ColMerge => {
            if args.len() != 2 {
                return Err(err(format!(
                    "collections.merge() expects 2 arguments (dict_a, dict_b), got {}.",
                    args.len()
                )));
            }
            collections_mod::merge(&args[0], &args[1], line, column)
        }
        Builtin::ColSetUnion => {
            if args.len() != 2 {
                return Err(err(format!(
                    "collections.set_union() expects 2 arguments, got {}.",
                    args.len()
                )));
            }
            collections_mod::set_union(&args[0], &args[1], line, column)
        }
        Builtin::ColSetIntersect => {
            if args.len() != 2 {
                return Err(err(format!(
                    "collections.set_intersect() expects 2 arguments, got {}.",
                    args.len()
                )));
            }
            collections_mod::set_intersect(&args[0], &args[1], line, column)
        }
        Builtin::ColSetDiff => {
            if args.len() != 2 {
                return Err(err(format!(
                    "collections.set_diff() expects 2 arguments, got {}.",
                    args.len()
                )));
            }
            collections_mod::set_diff(&args[0], &args[1], line, column)
        }
        Builtin::TestAssert => {
            if args.is_empty() || args.len() > 2 {
                return Err(err(format!(
                    "testing.assert() expects 1 or 2 arguments (cond[, message]), got {}.",
                    args.len()
                )));
            }
            let msg = if args.len() == 2 {
                Some(expect_str_arg(
                    &args[1],
                    "testing.assert",
                    "message",
                    line,
                    column,
                )?)
            } else {
                None
            };
            testing_mod::assert_true(&args[0], msg, line, column)
        }
        Builtin::TestAssertEq => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err(format!(
                    "testing.assert_eq() expects 2 or 3 arguments (actual, expected[, message]), got {}.",
                    args.len()
                )));
            }
            let msg = if args.len() == 3 {
                Some(expect_str_arg(
                    &args[2],
                    "testing.assert_eq",
                    "message",
                    line,
                    column,
                )?)
            } else {
                None
            };
            testing_mod::assert_eq(&args[0], &args[1], msg, line, column)
        }
        Builtin::TestAssertNe => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err(format!(
                    "testing.assert_ne() expects 2 or 3 arguments (actual, unexpected[, message]), got {}.",
                    args.len()
                )));
            }
            let msg = if args.len() == 3 {
                Some(expect_str_arg(
                    &args[2],
                    "testing.assert_ne",
                    "message",
                    line,
                    column,
                )?)
            } else {
                None
            };
            testing_mod::assert_ne(&args[0], &args[1], msg, line, column)
        }
        Builtin::TestAssertContains => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err(format!(
                    "testing.assert_contains() expects 2 or 3 arguments (haystack, needle[, message]), got {}.",
                    args.len()
                )));
            }
            let msg = if args.len() == 3 {
                Some(expect_str_arg(
                    &args[2],
                    "testing.assert_contains",
                    "message",
                    line,
                    column,
                )?)
            } else {
                None
            };
            testing_mod::assert_contains(&args[0], &args[1], msg, line, column)
        }
        Builtin::TestFail => {
            if args.len() != 1 {
                return Err(err(format!(
                    "testing.fail() expects 1 argument (message), got {}.",
                    args.len()
                )));
            }
            let msg = expect_str_arg(&args[0], "testing.fail", "message", line, column)?;
            testing_mod::fail(msg, line, column)
        }
    }
}

fn dispatch_log_builtin(
    level: u8,
    name: &str,
    args: &[Value],
    output: &mut dyn Write,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    if args.is_empty() || args.len() > 2 {
        return Err(RuntimeError {
            message: format!(
                "logging.{}() expects 1 or 2 arguments (message[, fields]), got {}.",
                name,
                args.len()
            ),
            line,
            column,
        });
    }
    let msg = match &args[0] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let fields = args.get(1);
    logging::emit_log(level, &msg, fields, output, line, column)
}

fn expect_str_arg<'a>(
    val: &'a Value,
    fn_name: &str,
    param_name: &str,
    line: usize,
    column: usize,
) -> Result<&'a str, RuntimeError> {
    match val {
        Value::String(s) => Ok(s.as_str()),
        other => Err(RuntimeError {
            message: format!(
                "{}() expects a String for '{}', found {}.",
                fn_name,
                param_name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

fn extract_string_headers(
    val: &Value,
    fn_name: &str,
    line: usize,
    column: usize,
) -> Result<Vec<(String, String)>, RuntimeError> {
    match val {
        Value::Dict(d) => Ok(d
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.to_string()))
            .collect()),
        Value::Null => Ok(Vec::new()),
        other => Err(RuntimeError {
            message: format!(
                "{}() expects a Dict for headers, found {}.",
                fn_name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

pub fn parse_http_server_start_args(
    args: &[Value],
    line: usize,
    column: usize,
) -> Result<(Rc<HttpServerHandle>, String, Option<usize>), RuntimeError> {
    let err = |message: String| RuntimeError {
        message,
        line,
        column,
    };
    if args.len() < 2 || args.len() > 3 {
        return Err(err(format!(
            "server.start() expects 1 or 2 arguments (port_or_addr[, max_requests]), got {}.",
            args.len().saturating_sub(1)
        )));
    }
    let server = extract_http_server_receiver(&args[0], "start", line, column)?;
    let addr = match &args[1] {
        Value::Number(n) if n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= 65535.0 => {
            format!("127.0.0.1:{}", *n as u16)
        }
        Value::String(s) => {
            if s.contains(':') {
                s.clone()
            } else {
                format!("127.0.0.1:{}", s)
            }
        }
        other => {
            return Err(err(format!(
                "server.start() expects a port Number (0-65535) or String address (e.g. \"127.0.0.1:8080\"), found {}.",
                other.type_name()
            )))
        }
    };
    let max_requests = if args.len() == 3 {
        let n = expect_int(&args[2], "server.start", line, column)?;
        if n < 1 {
            return Err(err("server.start() max_requests must be >= 1.".to_string()));
        }
        Some(n as usize)
    } else {
        None
    };
    Ok((server, addr, max_requests))
}

fn extract_http_server_receiver(
    val: &Value,
    method_name: &str,
    line: usize,
    column: usize,
) -> Result<Rc<HttpServerHandle>, RuntimeError> {
    match val {
        Value::HttpServer(server) => Ok(Rc::clone(server)),
        other => Err(RuntimeError {
            message: format!(
                "server.{}() requires an HttpServer receiver, found {}.",
                method_name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

fn ensure_callable(
    val: &Value,
    fn_name: &str,
    line: usize,
    column: usize,
) -> Result<(), RuntimeError> {
    match val {
        Value::Function(_)
        | Value::Closure(_)
        | Value::BoundMethod(_)
        | Value::NativeBoundMethod(_)
        | Value::Builtin(_) => Ok(()),
        other => Err(RuntimeError {
            message: format!(
                "{}() expects a callable handler function, found {}.",
                fn_name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

fn register_server_method_route(
    args: &[Value],
    http_method: &str,
    method_name: &str,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    if args.len() != 3 {
        return Err(RuntimeError {
            message: format!(
                "server.{}() expects 2 arguments (pattern, handler), got {}.",
                method_name,
                args.len().saturating_sub(1)
            ),
            line,
            column,
        });
    }
    let server = extract_http_server_receiver(&args[0], method_name, line, column)?;
    let pattern = match &args[1] {
        Value::String(s) => s.as_str(),
        other => {
            return Err(RuntimeError {
                message: format!(
                    "server.{}() expects a String path pattern, found {}.",
                    method_name,
                    other.type_name()
                ),
                line,
                column,
            })
        }
    };
    ensure_callable(&args[2], &format!("server.{}", method_name), line, column)?;
    server.add_route(http_method, pattern, args[2].clone(), line, column)?;
    Ok(Value::HttpServer(server))
}

fn expect_http_status(
    val: &Value,
    fn_name: &str,
    line: usize,
    column: usize,
) -> Result<u16, RuntimeError> {
    let code = expect_int(val, fn_name, line, column)?;
    if !(100..=599).contains(&code) {
        return Err(RuntimeError {
            message: format!(
                "{}() status code must be between 100 and 599, got {}.",
                fn_name, code
            ),
            line,
            column,
        });
    }
    Ok(code as u16)
}

fn extract_headers_dict(
    val: &Value,
    fn_name: &str,
    line: usize,
    column: usize,
) -> Result<Vec<(String, Value)>, RuntimeError> {
    match val {
        Value::Dict(d) => Ok(d.borrow().clone()),
        other => Err(RuntimeError {
            message: format!(
                "{}() expects a Dict for headers, found {}.",
                fn_name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

fn build_http_helper_response(
    args: &[Value],
    fn_name: &str,
    content_type: &str,
    as_json: bool,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    if args.is_empty() || args.len() > 3 {
        return Err(RuntimeError {
            message: format!(
                "{}() expects 1 to 3 arguments ([status, ]body[, headers]), got {}.",
                fn_name,
                args.len()
            ),
            line,
            column,
        });
    }
    let (status, body_val, extra_headers) = if args.len() == 1 {
        (200u16, &args[0], Vec::new())
    } else {
        let st = expect_http_status(&args[0], fn_name, line, column)?;
        let hdrs = if args.len() == 3 {
            extract_headers_dict(&args[2], fn_name, line, column)?
        } else {
            Vec::new()
        };
        (st, &args[1], hdrs)
    };

    let body_str = if as_json {
        json::stringify(body_val).map_err(|msg| RuntimeError {
            message: format!("{}() JSON serialization failed: {}", fn_name, msg),
            line,
            column,
        })?
    } else {
        body_val.to_string()
    };

    let mut headers = extra_headers;
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        headers.push((
            "Content-Type".to_string(),
            Value::String(content_type.to_string()),
        ));
    }

    Ok(Value::new_dict(vec![
        ("status".to_string(), Value::Number(status as f64)),
        ("headers".to_string(), Value::new_dict(headers)),
        ("body".to_string(), Value::String(body_str)),
    ]))
}

fn extract_db_receiver_only(
    args: &[Value],
    method_name: &str,
    line: usize,
    column: usize,
) -> Result<Rc<DatabaseHandle>, RuntimeError> {
    if args.len() != 1 {
        return Err(RuntimeError {
            message: format!(
                "db.{}() expects 0 arguments, got {}.",
                method_name,
                args.len().saturating_sub(1)
            ),
            line,
            column,
        });
    }
    match &args[0] {
        Value::Database(db) => Ok(Rc::clone(db)),
        other => Err(RuntimeError {
            message: format!(
                "db.{}() requires a Database receiver, found {}.",
                method_name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

fn extract_db_sql_args(
    args: &[Value],
    method_name: &str,
    line: usize,
    column: usize,
) -> Result<(Rc<DatabaseHandle>, String, Vec<Value>), RuntimeError> {
    if args.len() < 2 || args.len() > 3 {
        return Err(RuntimeError {
            message: format!(
                "db.{}() expects 1 or 2 arguments (sql[, params]), got {}.",
                method_name,
                args.len().saturating_sub(1)
            ),
            line,
            column,
        });
    }
    let db = match &args[0] {
        Value::Database(db) => Rc::clone(db),
        other => {
            return Err(RuntimeError {
                message: format!(
                    "db.{}() requires a Database receiver, found {}.",
                    method_name,
                    other.type_name()
                ),
                line,
                column,
            })
        }
    };
    let sql = match &args[1] {
        Value::String(s) => s.clone(),
        other => {
            return Err(RuntimeError {
                message: format!(
                    "db.{}() expects a String SQL statement as first argument, found {}.",
                    method_name,
                    other.type_name()
                ),
                line,
                column,
            })
        }
    };
    let params = if args.len() == 3 {
        match &args[2] {
            Value::List(items) => items.borrow().clone(),
            Value::Tuple(items) => items.as_ref().clone(),
            other => {
                return Err(RuntimeError {
                    message: format!(
                        "db.{}() expects a List or Tuple of query parameters as second argument, found {}.",
                        method_name,
                        other.type_name()
                    ),
                    line,
                    column,
                })
            }
        }
    } else {
        Vec::new()
    };
    Ok((db, sql, params))
}

pub fn parse_http_serve_args(
    args: &[Value],
    line: usize,
    column: usize,
) -> Result<(String, Value, Option<usize>), RuntimeError> {
    let err = |message: String| RuntimeError {
        message,
        line,
        column,
    };
    if args.len() < 2 || args.len() > 3 {
        return Err(err(format!(
            "http_serve() expects 2 or 3 arguments (addr, handler[, max_requests]), got {}.",
            args.len()
        )));
    }
    let addr = match &args[0] {
        Value::String(s) => s.clone(),
        other => {
            return Err(err(format!(
                "http_serve() expects a String address as first argument, found {}.",
                other.type_name()
            )))
        }
    };
    let handler = args[1].clone();
    let max_requests = if args.len() == 3 {
        let n = expect_int(&args[2], "http_serve", line, column)?;
        if n < 1 {
            return Err(err("http_serve() max_requests must be >= 1.".to_string()));
        }
        Some(n as usize)
    } else {
        None
    };
    Ok((addr, handler, max_requests))
}

fn clamp_slice_bounds(len: usize, start_raw: i64, end_raw: i64) -> (usize, usize) {
    let len_i = len as i64;
    let norm = |idx: i64| -> usize {
        let adjusted = if idx < 0 { len_i + idx } else { idx };
        adjusted.clamp(0, len_i) as usize
    };
    let start = norm(start_raw);
    let end = norm(end_raw);
    if start >= end {
        (start, start)
    } else {
        (start, end)
    }
}

fn expect_int(
    value: &Value,
    fn_name: &str,
    line: usize,
    column: usize,
) -> Result<i64, RuntimeError> {
    match value {
        Value::Number(n) if n.is_finite() && n.fract() == 0.0 => Ok(*n as i64),
        Value::Number(_) => Err(RuntimeError {
            message: format!("{}() requires integer arguments.", fn_name),
            line,
            column,
        }),
        other => Err(RuntimeError {
            message: format!(
                "{}() requires integer Number arguments, found {}.",
                fn_name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

fn eval_extremum(
    name: &str,
    args: &[Value],
    is_min: bool,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    let err = |message: String| RuntimeError {
        message,
        line,
        column,
    };

    let items: Vec<Value> = match args {
        [] => return Err(err(format!("{}() expects at least 1 argument.", name))),
        [Value::List(list)] => {
            let borrowed = list.borrow();
            if borrowed.is_empty() {
                return Err(err(format!("{}() argument list is empty.", name)));
            }
            borrowed.clone()
        }
        [Value::Tuple(tuple)] => {
            if tuple.is_empty() {
                return Err(err(format!("{}() argument tuple is empty.", name)));
            }
            tuple.as_ref().clone()
        }
        [single] => return Ok(single.clone()),
        many => many.to_vec(),
    };

    let mut best = items[0].clone();
    for item in &items[1..] {
        let is_better = match (&best, item) {
            (Value::Number(b), Value::Number(x)) => {
                if is_min {
                    x < b
                } else {
                    x > b
                }
            }
            (Value::String(b), Value::String(x)) => {
                if is_min {
                    x < b
                } else {
                    x > b
                }
            }
            (b, x) => {
                return Err(err(format!(
                    "{}() cannot compare {} and {}.",
                    name,
                    b.type_name(),
                    x.type_name()
                )))
            }
        };
        if is_better {
            best = item.clone();
        }
    }
    Ok(best)
}
