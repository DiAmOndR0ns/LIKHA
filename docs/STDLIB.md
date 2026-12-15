# Likha Standard Library Reference (`v2.0.0`)

All standard-library modules and built-ins behave identically across the **Tree-Walk Interpreter**, **Stack Bytecode VM**, and **Standalone Native Executables**.

---

## 1. Global Built-In Functions

| Category | Functions |
|---|---|
| Core & Types | `len(x)`, `str(x)`, `num(x)`, `type_of(x)`, `is_instance(obj, Class)`, `tuple(seq)`, `list(seq)` |
| Collections | `range([start,] stop[, step])`, `push(list, x)`, `pop(list)`, `keys(d)`, `values(d)`, `items(d)`, `remove(c, k)`, `enumerate(seq)` |
| Strings & Math | `split(s, sep)`, `join(list, sep)`, `slice(s_or_list, start, end)`, `trim(s)`, `upper(s)`, `lower(s)`, `replace(s, from, to)`, `abs(x)`, `min(...)`, `max(...)` |
| JSON | `json_parse(text)`, `json_stringify(val)` |
| Filesystem & OS | `read_file(p)`, `write_file(p, s)`, `file_exists(p)`, `delete_file(p)`, `cwd()`, `list_dir(p)`, `make_dir(p)`, `args()`, `env_get(k)`, `env_require(k)`, `env_load([path])`, `time_ms()`, `sleep(ms)`, `shell(cmd)`, `input([prompt])` |
| Low-Level HTTP | `http_serve(addr, handler[, max_requests])` |

---

## 2. Native Modules (`import <name>`)

### `import database` (Bundled SQLite 3)
```python
import database

let db = database.connect("sqlite://data/app.db")
db.set_busy_timeout(5000)
db.migrate([
    {
        "version": 1,
        "name": "init_users",
        "sql": """
            CREATE TABLE IF NOT EXISTS users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL
            );
        """,
    },
])
db.execute("INSERT INTO users (name) VALUES (?)", ["Romar"])
let rows = db.query("SELECT * FROM users")
let first = db.query_one("SELECT * FROM users WHERE id = ?", [1])
let count = db.scalar("SELECT COUNT(*) FROM users")
let table_names = db.tables()
db.checkpoint()
db.close()
```
Also provides `db.begin()`, `db.commit()`, `db.rollback()`, `db.last_insert_id()`, `db.is_open()`, and `db.path`. File-backed databases enable WAL mode and `PRAGMA foreign_keys = ON` automatically.

### `import http` (Hardened HTTP/1.1 Server & Client)
- **Server:** `http.create_server()`, `app.get/post/put/patch/delete(pattern, handler)`, `app.route(method, pattern, handler)`, `app.use(before_fn)`, `app.after(after_fn)`, `app.not_found(handler)`, `app.enable_cors([origin])`, `app.enable_security_headers()`, `app.set_max_body_size(bytes)`, `app.set_timeout(ms)`, `app.set_max_concurrent(n)`, `app.routes()`, `app.start(port_or_addr[, max_requests])`, `app.stop()`.
- **Responses:** `http.json(status, data[, headers])`, `http.text(status, text[, headers])`, `http.html(status, html[, headers])`, `http.response(status, body[, headers])`.
- **Client:** `http.get(url[, headers])`, `http.post(url, body[, headers])`, `http.put(url, body[, headers])`, `http.patch(url, body[, headers])`, `http.delete(url[, headers])`, `http.request(method, url[, body, headers])`.

### `import crypto` (Pure-Rust Cryptography)
- `crypto.sha256(text)` / `crypto.hmac_sha256(secret, message)`
- `crypto.random_hex([num_bytes])`
- `crypto.hash_password(password)` / `crypto.verify_password(password, hash)` (salted 10,000-iteration PBKDF2-HMAC-SHA256)
- `crypto.jwt_sign(payload, secret[, ttl_seconds])` / `crypto.jwt_verify(token, secret)` (HS256, validates `exp` & `nbf`)
- `crypto.constant_time_eq(a, b)`

### `import logging` (Structured Logging with Secret Redaction)
- `logging.set_level("debug" | "info" | "warn" | "error")`
- `logging.set_format("text" | "json")`
- `logging.debug(msg[, fields])`, `logging.info(msg[, fields])`, `logging.warn(msg[, fields])`, `logging.error(msg[, fields])`
- Sensitive keys (`password`, `secret`, `token`, `authorization`, `api_key`, `jwt`, `cookie`) are automatically redacted to `"[REDACTED]"`.

### `import datetime` (UTC Dates & Timestamps)
- `datetime.now()`, `datetime.now_ms()`, `datetime.now_iso()`
- `datetime.format_iso(unix_secs)`, `datetime.parse_iso(iso_str)` (supports `Z` and `±HH:MM` offsets)
- `datetime.parts(unix_secs)` → `{"year", "month", "day", "hour", "minute", "second", "weekday"}`
- `datetime.from_parts(year, month, day[, hour, minute, second])`
- `datetime.add_seconds(ts, delta)`, `datetime.diff_seconds(ts_a, ts_b)`

### `import path` (Cross-Platform Paths)
- `path.join(...)`, `path.normalize(p)`, `path.basename(p)`, `path.dirname(p)`, `path.extension(p)`, `path.stem(p)`, `path.is_abs(p)`, `path.resolve(p)`, `path.exists(p)`, `path.is_file(p)`, `path.is_dir(p)`

### `import collections` (Sequence & Set Utilities)
- `collections.unique(list)`, `collections.sort(list[, reverse])`, `collections.reverse(seq)`, `collections.flatten(list)`, `collections.chunk(list, size)`, `collections.zip(a, b)`, `collections.counter(list)`, `collections.merge(dict_a, dict_b)`, `collections.set_union(a, b)`, `collections.set_intersect(a, b)`, `collections.set_diff(a, b)`

### `import testing` (Assertions for `likha test`)
- `testing.assert(cond[, msg])`, `testing.assert_eq(actual, expected[, msg])`, `testing.assert_ne(actual, unexpected[, msg])`, `testing.assert_contains(haystack, needle[, msg])`, `testing.fail(msg)`
