use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener};
use std::path::Path;
use std::thread;

use likha::compiler::{CompileOptions, Compiler};
use likha::crypto::{
    base64url_decode, base64url_encode, constant_time_eq, hash_password, hmac_sha256_bytes,
    hmac_sha256_hex, jwt_sign, jwt_verify, random_hex, sha256_hex, verify_password,
};
use likha::http::send_http_request;
use likha::interpreter::Interpreter;
use likha::lexer::Lexer;
use likha::loader::resolve_imports_in_dir;
use likha::parser::Parser;
use likha::value::Value;
use likha::vm::Vm;

fn run_both_engines(source: &str) -> String {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let parsed = Parser::new(tokens).parse().expect("parse failed");
    let program = resolve_imports_in_dir(parsed, Path::new(".")).expect("import failed");

    let mut i_out = Vec::new();
    Interpreter::with_writer(&mut i_out)
        .execute(&program)
        .expect("interp failed");

    let module = Compiler::new(CompileOptions { optimize: true })
        .compile(&program)
        .expect("compile failed");
    let mut v_out = Vec::new();
    Vm::with_writer(&mut v_out).run(&module).expect("vm failed");

    assert_eq!(i_out, v_out, "security test output diverged across engines");
    String::from_utf8(i_out).unwrap()
}

#[test]
fn security_database_sql_injection_and_transaction_isolation() {
    let src = r#"
import database

let db = database.connect("sqlite://:memory:")
db.execute("CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT, username TEXT NOT NULL, role TEXT NOT NULL)")
db.execute("INSERT INTO users (username, role) VALUES (?, ?)", ["admin", "superuser"])

# Parameterized SQLi payloads must be stored as inert text and must never bypass WHERE clauses
let payloads = [
    "'; DROP TABLE users;--",
    "' OR '1'='1",
    "admin' UNION SELECT 1,'pwn','root'--",
    "\" OR 1=1 --"
]
for p in payloads:
    db.execute("INSERT INTO users (username, role) VALUES (?, ?)", [p, "guest"])

# Attempting authentication bypass via parameterized WHERE returns null
let bypass = db.query_one(
    "SELECT * FROM users WHERE username = ? AND role = ?",
    ["' OR '1'='1", "superuser"]
)
print(bypass == null)

# Table must still exist with all 5 rows intact (1 admin + 4 payloads)
print(db.scalar("SELECT COUNT(*) FROM users"))

# Transaction rollback discards partial writes cleanly
db.begin()
db.execute("DELETE FROM users")
db.rollback()
print(db.scalar("SELECT COUNT(*) FROM users"))
db.close()
print(db.is_open())
"#;

    let out = run_both_engines(src);
    assert_eq!(out, "true\n5\n5\nfalse\n");
}

