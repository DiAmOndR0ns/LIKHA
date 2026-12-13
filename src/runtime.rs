use std::io::{BufRead, Write};

use crate::ast::{BinaryOp, UnaryOp};
use crate::interpreter::RuntimeError;
use crate::value::{Builtin, Value};

const MAX_RANGE_LEN: usize = 1_000_000;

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
            (Value::String(a), Value::String(b)) => Ok(Value::String(format!("{}{}", a, b))),
            (Value::List(a), Value::List(b)) => {
                let mut combined = a.borrow().clone();
                combined.extend(b.borrow().iter().cloned());
                Ok(Value::new_list(combined))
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
            (Value::Number(_), Value::Number(b)) if b == 0.0 => Err(RuntimeError {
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
            (Value::Number(_), Value::Number(b)) if b == 0.0 => Err(RuntimeError {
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

pub fn make_iterable_items(
    value: Value,
    line: usize,
    column: usize,
) -> Result<Vec<Value>, RuntimeError> {
    match value {
        Value::List(items) => Ok(items.borrow().clone()),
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
                return Err(err(format!("len() expects 1 argument, got {}.", args.len())));
            }
            match &args[0] {
                Value::String(s) => Ok(Value::Number(s.chars().count() as f64)),
                Value::List(items) => Ok(Value::Number(items.borrow().len() as f64)),
                Value::Dict(entries) => Ok(Value::Number(entries.borrow().len() as f64)),
                other => Err(err(format!(
                    "len() does not support type {}.",
                    other.type_name()
                ))),
            }
        }
        Builtin::Str => {
            if args.len() != 1 {
                return Err(err(format!("str() expects 1 argument, got {}.", args.len())));
            }
            Ok(Value::String(args[0].to_string()))
        }
        Builtin::Num => {
            if args.len() != 1 {
                return Err(err(format!("num() expects 1 argument, got {}.", args.len())));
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
                n => {
                    return Err(err(format!(
                        "range() expects 1 to 3 arguments, got {}.",
                        n
                    )))
                }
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
                return Err(err(format!("pop() expects 1 argument, got {}.", args.len())));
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
                return Err(err(format!("keys() expects 1 argument, got {}.", args.len())));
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
                (l, r) => Err(err(format!(
                    "join() expects (List, String), found ({}, {}).",
                    l.type_name(),
                    r.type_name()
                ))),
            }
        }
        Builtin::Abs => {
            if args.len() != 1 {
                return Err(err(format!("abs() expects 1 argument, got {}.", args.len())));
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
