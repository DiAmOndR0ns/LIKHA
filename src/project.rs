use std::fs;
use std::path::{Path, PathBuf};

pub const MANIFEST_FILE: &str = "likha.toml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectManifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub host: String,
    pub port: u16,
    pub database_uri: String,
}

impl ProjectManifest {
    pub fn load_from_dir(dir: &Path) -> Result<Option<Self>, String> {
        let path = dir.join(MANIFEST_FILE);
        if !path.exists() {
            return Ok(None);
        }
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("Could not read '{}': {}", path.display(), e))?;
        Self::parse(&content).map(Some)
    }

    pub fn parse(content: &str) -> Result<Self, String> {
        let mut name = String::new();
        let mut version = "0.1.0".to_string();
        let mut entry = "src/main.src".to_string();
        let mut host = "127.0.0.1".to_string();
        let mut port: u16 = 8080;
        let mut database_uri = "sqlite://data/app.db".to_string();

        let mut section = String::new();
        for (idx, raw_line) in content.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_string();
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                return Err(format!(
                    "Invalid likha.toml syntax on line {}: '{}'",
                    idx + 1,
                    line
                ));
            };
            let key = raw_key.trim();
            let val = strip_inline_comment(raw_val.trim());

            match (section.as_str(), key) {
                ("package" | "", "name") => name = parse_toml_string(val, idx + 1)?,
                ("package" | "", "version") => version = parse_toml_string(val, idx + 1)?,
                ("package" | "", "entry") => entry = parse_toml_string(val, idx + 1)?,
                ("server", "host") => host = parse_toml_string(val, idx + 1)?,
                ("server", "port") => {
                    port = val.trim_matches('"').parse::<u16>().map_err(|_| {
                        format!("Invalid port '{}' on line {} of likha.toml.", val, idx + 1)
                    })?;
                }
                ("database", "uri") => database_uri = parse_toml_string(val, idx + 1)?,
                _ => {}
            }
        }

        if name.trim().is_empty() {
            return Err("Missing required 'name' in [package] section of likha.toml.".to_string());
        }
        if entry.trim().is_empty() {
            return Err("Missing required 'entry' in [package] section of likha.toml.".to_string());
        }

        Ok(Self {
            name,
            version,
            entry,
            host,
            port,
            database_uri,
        })
    }
}

fn strip_inline_comment(raw: &str) -> &str {
    let mut in_quotes = false;
    for (i, ch) in raw.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == '#' && !in_quotes {
            return raw[..i].trim();
        }
    }
    raw.trim()
}

fn parse_toml_string(raw: &str, line_num: usize) -> Result<String, String> {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        Ok(raw[1..raw.len() - 1].to_string())
    } else {
        Err(format!(
            "Expected quoted string value on line {} of likha.toml, found '{}'.",
            line_num, raw
        ))
    }
}

#[derive(Debug)]
pub struct InitSummary {
    pub project_name: String,
    pub root_dir: PathBuf,
    pub created_files: Vec<String>,
}

/// Scaffolds a new modular Likha backend project (HTTP + SQLite REST API starter).
pub fn init_project(target_dir: &Path, explicit_name: Option<&str>) -> Result<InitSummary, String> {
    let project_name = match explicit_name {
        Some(n) if !n.trim().is_empty() => n.trim().to_string(),
        _ => target_dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && *s != ".")
            .map(str::to_string)
            .unwrap_or_else(|| "likha-app".to_string()),
    };

    if !is_valid_project_name(&project_name) {
        return Err(format!(
            "Invalid project name '{}'. Use letters, digits, '-' or '_'.",
            project_name
        ));
    }

    let manifest_path = target_dir.join(MANIFEST_FILE);
    if manifest_path.exists() {
        return Err(format!(
            "Cannot initialize project: '{}' already exists.",
            manifest_path.display()
        ));
    }

    for sub in ["src", "config", "data", "public"] {
        let dir = target_dir.join(sub);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Could not create directory '{}': {}", dir.display(), e))?;
    }

    let db_filename = format!("{}.db", project_name.replace('-', "_"));
    let files: Vec<(&str, String)> = vec![
        ("likha.toml", template_manifest(&project_name, &db_filename)),
        (".gitignore", template_gitignore()),
        ("Dockerfile", template_dockerfile(&project_name, &db_filename)),
        ("data/.gitkeep", String::new()),
        (
            "config/database.src",
            template_config_database(&db_filename),
        ),
        ("src/database.src", template_src_database()),
        ("src/students.src", template_src_students()),
        ("src/routes.src", template_src_routes(&project_name)),
        ("src/main.src", template_src_main(&project_name)),
        ("public/index.html", template_public_index(&project_name)),
    ];

    let mut created = Vec::with_capacity(files.len());
    for (rel, content) in files {
        let full = target_dir.join(rel);
        fs::write(&full, content)
            .map_err(|e| format!("Could not write '{}': {}", full.display(), e))?;
        created.push(rel.to_string());
    }

    Ok(InitSummary {
        project_name,
        root_dir: target_dir.to_path_buf(),
        created_files: created,
    })
}

