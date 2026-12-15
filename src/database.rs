use std::cell::RefCell;
use std::fmt;

use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params_from_iter, Connection};

use crate::interpreter::RuntimeError;
use crate::value::Value;

/// Runtime handle to an open (or closed) SQLite database connection.
pub struct DatabaseHandle {
    pub path: String,
    conn: RefCell<Option<Connection>>,
}

impl fmt::Debug for DatabaseHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = if self.is_open() { "open" } else { "closed" };
        write!(f, "<database sqlite:{} ({})>", self.path, state)
    }
}

impl PartialEq for DatabaseHandle {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl DatabaseHandle {
    /// Opens a SQLite connection from a URI or file path.
    /// Supported forms:
    /// - `"sqlite://students.db"` / `"sqlite:///abs/path.db"`
    /// - `"sqlite://:memory:"` / `":memory:"`
    /// - `"students.db"` / `"data/students.db"`
    pub fn connect(target: &str, line: usize, column: usize) -> Result<Self, RuntimeError> {
        let normalized = parse_sqlite_target(target, line, column)?;

        let conn = if normalized == ":memory:" {
            Connection::open_in_memory()
        } else {
            Connection::open(&normalized)
        }
        .map_err(|err| RuntimeError {
            message: format!("Database connect failed for '{}': {}", target, err),
            line,
            column,
        })?;

        // Enable foreign keys by default for relational integrity.
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");

        Ok(Self {
            path: normalized,
            conn: RefCell::new(Some(conn)),
        })
    }

    pub fn is_open(&self) -> bool {
        self.conn.borrow().is_some()
    }

    pub fn close(&self) {
        let mut guard = self.conn.borrow_mut();
        if let Some(conn) = guard.take() {
            let _ = conn.close();
        }
    }

    pub fn last_insert_id(&self, line: usize, column: usize) -> Result<f64, RuntimeError> {
        let guard = self.conn.borrow();
        let conn = require_open(&guard, line, column)?;
        Ok(conn.last_insert_rowid() as f64)
    }

    /// Executes a SQL statement (DDL/INSERT/UPDATE/DELETE) with optional positional parameters.
    /// Returns a dict: `{"changes": <Number>, "last_insert_id": <Number>}`.
    pub fn execute(
        &self,
        sql: &str,
        params: &[Value],
        line: usize,
        column: usize,
    ) -> Result<Value, RuntimeError> {
        let guard = self.conn.borrow();
        let conn = require_open(&guard, line, column)?;

        let sql_params = convert_params(params, line, column)?;
        let changes = conn
            .execute(sql, params_from_iter(sql_params.iter()))
            .map_err(|err| RuntimeError {
                message: format!("Database execute error: {}", err),
                line,
                column,
            })?;
        let last_id = conn.last_insert_rowid();

        Ok(Value::new_dict(vec![
            ("changes".to_string(), Value::Number(changes as f64)),
            ("last_insert_id".to_string(), Value::Number(last_id as f64)),
        ]))
    }

    /// Executes a SELECT (or RETURNING) query with optional positional parameters.
    /// Returns a `Value::List` of `Value::Dict` rows preserving column order.
    pub fn query(
        &self,
        sql: &str,
        params: &[Value],
        line: usize,
        column: usize,
    ) -> Result<Value, RuntimeError> {
        let guard = self.conn.borrow();
        let conn = require_open(&guard, line, column)?;

        let sql_params = convert_params(params, line, column)?;
        let mut stmt = conn.prepare(sql).map_err(|err| RuntimeError {
            message: format!("Database query prepare error: {}", err),
            line,
            column,
        })?;

        let col_names: Vec<String> = stmt
            .column_names()
            .into_iter()
            .map(|s| s.to_string())
            .collect();
        let col_count = col_names.len();

        let mut rows = stmt
            .query(params_from_iter(sql_params.iter()))
            .map_err(|err| RuntimeError {
                message: format!("Database query error: {}", err),
                line,
                column,
            })?;

        let mut results = Vec::new();
        while let Some(row) = rows.next().map_err(|err| RuntimeError {
            message: format!("Database row fetch error: {}", err),
            line,
            column,
        })? {
            let mut entries = Vec::with_capacity(col_count);
            for (idx, name) in col_names.iter().enumerate() {
                let raw = row.get_ref(idx).map_err(|err| RuntimeError {
                    message: format!("Database column '{}' read error: {}", name, err),
                    line,
                    column,
                })?;
                entries.push((name.clone(), sql_value_ref_to_likha(raw)));
            }
            results.push(Value::new_dict(entries));
        }

        Ok(Value::new_list(results))
    }

    /// Executes a query and returns the first row as a `Value::Dict`, or `Value::Null` if empty.
    pub fn query_one(
        &self,
        sql: &str,
        params: &[Value],
        line: usize,
        column: usize,
    ) -> Result<Value, RuntimeError> {
        let list_val = self.query(sql, params, line, column)?;
        match list_val {
            Value::List(items) => {
                let mut borrowed = items.borrow_mut();
                if borrowed.is_empty() {
                    Ok(Value::Null)
                } else {
                    Ok(borrowed.remove(0))
                }
            }
            _ => Ok(Value::Null),
        }
    }

    pub fn begin(&self, line: usize, column: usize) -> Result<(), RuntimeError> {
        let guard = self.conn.borrow();
        let conn = require_open(&guard, line, column)?;
        conn.execute_batch("BEGIN TRANSACTION;")
            .map_err(|err| RuntimeError {
                message: format!("Database begin transaction error: {}", err),
                line,
                column,
            })
    }

