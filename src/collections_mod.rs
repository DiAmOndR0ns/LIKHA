//! General-purpose collections utilities native module (`import collections`).

use std::cmp::Ordering;

use crate::interpreter::RuntimeError;
use crate::value::Value;

fn extract_sequence(
    val: &Value,
    fn_name: &str,
    line: usize,
    column: usize,
) -> Result<Vec<Value>, RuntimeError> {
    match val {
        Value::List(items) => Ok(items.borrow().clone()),
        Value::Tuple(items) => Ok(items.as_ref().clone()),
        other => Err(RuntimeError {
            message: format!(
                "collections.{}() expects a List or Tuple, found {}.",
                fn_name,
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

pub fn unique(val: &Value, line: usize, column: usize) -> Result<Value, RuntimeError> {
    let items = extract_sequence(val, "unique", line, column)?;
    let mut out: Vec<Value> = Vec::new();
    for item in items {
        if !out.iter().any(|existing| existing == &item) {
            out.push(item);
        }
    }
    Ok(Value::new_list(out))
}

pub fn sort(
    val: &Value,
    reverse: bool,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    let mut items = extract_sequence(val, "sort", line, column)?;
    if items.len() <= 1 {
        return Ok(Value::new_list(items));
    }

    let first_is_num = matches!(items[0], Value::Number(_));
    let first_is_str = matches!(items[0], Value::String(_));
    if !first_is_num && !first_is_str {
        return Err(RuntimeError {
            message: format!(
                "collections.sort() supports Lists of Numbers or Strings, found {}.",
                items[0].type_name()
            ),
            line,
            column,
        });
    }

    for item in &items[1..] {
        let matches_kind = (first_is_num && matches!(item, Value::Number(_)))
            || (first_is_str && matches!(item, Value::String(_)));
        if !matches_kind {
            return Err(RuntimeError {
                message: format!(
                    "collections.sort() cannot compare {} with {}.",
                    items[0].type_name(),
                    item.type_name()
                ),
                line,
                column,
            });
        }
    }

    items.sort_by(|a, b| {
        let ord = match (a, b) {
            (Value::Number(x), Value::Number(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
            (Value::String(x), Value::String(y)) => x.cmp(y),
            _ => Ordering::Equal,
        };
        if reverse {
            ord.reverse()
        } else {
            ord
        }
    });

    Ok(Value::new_list(items))
}

pub fn reverse(val: &Value, line: usize, column: usize) -> Result<Value, RuntimeError> {
    match val {
        Value::List(items) => {
            let mut out = items.borrow().clone();
            out.reverse();
            Ok(Value::new_list(out))
        }
        Value::Tuple(items) => {
            let mut out = items.as_ref().clone();
            out.reverse();
            Ok(Value::new_list(out))
        }
        Value::String(s) => Ok(Value::String(s.chars().rev().collect())),
        other => Err(RuntimeError {
            message: format!(
                "collections.reverse() expects a List, Tuple, or String, found {}.",
                other.type_name()
            ),
            line,
            column,
        }),
    }
}

pub fn flatten(val: &Value, line: usize, column: usize) -> Result<Value, RuntimeError> {
    let items = extract_sequence(val, "flatten", line, column)?;
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::List(sub) => out.extend(sub.borrow().iter().cloned()),
            Value::Tuple(sub) => out.extend(sub.iter().cloned()),
            other => out.push(other),
        }
    }
    Ok(Value::new_list(out))
}

pub fn chunk(
    val: &Value,
    size: i64,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    if size < 1 {
        return Err(RuntimeError {
            message: "collections.chunk() size must be >= 1.".to_string(),
            line,
            column,
        });
    }
    let items = extract_sequence(val, "chunk", line, column)?;
    let step = size as usize;
    let chunks: Vec<Value> = items
        .chunks(step)
        .map(|slice| Value::new_list(slice.to_vec()))
        .collect();
    Ok(Value::new_list(chunks))
}

pub fn zip(a: &Value, b: &Value, line: usize, column: usize) -> Result<Value, RuntimeError> {
    let left = extract_sequence(a, "zip", line, column)?;
    let right = extract_sequence(b, "zip", line, column)?;
    let zipped: Vec<Value> = left
        .into_iter()
        .zip(right)
        .map(|(x, y)| Value::new_tuple(vec![x, y]))
        .collect();
    Ok(Value::new_list(zipped))
}

pub fn counter(val: &Value, line: usize, column: usize) -> Result<Value, RuntimeError> {
    let items = extract_sequence(val, "counter", line, column)?;
    let mut counts: Vec<(String, f64)> = Vec::new();
    for item in items {
        let key = item.to_string();
        if let Some((_, count)) = counts.iter_mut().find(|(k, _)| k == &key) {
            *count += 1.0;
        } else {
            counts.push((key, 1.0));
        }
    }
    let entries = counts
        .into_iter()
        .map(|(k, c)| (k, Value::Number(c)))
        .collect();
    Ok(Value::new_dict(entries))
}

pub fn merge(a: &Value, b: &Value, line: usize, column: usize) -> Result<Value, RuntimeError> {
    let (Value::Dict(da), Value::Dict(db)) = (a, b) else {
        return Err(RuntimeError {
            message: format!(
                "collections.merge() expects (Dict, Dict), found ({}, {}).",
                a.type_name(),
                b.type_name()
            ),
            line,
            column,
        });
    };
    let mut out = da.borrow().clone();
    for (k, v) in db.borrow().iter() {
        if let Some((_, existing)) = out.iter_mut().find(|(ek, _)| ek == k) {
            *existing = v.clone();
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    Ok(Value::new_dict(out))
}

pub fn set_union(a: &Value, b: &Value, line: usize, column: usize) -> Result<Value, RuntimeError> {
    let left = extract_sequence(a, "set_union", line, column)?;
    let right = extract_sequence(b, "set_union", line, column)?;
    let mut out = Vec::new();
    for item in left.into_iter().chain(right) {
        if !out.iter().any(|e| e == &item) {
            out.push(item);
        }
    }
    Ok(Value::new_list(out))
}

pub fn set_intersect(
    a: &Value,
    b: &Value,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    let left = extract_sequence(a, "set_intersect", line, column)?;
    let right = extract_sequence(b, "set_intersect", line, column)?;
    let mut out = Vec::new();
    for item in left {
        if right.iter().any(|r| r == &item) && !out.iter().any(|e| e == &item) {
            out.push(item);
        }
    }
    Ok(Value::new_list(out))
}

pub fn set_diff(a: &Value, b: &Value, line: usize, column: usize) -> Result<Value, RuntimeError> {
    let left = extract_sequence(a, "set_diff", line, column)?;
    let right = extract_sequence(b, "set_diff", line, column)?;
    let mut out = Vec::new();
    for item in left {
        if !right.iter().any(|r| r == &item) && !out.iter().any(|e| e == &item) {
            out.push(item);
        }
    }
    Ok(Value::new_list(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_sort_unique_chunk_and_set_ops() {
        let nums = Value::new_list(vec![
            Value::Number(3.0),
            Value::Number(1.0),
            Value::Number(2.0),
            Value::Number(1.0),
        ]);
        let sorted = sort(&nums, false, 1, 1).unwrap();
        assert_eq!(sorted.to_string(), "[1, 1, 2, 3]");
        let uniq = unique(&nums, 1, 1).unwrap();
        assert_eq!(uniq.to_string(), "[3, 1, 2]");
        let chunked = chunk(&uniq, 2, 1, 1).unwrap();
        assert_eq!(chunked.to_string(), "[[3, 1], [2]]");
    }
}
