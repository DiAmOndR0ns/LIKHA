use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use likha::bytecode::BytecodeModule;
use likha::compiler::{CompileOptions, Compiler};
use likha::interpreter::Interpreter;
use likha::lexer::Lexer;
use likha::loader::load_file_with_imports;
use likha::parser::Parser;
use likha::sema::SemanticAnalyzer;
use likha::target::Target;
use likha::vm::Vm;

fn run_both_from_file(path: &Path) -> String {
    let (_source, program) = load_file_with_imports(path).expect("load failed");
    SemanticAnalyzer::new()
        .analyze(&program)
        .expect("sema failed");

    let mut interp_buf = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut interp_buf);
        interp.execute(&program).expect("interpreter failed");
    }
    let interp_out = String::from_utf8(interp_buf).expect("utf-8");

    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&program)
        .expect("compile failed");
    let decoded = BytecodeModule::decode(&module.encode()).expect("decode failed");
    let mut vm_buf = Vec::new();
    {
        let mut machine = Vm::with_writer(&mut vm_buf);
        machine.run(&decoded).expect("vm failed");
    }
    let vm_out = String::from_utf8(vm_buf).expect("utf-8");

    assert_eq!(interp_out, vm_out, "VM output diverged from interpreter");
    interp_out
}

#[test]
fn namespaced_imports_isolate_scopes_cache_singletons_and_bundle_to_exe() {
    let base = std::env::temp_dir().join(format!("likha_v11_ns_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    // Two modules both define `VERSION` and `compute` without colliding!
    fs::write(
        base.join("mod_a.src"),
        "\
let VERSION = \"A-1\"
print(\"init_a\")
fn compute(x):
    return x + 10
class Box:
    fn init(self, v):
        self.v = v
",
    )
    .unwrap();

    fs::write(
        base.join("mod_b.src"),
        "\
let VERSION = \"B-2\"
fn compute(x):
    return x * 10
",
    )
    .unwrap();

    let entry = base.join("main.src");
    fs::write(
        &entry,
        "\
import \"mod_a.src\" as a
import \"mod_a.src\" as a_again
import \"mod_b.src\" as b

let VERSION = \"MAIN\"
print(VERSION + \"|\" + a.VERSION + \"|\" + b.VERSION)
print(a.compute(5))
print(b.compute(5))
print(a == a_again)
let bx = a.Box(77)
print(bx.v)
",
    )
    .unwrap();

    let expected = "init_a\nMAIN|A-1|B-2\n15\n50\ntrue\n77\n";
    assert_eq!(run_both_from_file(&entry), expected);

    // Also verify standalone native executable bundles namespaced modules!
    let likha_bin = env!("CARGO_BIN_EXE_likha");
    let ext = Target::host().exe_extension();
    let exe_name = if ext.is_empty() {
        "ns_app"
    } else {
        "ns_app.exe"
    };
    let out_exe = base.join(exe_name);

    let build = Command::new(likha_bin)
        .args(["build"])
        .arg(&entry)
        .args(["--emit", "exe", "--release", "-o"])
        .arg(&out_exe)
        .output()
        .expect("build failed");
    assert!(
        build.status.success(),
        "build stderr: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(&out_exe).output().expect("run exe failed");
    let _ = fs::remove_dir_all(&base);
    assert!(run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"),
        expected
    );
}

#[test]
fn supports_json_and_os_scripting_builtins_on_both_engines() {
    let base = std::env::temp_dir().join(format!("likha_v11_os_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let base_lit = base.to_string_lossy().replace('\\', "/");

    let src = format!(
        "\
let dir = \"{base}\"
make_dir(dir)
write_file(dir + \"/a.txt\", \"hi\")
write_file(dir + \"/b.txt\", \"yo\")
print(list_dir(dir))
delete_file(dir + \"/a.txt\")
print(list_dir(dir))

class User:
    fn init(self, name, age):
        self.name = name
        self.age = age

let u = User(\"Romar\", 22)
let u_json = json_stringify(u)
let u_back = json_parse(u_json)
print(u_back[\"name\"] + \":\" + str(u_back[\"age\"]))

try:
    json_parse(\"{{broken\")
catch e:
    print(\"json_err_caught\")

let t0 = time_ms()
sleep(10)
let t1 = time_ms()
print(t1 >= t0)
print(len(cwd()) > 0)
let sh = shell(\"echo ok_shell\")
print(sh[\"code\"])
print(trim(sh[\"stdout\"]))
",
        base = base_lit
    );

    let tokens = Lexer::new(&src).scan_tokens().unwrap();
    let program = Parser::new(tokens).parse().unwrap();
    SemanticAnalyzer::new().analyze(&program).unwrap();

    let mut interp_buf = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut interp_buf);
        interp.execute(&program).unwrap();
    }
    let _ = fs::remove_dir_all(&base);

    let module = Compiler::new(CompileOptions::default())
        .compile(&program)
        .unwrap();
    let mut vm_buf = Vec::new();
    {
        let mut machine = Vm::with_writer(&mut vm_buf);
        machine.run(&module).unwrap();
    }
    let _ = fs::remove_dir_all(&base);

    let expected = "\
[\"a.txt\", \"b.txt\"]
[\"b.txt\"]
Romar:22
json_err_caught
true
true
0
ok_shell
";
    assert_eq!(String::from_utf8(interp_buf).unwrap(), expected);
    assert_eq!(String::from_utf8(vm_buf).unwrap(), expected);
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

fn free_local_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    addr.to_string()
}

fn run_http_server_e2e(use_vm: bool) {
    let addr = free_local_addr();
    let server_src = format!(
        "\
class Api:
    fn init(self):
        self.items = []

    fn handle(self, req):
        if req[\"path\"] == \"/hello\":
            let who = req[\"query\"][\"name\"]
            return {{\"status\": 200, \"headers\": {{\"Content-Type\": \"application/json\"}}, \"body\": json_stringify({{\"greeting\": \"Hi \" + who}})}}
        if req[\"method\"] == \"POST\" and req[\"path\"] == \"/items\":
            let data = json_parse(req[\"body\"])
            push(self.items, data[\"item\"])
            return {{\"status\": 201, \"headers\": {{\"Content-Type\": \"application/json\"}}, \"body\": json_stringify({{\"count\": len(self.items)}})}}
        if req[\"path\"] == \"/boom\":
            let x = 1 / 0
            return str(x)
        return {{\"status\": 404, \"body\": \"Not Found\"}}

let api = Api()
http_serve(\"{addr}\", api.handle, 3)
",
        addr = addr
    );

    let tokens = Lexer::new(&server_src).scan_tokens().unwrap();
    let program = Parser::new(tokens).parse().unwrap();
    SemanticAnalyzer::new().analyze(&program).unwrap();

    let handle = thread::spawn(move || {
        let mut out = Vec::new();
        if use_vm {
            let module = Compiler::new(CompileOptions { optimize: true })
                .compile(&program)
                .unwrap();
            let mut machine = Vm::with_writer(&mut out);
            machine.run(&module).unwrap();
        } else {
            let mut interp = Interpreter::with_writer(&mut out);
            interp.execute(&program).unwrap();
        }
    });

    // 1. GET /hello?name=Romar
    let r1 = send_http(
        &addr,
        "GET /hello?name=Romar HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(r1.starts_with("HTTP/1.1 200 OK"), "got: {}", r1);
    assert!(r1.contains("{\"greeting\":\"Hi Romar\"}"), "got: {}", r1);

    // 2. POST /items with JSON body
    let body = "{\"item\":\"Likha\"}";
    let r2 = send_http(
        &addr,
        &format!(
            "POST /items HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        ),
    );
    assert!(r2.starts_with("HTTP/1.1 201 Created"), "got: {}", r2);
    assert!(r2.contains("{\"count\":1}"), "got: {}", r2);

    // 3. GET /boom triggers uncaught error -> HTTP 500 without crashing server
    let r3 = send_http(&addr, "GET /boom HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(
        r3.starts_with("HTTP/1.1 500 Internal Server Error"),
        "got: {}",
        r3
    );
    assert!(r3.contains("Division by zero"), "got: {}", r3);

    handle.join().expect("server thread panicked");
}

#[test]
fn http_server_works_end_to_end_on_interpreter_and_vm() {
    run_http_server_e2e(false);
    run_http_server_e2e(true);
}