#[test]
fn security_http_client_blocks_crlf_injection_and_oom_responses() {
    // 1. CRLF injection in URL, method, and header names must be rejected before connecting
    let url_err = send_http_request(
        "GET",
        "http://127.0.0.1:1/ok\r\nX-Injected: evil",
        None,
        &[],
        1,
        1,
    )
    .unwrap_err();
    assert!(url_err.message.contains("CR or LF"), "{}", url_err.message);

    let method_err = send_http_request(
        "GET /evil HTTP/1.1\r\n",
        "http://127.0.0.1:1/",
        None,
        &[],
        1,
        1,
    )
    .unwrap_err();
    assert!(
        method_err.message.contains("Invalid HTTP method"),
        "{}",
        method_err.message
    );

    let hdr_err = send_http_request(
        "GET",
        "http://127.0.0.1:1/",
        None,
        &[("X-Bad\r\nInjected".to_string(), "v".to_string())],
        1,
        1,
    )
    .unwrap_err();
    assert!(
        hdr_err.message.contains("Invalid HTTP request header name"),
        "{}",
        hdr_err.message
    );

    // 2. Malicious server sending huge Content-Length (1 GB) must be rejected without OOM
    let listener1 = TcpListener::bind("127.0.0.1:0").unwrap();
    let port1 = listener1.local_addr().unwrap().port();
    let srv1 = thread::spawn(move || {
        if let Ok((mut s, _)) = listener1.accept() {
            let mut req_buf = [0u8; 512];
            let _ = s.read(&mut req_buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 999999999\r\n\r\n");
            let _ = s.flush();
            let _ = s.shutdown(Shutdown::Write);
        }
    });
    let cl_err = send_http_request(
        "GET",
        &format!("http://127.0.0.1:{}/huge", port1),
        None,
        &[],
        1,
        1,
    )
    .unwrap_err();
    srv1.join().unwrap();
    assert!(
        cl_err.message.contains("exceeds client limit"),
        "{}",
        cl_err.message
    );

    // 3. Malicious server sending huge chunked length (0xffffffff) must be rejected without OOM
    let listener2 = TcpListener::bind("127.0.0.1:0").unwrap();
    let port2 = listener2.local_addr().unwrap().port();
    let srv2 = thread::spawn(move || {
        if let Ok((mut s, _)) = listener2.accept() {
            let mut req_buf = [0u8; 512];
            let _ = s.read(&mut req_buf);
            let _ =
                s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffff\r\n");
            let _ = s.flush();
            let _ = s.shutdown(Shutdown::Write);
        }
    });
    let chunk_err = send_http_request(
        "GET",
        &format!("http://127.0.0.1:{}/chunked", port2),
        None,
        &[],
        1,
        1,
    )
    .unwrap_err();
    srv2.join().unwrap();
    assert!(
        chunk_err.message.contains("exceeded client limit"),
        "{}",
        chunk_err.message
    );
}

#[test]
fn security_crypto_vectors_pbkdf2_hardening_jwt_attacks_and_randomness() {
    // 1. Additional NIST SHA-256 & RFC 4231 HMAC-SHA256 test vectors (including >64-byte key)
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu"),
        "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
    );
    // RFC 4231 Case 6 (131-byte key > 64-byte block size)
    let long_key = vec![0xaau8; 131];
    assert_eq!(
        hmac_sha256_hex(
            &long_key,
            b"Test Using Larger Than Block-Size Key - Hash Key First"
        ),
        "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
    );

    // 2. Password hashing rejects downgrade (iters < 10_000) and short/empty salts
    let h1 = hash_password("correct-horse-battery-staple");
    let h2 = hash_password("correct-horse-battery-staple");
    assert_ne!(h1, h2, "salted password hashes must not match");
    assert!(verify_password("correct-horse-battery-staple", &h1));
    assert!(!verify_password("wrong-password", &h1));
    assert!(!verify_password(
        "pw",
        "lkh$1$00112233445566778899aabbccddeeff$0000000000000000000000000000000000000000000000000000000000000000"
    ));
    assert!(!verify_password(
        "pw",
        "lkh$10000$abcd$0000000000000000000000000000000000000000000000000000000000000000"
    ));
    assert!(!verify_password("pw", "invalid_format"));

    // 3. JWT attack vectors
    let secret = "strong-test-secret-key";
    // 3a. alg=none attack
    let alg_none_hdr = base64url_encode(br#"{"alg":"none","typ":"JWT"}"#);
    let payload_b64 = base64url_encode(br#"{"sub":"admin"}"#);
    assert!(jwt_verify(&format!("{}.{}.", alg_none_hdr, payload_b64), secret, 1, 1).is_err());

    // 3b. Duplicate `alg` header confusion attack
    let dup_hdr = base64url_encode(br#"{"alg":"HS256","alg":"none"}"#);
    let dup_input = format!("{}.{}", dup_hdr, payload_b64);
    let dup_sig = base64url_encode(&hmac_sha256_bytes(secret.as_bytes(), dup_input.as_bytes()));
    assert!(jwt_verify(&format!("{}.{}", dup_input, dup_sig), secret, 1, 1).is_err());

    // 3c. Non-object JSON payload (array) must be rejected
    let hs256_hdr = base64url_encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let arr_payload = base64url_encode(b"[1,2,3]");
    let arr_input = format!("{}.{}", hs256_hdr, arr_payload);
    let arr_sig = base64url_encode(&hmac_sha256_bytes(secret.as_bytes(), arr_input.as_bytes()));
    let arr_err = jwt_verify(&format!("{}.{}", arr_input, arr_sig), secret, 1, 1).unwrap_err();
    assert!(
        arr_err.message.contains("JSON object"),
        "{}",
        arr_err.message
    );

    // 3d. Tampered payload & future `nbf` & invalid base64url length (len % 4 == 1)
    let claims = Value::new_dict(vec![(
        "sub".to_string(),
        Value::String("alice".to_string()),
    )]);
    let valid_jwt = jwt_sign(&claims, secret, Some(300), 1, 1).unwrap();
    let parts: Vec<&str> = valid_jwt.split('.').collect();
    let forged_payload = base64url_encode(br#"{"sub":"admin"}"#);
    let tampered = format!("{}.{}.{}", parts[0], forged_payload, parts[2]);
    assert!(jwt_verify(&tampered, secret, 1, 1).is_err());

    let future_claims = Value::new_dict(vec![("nbf".to_string(), Value::Number(9_999_999_999.0))]);
    let nbf_jwt = jwt_sign(&future_claims, secret, Some(300), 1, 1).unwrap();
    assert!(jwt_verify(&nbf_jwt, secret, 1, 1)
        .unwrap_err()
        .message
        .contains("nbf"));

    assert!(base64url_decode("A").is_none());
    assert!(constant_time_eq(b"abc", b"abc"));
    assert!(!constant_time_eq(b"abc", b"abd"));
    assert!(!constant_time_eq(b"abc", b"ab"));

    // 4. Random hex uniqueness check (64 independent 32-byte tokens)
    let mut seen = HashSet::new();
    for _ in 0..64 {
        let tok = random_hex(32);
        assert_eq!(tok.len(), 64);
        assert!(seen.insert(tok), "duplicate random token generated");
    }
}

#[test]
fn security_supply_chain_minimal_runtime_dependencies_and_lockfile() {
    let cargo_toml = fs::read_to_string("Cargo.toml").expect("Cargo.toml missing");
    // Ensure production [dependencies] stays strictly minimal (rusqlite only)
    let deps_section = cargo_toml
        .split("[dependencies]")
        .nth(1)
        .expect("[dependencies] missing")
        .split('[')
        .next()
        .unwrap();
    let dep_lines: Vec<&str> = deps_section
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    assert_eq!(
        dep_lines.len(),
        1,
        "unexpected production dependencies in Cargo.toml: {:?}",
        dep_lines
    );
    assert!(dep_lines[0].starts_with("rusqlite"));

    let lockfile = fs::read_to_string("Cargo.lock").expect("Cargo.lock missing");
    assert!(lockfile.contains("name = \"rusqlite\""));
    assert!(lockfile.contains("checksum = "));
}
