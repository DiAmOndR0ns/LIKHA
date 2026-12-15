use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use likha::bytecode::BytecodeModule;
use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::Interpreter;
use likha::lexer::Lexer;
use likha::loader::resolve_imports_in_dir;
use likha::parser::Parser;
use likha::sema::SemanticAnalyzer;
use likha::vm::Vm;

fn free_local_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    addr.to_string()
}

fn run_both_engines(source: &str) -> String {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let parsed = Parser::new(tokens).parse().expect("parse failed");
    let program = resolve_imports_in_dir(parsed, Path::new(".")).expect("load failed");
    SemanticAnalyzer::new()
        .analyze(&program)
        .expect("sema failed");

    let mut interp_buf = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut interp_buf);
        interp.execute(&program).expect("interpreter failed");
    }
    let interp_out = String::from_utf8(interp_buf).unwrap();

    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&program)
        .expect("compile failed");
    let decoded = BytecodeModule::decode(&module.encode()).expect("decode failed");
    let mut vm_buf = Vec::new();
    {
        let mut machine = Vm::with_writer(&mut vm_buf);
        machine.run(&decoded).expect("vm failed");
    }
    let vm_out = String::from_utf8(vm_buf).unwrap();

    assert_eq!(interp_out, vm_out, "VM output diverged from interpreter");
    interp_out
}

#[test]
fn supports_crypto_module_and_idempotent_migrations_on_both_engines() {
    let src = r#"import crypto
import database

print(crypto.sha256("abc"))
print(crypto.hmac_sha256("Jefe", "what do ya want for nothing?"))
print(len(crypto.random_hex(16)))

let h = crypto.hash_password("likha2026")
print(crypto.verify_password("likha2026", h))
print(crypto.verify_password("wrong", h))

let tok = crypto.jwt_sign({"sub": "ronar", "role": "admin"}, "topsecret", 3600)
let claims = crypto.jwt_verify(tok, "topsecret")
print(claims["sub"] + ":" + claims["role"])

try:
    crypto.jwt_verify(tok, "badsecret")
catch err:
    print("bad_jwt_caught")

let db = database.connect("sqlite://:memory:")
let m = [
    {"version": 1, "name": "init_items", "sql": "CREATE TABLE items (id INTEGER PRIMARY KEY, title TEXT NOT NULL);"},
    {"version": 2, "name": "seed_item", "sql": "INSERT INTO items (title) VALUES ('first');"},
]
let r1 = db.migrate(m)
print(r1["applied"])
print(r1["total"])

# Running migrations again is a no-op
let r2 = db.migrate(m)
print(r2["applied"])
print(r2["total"])

# Failed migration rolls back atomically
try:
    db.migrate([
        {"version": 3, "name": "broken_mig", "sql": "INSERT INTO items (title) VALUES ('rolled_back'); SELECT * FROM no_such_table;"},
    ])
catch err:
    print("mig_rollback_caught")

print(len(db.query("SELECT * FROM items")))
db.close()
"#;

    let out = run_both_engines(src);
    let expected = "\
ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843
32
true
false
ronar:admin
bad_jwt_caught
[1, 2]
2
[]
2
mig_rollback_caught
1
";
    assert_eq!(out, expected);
}

#[test]
fn secured_auth_api_and_likha_http_client_work_end_to_end() {
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let addr = free_local_addr();

    // Start the Phase 6 JWT-authenticated Likha server on the optimized VM.
    let server = Command::new(likha_bin)
        .args(["run", "--vm", "--release", "examples/phase6_auth_api.src"])
        .env("LIKHA_ADDR", &addr)
        .env("LIKHA_MAX_REQUESTS", "8")
        .env("JWT_SECRET", "integration-test-secret")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to start phase6 auth server");

    // Wait briefly for listener bind
    thread::sleep(Duration::from_millis(120));

    // Drive ALL 7 requests using Likha's own built-in `http.get` / `http.post` / `http.request` client!
    let client_src = format!(
        r#"import http

let base = "http://{addr}"

# Wait until server accepts connections
let ready = false
let tries = 0
while !ready and tries < 25:
    try:
        let h = http.get(base + "/health")
        if h["status"] == 200:
            ready = true
    catch err:
        sleep(30)
    tries += 1

# 1. Protected route without token -> 401 + X-Powered-By header from app.after
let unauth = http.get(base + "/api/me")
print("unauth:" + str(unauth["status"]) + ":" + unauth["headers"]["x-powered-by"])

# 2. Register user -> 201
let reg = http.post(base + "/auth/register", {{"username": "ronar", "password": "secret123"}})
print("reg:" + str(reg["status"]) + ":" + reg["json"]["username"])

# 3. Login with wrong password -> 401
let bad_login = http.post(base + "/auth/login", {{"username": "ronar", "password": "nope"}})
print("bad_login:" + str(bad_login["status"]))

# 4. Login with valid password -> 200 + JWT
let ok_login = http.post(base + "/auth/login", {{"username": "ronar", "password": "secret123"}})
let token = ok_login["json"]["token"]
print("ok_login:" + str(ok_login["status"]) + ":" + str(len(token) > 20))

let auth_hdrs = {{"Authorization": "Bearer " + token}}

# 5. Access /api/me with Bearer token -> 200
let me = http.get(base + "/api/me", auth_hdrs)
print("me:" + str(me["status"]) + ":" + me["json"]["user"]["username"])

# 6. Create & read user-owned secret via http.request
let created = http.request("POST", base + "/api/secrets", {{"note": "Likha v1.3 rocks!"}}, auth_hdrs)
let listed = http.get(base + "/api/secrets", auth_hdrs)
print("secrets:" + str(created["status"]) + ":" + str(listed["json"]["count"]) + ":" + listed["json"]["secrets"][0]["note"])
"#,
        addr = addr
    );

    let tokens = Lexer::new(&client_src).scan_tokens().unwrap();
    let parsed = Parser::new(tokens).parse().unwrap();
    let program = resolve_imports_in_dir(parsed, Path::new(".")).unwrap();
    SemanticAnalyzer::new().analyze(&program).unwrap();

    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&program)
        .unwrap();
    let mut client_out = Vec::new();
    {
        let mut machine = Vm::with_writer(&mut client_out);
        machine.run(&module).expect("likha http client failed");
    }

    let server_out = server.wait_with_output().expect("server wait failed");
    assert!(
        server_out.status.success(),
        "server stderr: {}",
        String::from_utf8_lossy(&server_out.stderr)
    );

    let client_text = String::from_utf8(client_out).unwrap();
    let expected = "\
unauth:401:Likha/1.3
reg:201:ronar
bad_login:401
ok_login:200:true
me:200:ronar
secrets:201:1:Likha v1.3 rocks!
";
    assert_eq!(client_text, expected);

    // Verify server's after-middleware logged the requests!
    let server_stdout = String::from_utf8_lossy(&server_out.stdout);
    assert!(server_stdout.contains("[POST] /auth/register -> 201"));
    assert!(server_stdout.contains("[GET] /api/me -> 401"));
    assert!(server_stdout.contains("[GET] /api/me -> 200"));
}
