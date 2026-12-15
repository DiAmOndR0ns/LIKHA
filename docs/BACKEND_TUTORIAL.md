# Backend Development Tutorial: Building a Secured REST API in Likha

This tutorial walks through building a production-ready SQLite + REST + JWT backend completely in Likha source code.

---

## Step 1: Scaffold the Project

```bash
likha init tasks-api
cd tasks-api
```

Likha generates a modular backend layout:
```text
tasks-api/
├── likha.toml
├── Dockerfile
├── config/database.src
├── src/
│   ├── main.src
│   ├── database.src
│   ├── students.src
│   └── routes.src
├── public/index.html
└── data/
```

---

## Step 2: Configure Environment & Structured Logging

Create a local `.env` (never commit `.env` to Git):
```env
JWT_SECRET=change-this-to-a-64-char-random-hex-secret
LOG_LEVEL=info
```

In `src/main.src`:
```python
import database
import http
import crypto
import logging
import datetime

if file_exists(".env"):
    env_load(".env")

let JWT_SECRET = env_require("JWT_SECRET")
logging.set_level(env_get("LOG_LEVEL") or "info")
logging.set_format("json")
```

---

## Step 3: Initialize SQLite with Transactional Migrations

```python
let db = database.connect("sqlite://data/tasks.db")
db.set_busy_timeout(5000)
db.migrate([
    {
        "version": 1,
        "name": "create_tasks",
        "sql": """
            CREATE TABLE IF NOT EXISTS tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL,
                done INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
        """,
    },
])
```

---

## Step 4: Harden the HTTP Server & Add Routes

```python
let app = http.create_server()
app.enable_cors("*")
app.enable_security_headers()
app.set_max_body_size(1048576)
app.set_timeout(5000)

fn list_tasks(req):
    let rows = db.query("SELECT id, title, done, created_at FROM tasks ORDER BY id DESC")
    return http.json(200, {"tasks": rows})

fn create_task(req):
    let body = req["json"]
    if body == null or !("title" in body):
        return http.json(400, {"error": "Missing required field 'title'"})
    let title = trim(str(body["title"]))
    if len(title) == 0:
        return http.json(400, {"error": "Title cannot be empty"})
    let now = datetime.now_iso()
    let info = db.execute(
        "INSERT INTO tasks (title, done, created_at) VALUES (?, 0, ?)",
        [title, now]
    )
    logging.info("task created", {"id": info["last_insert_id"], "title": title})
    return http.json(201, {"id": info["last_insert_id"], "title": title, "created_at": now})

fn delete_task(req):
    let info = db.execute("DELETE FROM tasks WHERE id = ?", [num(req["params"]["id"])])
    if info["changes"] == 0:
        return http.json(404, {"error": "Task not found"})
    return http.json(200, {"deleted": true})

app.get("/tasks", list_tasks)
app.post("/tasks", create_task)
app.delete("/tasks/:id", delete_task)

logging.info("tasks-api listening", {"addr": "127.0.0.1:8080"})
app.start(8080)
db.checkpoint()
db.close()
```

---

## Step 5: Check, Format, Test & Build a Standalone Binary

```bash
likha fmt
likha check
likha build --emit exe --release -o tasks-api.exe
```

For HTTPS reverse-proxy setup (Caddy/Nginx) and Docker deployment, see [DEPLOYMENT.md](../DEPLOYMENT.md).
For a full working example with a web UI, see `examples/student_api/`.
