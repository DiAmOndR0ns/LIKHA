use std::cell::RefCell;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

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

impl Drop for DatabaseHandle {
    fn drop(&mut self) {
        self.close();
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

        // Harden SQLite defaults: enforce foreign keys, set a 5s busy timeout to handle
        // concurrent access gracefully, and enable WAL mode on file-backed databases.
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;");
        if normalized != ":memory:" {
            let _ = conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;");
        }

        Ok(Self {
            path: normalized,
            conn: RefCell::new(Some(conn)),
        })
    }

    pub fn is_open(&self) -> bool {
        self.conn.borrow().is_some()
    }

    pub fn set_busy_timeout(
        &self,
        ms: u64,
        line: usize,
        column: usize,
    ) -> Result<(), RuntimeError> {
        let guard = self.conn.borrow();
        let conn = require_open(&guard, line, column)?;
        conn.execute_batch(&format!("PRAGMA busy_timeout = {};", ms))
            .map_err(|err| RuntimeError {
                message: format!("Database set_busy_timeout error: {}", err),
                line,
                column,
            })
    }

    pub fn checkpoint(&self, line: usize, column: usize) -> Result<(), RuntimeError> {
        let guard = self.conn.borrow();
        let conn = require_open(&guard, line, column)?;
        if self.path != ":memory:" {
            conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);")
                .map_err(|err| RuntimeError {
                    message: format!("Database checkpoint error: {}", err),
                    line,
                    column,
                })?;
        }
        Ok(())
    }

    pub fn close(&self) {
        let mut guard = self.conn.borrow_mut();
        if let Some(conn) = guard.take() {
            if self.path != ":memory:" {
                let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
            }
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

    /// Executes a query and returns the first column of the first row (or `Value::Null` if empty).
    pub fn scalar(
        &self,
        sql: &str,
        params: &[Value],
        line: usize,
        column: usize,
    ) -> Result<Value, RuntimeError> {
        let row = self.query_one(sql, params, line, column)?;
        match row {
            Value::Dict(entries) => Ok(entries
                .borrow()
                .first()
                .map(|(_, v)| v.clone())
                .unwrap_or(Value::Null)),
            _ => Ok(Value::Null),
        }
    }

    /// Returns a List of user-defined SQLite table names in alphabetical order.
    pub fn tables(&self, line: usize, column: usize) -> Result<Value, RuntimeError> {
        let rows = self.query(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name ASC",
            &[],
            line,
            column,
        )?;
        let mut names = Vec::new();
        if let Value::List(list) = rows {
            for row in list.borrow().iter() {
                if let Value::Dict(d) = row {
                    if let Some((_, val)) = d.borrow().iter().find(|(k, _)| k == "name") {
                        names.push(val.clone());
                    }
                }
            }
        }
        Ok(Value::new_list(names))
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
        conn.execute_batch("ROLLBACK;").map_err(|err| RuntimeError {
            message: format!("Database rollback error: {}", err),
            line,
            column,
        })
    }

    /// Runs ordered, idempotent schema migrations inside transactions and records them
    /// in `_likha_migrations`. Each item is a Dict: `{"version": Number, "name": String, "sql": String}`.
    pub fn migrate(
        &self,
        migrations: &[Value],
        line: usize,
        column: usize,
    ) -> Result<Value, RuntimeError> {
        let guard = self.conn.borrow();
        let conn = require_open(&guard, line, column)?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS _likha_migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at INTEGER NOT NULL
            );",
        )
        .map_err(|err| RuntimeError {
            message: format!("Database migrate init error: {}", err),
            line,
            column,
        })?;

        let mut parsed: Vec<(i64, String, String)> = Vec::with_capacity(migrations.len());
        for (idx, item) in migrations.iter().enumerate() {
            let Value::Dict(d) = item else {
                return Err(RuntimeError {
                    message: format!(
                        "db.migrate() entry {} must be a Dict {{\"version\", \"name\", \"sql\"}}, found {}.",
                        idx,
                        item.type_name()
                    ),
                    line,
                    column,
                });
            };
            let borrowed = d.borrow();
            let version = match borrowed
                .iter()
                .find(|(k, _)| k == "version")
                .map(|(_, v)| v)
            {
                Some(Value::Number(n)) if n.is_finite() && n.fract() == 0.0 && *n >= 1.0 => {
                    *n as i64
                }
                _ => {
                    return Err(RuntimeError {
                        message: format!(
                            "db.migrate() entry {} requires positive integer 'version'.",
                            idx
                        ),
                        line,
                        column,
                    })
                }
            };
            let name = match borrowed.iter().find(|(k, _)| k == "name").map(|(_, v)| v) {
                Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
                _ => {
                    return Err(RuntimeError {
                        message: format!(
                            "db.migrate() entry {} requires non-empty string 'name'.",
                            idx
                        ),
                        line,
                        column,
                    })
                }
            };
            let sql = match borrowed.iter().find(|(k, _)| k == "sql").map(|(_, v)| v) {
                Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
                _ => {
                    return Err(RuntimeError {
                        message: format!(
                            "db.migrate() entry {} requires non-empty string 'sql'.",
                            idx
                        ),
                        line,
                        column,
                    })
                }
            };
            parsed.push((version, name, sql));
        }

        parsed.sort_by_key(|(v, _, _)| *v);
        for pair in parsed.windows(2) {
            if pair[0].0 == pair[1].0 {
                return Err(RuntimeError {
                    message: format!(
                        "db.migrate() contains duplicate migration version {}.",
                        pair[0].0
                    ),
                    line,
                    column,
                });
            }
        }

        let mut applied_now: Vec<Value> = Vec::new();
        for (version, name, sql) in parsed {
            let already_applied: bool = conn
                .query_row(
                    "SELECT 1 FROM _likha_migrations WHERE version = ?1",
                    [version],
                    |_| Ok(()),
                )
                .is_ok();
            if already_applied {
                continue;
            }

            conn.execute_batch("BEGIN IMMEDIATE;")
                .map_err(|err| RuntimeError {
                    message: format!("Migration {} begin error: {}", version, err),
                    line,
                    column,
                })?;

            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            let exec_res = conn.execute_batch(&sql).and_then(|_| {
                conn.execute(
                    "INSERT INTO _likha_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
                    rusqlite::params![version, name, now],
                )
                .map(|_| ())
            });

            match exec_res {
                Ok(()) => {
                    conn.execute_batch("COMMIT;").map_err(|err| RuntimeError {
                        message: format!("Migration {} commit error: {}", version, err),
                        line,
                        column,
                    })?;
                    applied_now.push(Value::Number(version as f64));
                }
                Err(err) => {
                    let _ = conn.execute_batch("ROLLBACK;");
                    return Err(RuntimeError {
                        message: format!("Migration {} ('{}') failed: {}", version, name, err),
                        line,
                        column,
                    });
                }
            }
        }

        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM _likha_migrations", [], |r| r.get(0))
            .unwrap_or(0);

        Ok(Value::new_dict(vec![
            ("applied".to_string(), Value::new_list(applied_now)),
            ("total".to_string(), Value::Number(total as f64)),
        ]))
    }
}

fn require_open(
    guard: &Option<Connection>,
    line: usize,
    column: usize,
) -> Result<&Connection, RuntimeError> {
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
            assert!(borrowed
                .iter()
                .any(|(k, v)| k == "changes" && *v == Value::Number(1.0)));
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