fn is_valid_project_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn template_manifest(name: &str, db_file: &str) -> String {
    format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
entry = "src/main.src"

[server]
host = "127.0.0.1"
port = 8080

[database]
uri = "sqlite://data/{db_file}"
"#,
        name = name,
        db_file = db_file
    )
}

fn template_gitignore() -> String {
    "\
*.lbc
*.ll
*.exe
data/*.db
data/*.db-wal
data/*.db-shm
"
    .to_string()
}

fn template_dockerfile(project_name: &str, db_file: &str) -> String {
    format!(
        r#"# Deploy {project_name} anywhere (Docker / Railway / Render / Fly.io)
# Build: docker build -t {project_name} .
# Run:   docker run -p 8080:8080 -v {project_name}_data:/app/data {project_name}

FROM debian:bookworm-slim AS builder
RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates tar && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://raw.githubusercontent.com/DiAmOndR0ns/LIKHA/main/scripts/install.sh | sh

WORKDIR /app
COPY . .
RUN /root/.likha/bin/likha build --emit exe --release -o /app/{project_name}

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=builder /app/{project_name} /app/{project_name}
COPY --from=builder /app/public /app/public
RUN mkdir -p /app/data

ENV LIKHA_ADDR="0.0.0.0:8080"
ENV LIKHA_DB_URI="sqlite://data/{db_file}"
EXPOSE 8080

CMD ["/app/{project_name}"]
"#,
        project_name = project_name,
        db_file = db_file
    )
}

fn template_config_database(db_file: &str) -> String {
    format!(
        r#"# Application configuration (env vars override defaults)

fn get_db_uri():
    let custom = env_get("LIKHA_DB_URI")
    if custom != null and len(trim(custom)) > 0:
        return trim(custom)
    make_dir("data")
    return "sqlite://data/{db_file}"

fn get_server_addr():
    let custom_addr = env_get("LIKHA_ADDR")
    if custom_addr != null and len(trim(custom_addr)) > 0:
        return trim(custom_addr)
    let port = env_get("PORT")
    if port != null and len(trim(port)) > 0:
        return "127.0.0.1:" + trim(port)
    return "127.0.0.1:8080"

fn get_max_requests():
    let raw = env_get("LIKHA_MAX_REQUESTS")
    if raw == null or len(trim(raw)) == 0:
        return null
    try:
        let n = num(trim(raw))
        if n >= 1:
            return n
        return null
    catch err:
        return null
"#,
        db_file = db_file
    )
}

fn template_src_database() -> String {
    r#"# Database connection and schema initialization

import database

fn init_database(uri):
    let db = database.connect(uri)
    db.execute("""
        CREATE TABLE IF NOT EXISTS students (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            course TEXT NOT NULL,
            year_level INTEGER NOT NULL DEFAULT 1,
            gpa REAL NOT NULL DEFAULT 0.0
        )
    """)
    return db
"#
    .to_string()
}

fn template_src_students() -> String {
    r#"# Data access layer — parameterized SQLite CRUD

class StudentRepository:
    fn init(self, db):
        self.db = db

    fn find_all(self):
        return self.db.query("""
            SELECT id, name, course, year_level, gpa
            FROM students
            ORDER BY id ASC
        """)

    fn find_by_id(self, student_id):
        return self.db.query_one(
            """
            SELECT id, name, course, year_level, gpa
            FROM students
            WHERE id = ?
            """,
            [student_id]
        )

    fn create(self, name, course, year_level, gpa):
        let res = self.db.execute(
            """
            INSERT INTO students (name, course, year_level, gpa)
            VALUES (?, ?, ?, ?)
            """,
            [name, course, year_level, gpa]
        )
        return self.find_by_id(res["last_insert_id"])

    fn update(self, student_id, name, course, year_level, gpa):
        let res = self.db.execute(
            """
            UPDATE students
            SET name = ?, course = ?, year_level = ?, gpa = ?
            WHERE id = ?
            """,
            [name, course, year_level, gpa, student_id]
        )
        if res["changes"] == 0:
            return null
        return self.find_by_id(student_id)

    fn delete(self, student_id):
        let res = self.db.execute(
            "DELETE FROM students WHERE id = ?",
            [student_id]
        )
        return res["changes"] > 0
"#
    .to_string()
}

fn template_src_routes(project_name: &str) -> String {
    format!(
        r#"# HTTP routes and request validation

import http

fn parse_student_id(raw):
    try:
        let id = num(trim(raw))
        if id < 1 or id % 1 != 0:
            return null
        return id
    catch err:
        return null

fn validate_student_payload(req):
    let raw_body = trim(req["body"])
    if len(raw_body) == 0:
        return (null, "Request body cannot be empty.")

    let data = null
    try:
        data = json_parse(raw_body)
    catch err:
        return (null, "Invalid JSON body: " + err)

    if type_of(data) != "Dict":
        return (null, "Request body must be a JSON object.")

    if !("name" in data) or type_of(data["name"]) != "String":
        return (null, "Field 'name' is required and must be a string.")
    let name = trim(data["name"])
    if len(name) == 0:
        return (null, "Field 'name' cannot be empty.")

    if !("course" in data) or type_of(data["course"]) != "String":
        return (null, "Field 'course' is required and must be a string.")
    let course = trim(data["course"])
    if len(course) == 0:
        return (null, "Field 'course' cannot be empty.")

    let year_level = 1
    if "year_level" in data and data["year_level"] != null:
        if type_of(data["year_level"]) != "Number":
            return (null, "Field 'year_level' must be a number.")
        let yr = data["year_level"]
        if yr < 1 or yr > 6 or yr % 1 != 0:
            return (null, "Field 'year_level' must be an integer between 1 and 6.")
        year_level = yr

    let gpa = 0.0
    if "gpa" in data and data["gpa"] != null:
        if type_of(data["gpa"]) != "Number":
            return (null, "Field 'gpa' must be a number.")
        let g = data["gpa"]
        if g < 0.0 or g > 5.0:
            return (null, "Field 'gpa' must be between 0.0 and 5.0.")
        gpa = g

    return ({{
        "name": name,
        "course": course,
        "year_level": year_level,
        "gpa": gpa,
    }}, null)

fn register_routes(app, repo):
    fn home(req):
        let wants_html = "accept" in req["headers"] and ("text/html" in req["headers"]["accept"])
        if wants_html and file_exists("public/index.html"):
            return http.html(200, read_file("public/index.html"))
        return http.json(200, {{
            "service": "{project_name}",
            "endpoints": [
                "GET /health",
                "GET /students",
                "GET /students/:id",
                "POST /students",
                "PUT /students/:id",
                "DELETE /students/:id",
            ],
        }})

    fn list_students(req):
        let students = repo.find_all()
        return http.json(200, {{"students": students, "count": len(students)}})

    fn get_student(req):
        let student_id = parse_student_id(req["params"]["id"])
        if student_id == null:
            return http.json(400, {{"error": "Student ID must be a positive integer."}})
        let student = repo.find_by_id(student_id)
        if student == null:
            return http.json(404, {{"error": "Student not found.", "id": student_id}})
        return http.json(200, student)

    fn create_student(req):
        let (payload, err) = validate_student_payload(req)
        if err != null:
            return http.json(400, {{"error": err}})
        let created = repo.create(
            payload["name"],
            payload["course"],
            payload["year_level"],
            payload["gpa"]
        )
        return http.json(201, created)

    fn update_student(req):
        let student_id = parse_student_id(req["params"]["id"])
        if student_id == null:
            return http.json(400, {{"error": "Student ID must be a positive integer."}})
        let (payload, err) = validate_student_payload(req)
        if err != null:
            return http.json(400, {{"error": err}})
        let updated = repo.update(
            student_id,
            payload["name"],
            payload["course"],
            payload["year_level"],
            payload["gpa"]
        )
        if updated == null:
            return http.json(404, {{"error": "Student not found.", "id": student_id}})
        return http.json(200, updated)

    fn delete_student(req):
        let student_id = parse_student_id(req["params"]["id"])
        if student_id == null:
            return http.json(400, {{"error": "Student ID must be a positive integer."}})
        let deleted = repo.delete(student_id)
        if !deleted:
            return http.json(404, {{"error": "Student not found.", "id": student_id}})
        return http.json(200, {{"deleted": true, "id": student_id}})

    app.get("/", home)
    app.get("/favicon.ico", fn(req): http.response(204, ""))
    app.get("/health", fn(req): http.json(200, {{"status": "ok", "service": "{project_name}"}}))
    app.get("/students", list_students)
    app.get("/students/:id", get_student)
    app.post("/students", create_student)
    app.put("/students/:id", update_student)
    app.delete("/students/:id", delete_student)
"#,
        project_name = project_name
    )
}

fn template_src_main(project_name: &str) -> String {
    format!(
        r#"# {project_name} — Likha Backend Application Entry Point
# Commands (from project root):
#   likha check
#   likha run --vm --release
#   likha build --emit exe --release

import http
import "../config/database.src" as cfg
import "database.src" as db_mod
import "students.src" as students_mod
import "routes.src" as routes_mod

let db_uri = cfg.get_db_uri()
let addr = cfg.get_server_addr()
let max_requests = cfg.get_max_requests()

let db = db_mod.init_database(db_uri)
let repo = students_mod.StudentRepository(db)

let app = http.create_server()
app.enable_cors("*")
routes_mod.register_routes(app, repo)

print("{project_name} listening on http://" + addr)
print("Database: " + db.path)

if max_requests != null:
    app.start(addr, max_requests)
else:
    app.start(addr)

db.close()
"#,
        project_name = project_name
    )
}

fn template_public_index(project_name: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>{project_name} — Likha Backend</title>
  <style>
    body {{
      font-family: system-ui, -apple-system, Segoe UI, Roboto, sans-serif;
      background: #0f172a;
      color: #f1f5f9;
      margin: 0;
      padding: 40px 16px;
      display: flex;
      justify-content: center;
    }}
    .card {{
      width: 100%;
      max-width: 720px;
      background: #1e293b;
      border: 1px solid #334155;
      border-radius: 16px;
      padding: 28px;
    }}
    h1 {{ margin-top: 0; font-size: 1.5rem; }}
    p {{ color: #94a3b8; }}
    form {{ display: flex; gap: 8px; flex-wrap: wrap; margin: 18px 0; }}
    input {{
      flex: 1;
      min-width: 120px;
      background: #0f172a;
      border: 1px solid #334155;
      border-radius: 8px;
      color: #f1f5f9;
      padding: 10px 12px;
    }}
    button {{
      background: #38bdf8;
      color: #082f49;
      font-weight: 700;
      border: none;
      border-radius: 8px;
      padding: 10px 16px;
      cursor: pointer;
    }}
    table {{ width: 100%; border-collapse: collapse; margin-top: 12px; }}
    th, td {{ text-align: left; padding: 10px; border-bottom: 1px solid #334155; }}
    th {{ color: #94a3b8; font-size: 0.8rem; text-transform: uppercase; }}
  </style>
</head>
<body>
  <main class="card">
    <h1>{project_name}</h1>
    <p>Likha + SQLite backend running locally. Endpoints: <code>/students</code> &amp; <code>/students/:id</code></p>
    <form id="f">
      <input id="name" placeholder="Name" required />
      <input id="course" placeholder="Course" required />
      <button type="submit">Add Student</button>
    </form>
    <table>
      <thead><tr><th>ID</th><th>Name</th><th>Course</th><th>Year</th><th>GPA</th></tr></thead>
      <tbody id="rows"></tbody>
    </table>
  </main>
  <script>
    const rows = document.getElementById("rows");
    async function load() {{
      const res = await fetch("/students");
      const data = await res.json();
      rows.innerHTML = "";
      for (const s of data.students || []) {{
        const tr = document.createElement("tr");
        for (const v of [s.id, s.name, s.course, s.year_level, s.gpa]) {{
          const td = document.createElement("td");
          td.textContent = String(v);
          tr.appendChild(td);
        }}
        rows.appendChild(tr);
      }}
    }}
    document.getElementById("f").addEventListener("submit", async (e) => {{
      e.preventDefault();
      await fetch("/students", {{
        method: "POST",
        headers: {{ "Content-Type": "application/json" }},
        body: JSON.stringify({{
          name: document.getElementById("name").value,
          course: document.getElementById("course").value,
        }}),
      }});
      e.target.reset();
      await load();
    }});
    load();
  </script>
</body>
</html>
"#,
        project_name = project_name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_likha_toml_manifest() {
        let raw = r#"
# Likha project manifest
[package]
name = "student-api"
version = "0.2.0"
entry = "src/main.src"

[server]
host = "0.0.0.0"
port = 3000 # override port

[database]
uri = "sqlite://data/students.db"
"#;
        let m = ProjectManifest::parse(raw).expect("manifest parse failed");
        assert_eq!(m.name, "student-api");
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.entry, "src/main.src");
        assert_eq!(m.host, "0.0.0.0");
        assert_eq!(m.port, 3000);
        assert_eq!(m.database_uri, "sqlite://data/students.db");
    }

    #[test]
    fn scaffolds_project_and_refuses_overwrite() {
        let dir = std::env::temp_dir().join(format!("likha_proj_unit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let summary = init_project(&dir, Some("demo-api")).expect("init failed");
        assert_eq!(summary.project_name, "demo-api");
        assert!(dir.join("likha.toml").exists());
        assert!(dir.join("src/main.src").exists());
        assert!(dir.join("config/database.src").exists());

        // Second init in same dir must refuse to overwrite likha.toml.
        let err = init_project(&dir, Some("demo-api")).unwrap_err();
        assert!(err.contains("already exists"));

        let _ = fs::remove_dir_all(&dir);
    }
}
