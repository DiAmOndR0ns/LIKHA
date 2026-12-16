use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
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

fn send_http(addr: &str, raw_request: &str) -> String {
    let mut stream = loop {
        match TcpStream::connect(addr) {
            Ok(s) => break s,
            Err(_) => thread::sleep(Duration::from_millis(15)),
        }
    };
    stream.write_all(raw_request.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).unwrap();
    resp
}

fn run_phase2_router_e2e(use_vm: bool) {
    let addr = free_local_addr();
    let src = format!(
        r#"import http

let app = http.create_server()
app.enable_cors("*")

let store = {{}}

fn get_item(req):
    let id = req["params"]["id"]
    let verbose = "verbose" in req["query"]
    if id in store:
        return http.json(200, {{"id": id, "name": store[id], "verbose": verbose}})
    return http.json(404, {{"error": "missing", "id": id}})

fn create_item(req):
    let data = req["json"]
    store[data["id"]] = data["name"]
    return http.json(201, {{"created": data["id"], "name": data["name"]}})

fn put_item(req):
    let id = req["params"]["id"]
    let data = req["json"]
    store[id] = data["name"]
    return http.json(200, {{"updated": id, "name": store[id]}})

fn patch_item(req):
    let id = req["params"]["id"]
    let data = req["json"]
    store[id] = store[id] + data["suffix"]
    return http.json(200, {{"patched": id, "name": store[id]}})

fn delete_item(req):
    let id = req["params"]["id"]
    remove(store, id)
    return http.json(200, {{"deleted": id}})

fn boom(req):
    let x = 1 / 0
    return str(x)

app.get("/", fn(req): "Welcome to Likha!")
app.get("/auto-json", fn(req): {{"ok": true, "count": len(app.routes())}})
app.get("/items/:id", get_item)
app.post("/items", create_item)
app.put("/items/:id", put_item)
app.patch("/items/:id", patch_item)
app.delete("/items/:id", delete_item)
app.get("/boom", boom)

app.start("{addr}", 10)
"#,
        addr = addr
    );

    let tokens = Lexer::new(&src).scan_tokens().unwrap();
    let parsed = Parser::new(tokens).parse().unwrap();
    let program = resolve_imports_in_dir(parsed, Path::new(".")).unwrap();
    SemanticAnalyzer::new().analyze(&program).unwrap();

    let handle = thread::spawn(move || {
        let mut out = Vec::new();
        if use_vm {
            let module = Compiler::new(CompileOptions { optimize: true })
                .compile(&program)
                .unwrap();
            let decoded = BytecodeModule::decode(&module.encode()).unwrap();
            let mut machine = Vm::with_writer(&mut out);
            machine.run(&decoded).unwrap();
        } else {
            let mut interp = Interpreter::with_writer(&mut out);
            interp.execute(&program).unwrap();
        }
    });

    // 1. GET / -> plain text
    let r1 = send_http(&addr, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r1.starts_with("HTTP/1.1 200 OK"), "got: {}", r1);
    assert!(r1.contains("Access-Control-Allow-Origin: *"), "got: {}", r1);
    assert!(r1.ends_with("\r\n\r\nWelcome to Likha!"), "got: {}", r1);

    // 2. GET /auto-json -> plain dict auto-serialized to JSON
    let r2 = send_http(&addr, "GET /auto-json HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r2.starts_with("HTTP/1.1 200 OK"), "got: {}", r2);
    assert!(r2.contains("application/json"), "got: {}", r2);
    assert!(r2.contains("\"ok\":true"), "got: {}", r2);
    assert!(r2.contains("\"count\":8"), "got: {}", r2);

    // 3. POST /items -> create via req["json"]
    let post_body = r#"{"id":"42","name":"Romar"}"#;
    let r3 = send_http(
        &addr,
        &format!(
            "POST /items HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            post_body.len(),
            post_body
        ),
    );
    assert!(r3.starts_with("HTTP/1.1 201 Created"), "got: {}", r3);
    assert!(
        r3.contains(r#"{"created":"42","name":"Romar"}"#),
        "got: {}",
        r3
    );

    // 4. GET /items/42?verbose=1 -> route param + query param
    let r4 = send_http(
        &addr,
        "GET /items/42?verbose=1 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(r4.starts_with("HTTP/1.1 200 OK"), "got: {}", r4);
    assert!(
        r4.contains(r#"{"id":"42","name":"Romar","verbose":true}"#),
        "got: {}",
        r4
    );

    // 5. PUT /items/42
    let put_body = r#"{"name":"Likha"}"#;
    let r5 = send_http(
        &addr,
        &format!(
            "PUT /items/42 HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            put_body.len(),
            put_body
        ),
    );
    assert!(r5.starts_with("HTTP/1.1 200 OK"), "got: {}", r5);
    assert!(
        r5.contains(r#"{"updated":"42","name":"Likha"}"#),
        "got: {}",
        r5
    );

    // 6. PATCH /items/42
    let patch_body = r#"{"suffix":" Backend"}"#;
    let r6 = send_http(
        &addr,
        &format!(
            "PATCH /items/42 HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            patch_body.len(),
            patch_body
        ),
    );
    assert!(r6.starts_with("HTTP/1.1 200 OK"), "got: {}", r6);
    assert!(
        r6.contains(r#"{"patched":"42","name":"Likha Backend"}"#),
        "got: {}",
        r6
    );

    // 7. DELETE /items/42
    let r7 = send_http(
        &addr,
        "DELETE /items/42 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(r7.starts_with("HTTP/1.1 200 OK"), "got: {}", r7);
    assert!(r7.contains(r#"{"deleted":"42"}"#), "got: {}", r7);

    // 8. OPTIONS /items -> CORS preflight 204
    let r8 = send_http(&addr, "OPTIONS /items HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r8.starts_with("HTTP/1.1 204 No Content"), "got: {}", r8);
    assert!(r8.contains("Access-Control-Allow-Methods:"), "got: {}", r8);

    // 9. POST / -> 405 Method Not Allowed (path exists for GET)
    let r9 = send_http(&addr, "POST / HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(
        r9.starts_with("HTTP/1.1 405 Method Not Allowed"),
        "got: {}",
        r9
    );
    assert!(r9.contains("Allow: GET"), "got: {}", r9);

    // 10. GET /boom -> 500 Internal Server Error JSON without crashing server
    let r10 = send_http(&addr, "GET /boom HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(
        r10.starts_with("HTTP/1.1 500 Internal Server Error"),
        "got: {}",
        r10
    );
    assert!(r10.contains("Division by zero"), "got: {}", r10);

    handle.join().expect("server thread panicked");
}

#[test]
fn phase2_http_router_works_identically_on_interpreter_and_vm() {
    run_phase2_router_e2e(false);
    run_phase2_router_e2e(true);
}

#[test]
fn supports_http_response_helpers_and_custom_not_found() {
    let addr = free_local_addr();
    let src = format!(
        r#"import http

let app = http.create_server()
app.get("/html", fn(req): http.html(200, "<h1>Likha</h1>"))
app.get("/custom", fn(req): http.response(202, "queued", {{"X-Engine": "Likha"}}))
app.not_found(fn(req): http.json(404, {{"custom_404": req["path"]}}))
app.start("{addr}", 3)
"#,
        addr = addr
    );

    let tokens = Lexer::new(&src).scan_tokens().unwrap();
    let parsed = Parser::new(tokens).parse().unwrap();
    let program = resolve_imports_in_dir(parsed, Path::new(".")).unwrap();
    SemanticAnalyzer::new().analyze(&program).unwrap();

    let handle = thread::spawn(move || {
        let module = Compiler::new(CompileOptions { optimize: true })
            .compile(&program)
            .unwrap();
        let mut out = Vec::new();
        let mut machine = Vm::with_writer(&mut out);
        machine.run(&module).unwrap();
    });

    let r1 = send_http(&addr, "GET /html HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r1.starts_with("HTTP/1.1 200 OK"), "got: {}", r1);
    assert!(r1.contains("text/html"), "got: {}", r1);
    assert!(r1.ends_with("\r\n\r\n<h1>Likha</h1>"), "got: {}", r1);

    let r2 = send_http(&addr, "GET /custom HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r2.starts_with("HTTP/1.1 202 Accepted"), "got: {}", r2);
    assert!(r2.contains("X-Engine: Likha"), "got: {}", r2);

    let r3 = send_http(&addr, "GET /nope HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(r3.starts_with("HTTP/1.1 404 Not Found"), "got: {}", r3);
    assert!(r3.contains(r#"{"custom_404":"/nope"}"#), "got: {}", r3);

    handle.join().expect("server thread panicked");
}