    pub fn commit(&self, line: usize, column: usize) -> Result<(), RuntimeError> {
        let guard = self.conn.borrow();
        let conn = require_open(&guard, line, column)?;
        conn.execute_batch("COMMIT;").map_err(|err| RuntimeError {
            message: format!("Database commit error: {}", err),
            line,
            column,
        })
    }

    pub fn rollback(&self, line: usize, column: usize) -> Result<(), RuntimeError> {
        let guard = self.conn.borrow();
        let conn = require_open(&guard, line, column)?;
        conn.execute_batch("ROLLBACK;")
            .map_err(|err| RuntimeError {
                message: format!("Database rollback error: {}", err),
                line,
                column,
            })
    }
}

fn require_open<'a>(
    guard: &'a Option<Connection>,
    line: usize,
    column: usize,
) -> Result<&'a Connection, RuntimeError> {
    guard.as_ref().ok_or_else(|| RuntimeError {
        message: "Database connection is closed.".to_string(),
        line,
        column,
    })
}

fn parse_sqlite_target(target: &str, line: usize, column: usize) -> Result<String, RuntimeError> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err(RuntimeError {
            message: "Database connection path cannot be empty.".to_string(),
            line,
            column,
        });
    }

    if let Some(rest) = trimmed.strip_prefix("sqlite://") {
        if rest.is_empty() {
            return Err(RuntimeError {
                message: "Expected database path after 'sqlite://'.".to_string(),
                line,
                column,
            });
        }
        return Ok(rest.to_string());
    }

    if trimmed.contains("://") {
        return Err(RuntimeError {
            message: format!(
                "Unsupported database scheme in '{}'. Only 'sqlite://' is currently supported.",
                trimmed
            ),
            line,
            column,
        });
    }

    Ok(trimmed.to_string())
}

fn convert_params(
    params: &[Value],
    line: usize,
    column: usize,
) -> Result<Vec<SqlValue>, RuntimeError> {
    let mut out = Vec::with_capacity(params.len());
    for (idx, val) in params.iter().enumerate() {
        let sql_val = match val {
            Value::Null => SqlValue::Null,
            Value::Bool(b) => SqlValue::Integer(if *b { 1 } else { 0 }),
            Value::Number(n) => {
                if !n.is_finite() {
                    return Err(RuntimeError {
                        message: format!(
                            "Database parameter {} cannot be NaN or Infinity.",
                            idx + 1
                        ),
                        line,
                        column,
                    });
                }
                if n.fract() == 0.0 && *n >= (i64::MIN as f64) && *n <= (i64::MAX as f64) {
                    SqlValue::Integer(*n as i64)
                } else {
                    SqlValue::Real(*n)
                }
            }
            Value::String(s) => SqlValue::Text(s.clone()),
            other => {
                return Err(RuntimeError {
                    message: format!(
                        "Unsupported SQL parameter {} of type {} (expected Number, String, Boolean, or Null).",
                        idx + 1,
                        other.type_name()
                    ),
                    line,
                    column,
                })
            }
        };
        out.push(sql_val);
    }
    Ok(out)
}

fn sql_value_ref_to_likha(val: ValueRef<'_>) -> Value {
    match val {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Number(i as f64),
        ValueRef::Real(r) => Value::Number(r),
        ValueRef::Text(bytes) => Value::String(String::from_utf8_lossy(bytes).to_string()),
        ValueRef::Blob(bytes) => {
            Value::new_list(bytes.iter().map(|&b| Value::Number(b as f64)).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_in_memory_crud_and_transactions() {
        let db = DatabaseHandle::connect("sqlite://:memory:", 1, 1).expect("connect failed");
        assert!(db.is_open());

        db.execute(
            "CREATE TABLE students (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, gpa REAL)",
            &[],
            1,
            1,
        )
        .expect("create table failed");

        let ins = db
            .execute(
                "INSERT INTO students (name, gpa) VALUES (?, ?)",
                &[Value::String("Romar".into()), Value::Number(1.25)],
                1,
                1,
            )
            .expect("insert failed");
        if let Value::Dict(d) = ins {
            let borrowed = d.borrow();
            assert!(borrowed.iter().any(|(k, v)| k == "changes" && *v == Value::Number(1.0)));
            assert!(borrowed
                .iter()
                .any(|(k, v)| k == "last_insert_id" && *v == Value::Number(1.0)));
        } else {
            panic!("expected dict from execute");
        }

        // Transaction rollback test
        db.begin(1, 1).unwrap();
        db.execute(
            "INSERT INTO students (name, gpa) VALUES (?, ?)",
            &[Value::String("RolledBack".into()), Value::Number(2.0)],
            1,
            1,
        )
        .unwrap();
        db.rollback(1, 1).unwrap();

        let rows = db
            .query("SELECT id, name, gpa FROM students ORDER BY id", &[], 1, 1)
            .expect("query failed");
        if let Value::List(list) = rows {
            assert_eq!(list.borrow().len(), 1);
        } else {
            panic!("expected list from query");
        }

        // Closed connection rejects queries cleanly
        db.close();
        assert!(!db.is_open());
        let err = db.query("SELECT 1", &[], 1, 1).unwrap_err();
        assert!(err.message.contains("closed"));
    }

    #[test]
    fn rejects_unsupported_uri_schemes() {
        let err = DatabaseHandle::connect("postgres://localhost/test", 1, 1).unwrap_err();
        assert!(err.message.contains("Unsupported database scheme"));
    }
}
