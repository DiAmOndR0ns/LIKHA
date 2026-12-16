# Likha v2.1 Security & Dependency Assessment

**Scope:** Security review of Likha's database layer (`src/database.rs`), HTTP server & client (`src/http.rs`), cryptography module (`src/crypto.rs`), structured logging (`src/logging.rs`), package manager integrity (`src/package.rs`), and Rust dependency supply chain (`Cargo.toml`, `Cargo.lock`).

> **Important Notice:** Passing automated security tests validates specific controls and regressions; it does **not** constitute an independent third-party cryptographic or production penetration audit. Applications handling regulated or high-value assets should deploy Likha behind a hardened TLS reverse proxy and review the limitations below before production use.

---

## 1. Findings Identified & Resolved in v2.1

| ID | Severity | Component | Finding | Remediation (v2.1) |
|---|---|---|---|---|
| SEC-01 | High | `src/crypto.rs` (`random_bytes`) | Entropy seed per 32-byte block was truncated to a single 64-bit `Hasher::finish()` output before SHA-256 whitening. | Updated to combine 4 independent OS-seeded `RandomState` hashers (256 bits/block) plus monotonic counter, timestamp, and PID before SHA-256 whitening. Documented OS CSPRNG crate (`getrandom`) recommendation below. |
| SEC-02 | Medium | `src/http.rs` (`send_http_request`) | HTTP client did not reject CR/LF characters in URLs, methods, or header names, risking HTTP request splitting / CRLF injection. | Rejected `\r`/`\n` in URLs, methods, and header names and sanitized outbound header values via `sanitize_header_text`. |
| SEC-03 | Medium | `src/http.rs` (`send_http_request`, `read_chunked_body`) | HTTP client allocated `vec![0u8; content_length]` / `vec![0u8; chunk_size]` and called unbounded `read_to_end` on untrusted server responses (remote OOM DoS). | Enforced `MAX_CLIENT_RESPONSE_BYTES = 16 MiB` and `MAX_CLIENT_HEADERS = 128` across `Content-Length`, chunked transfer encoding, and close-delimited reads. |
| SEC-04 | Medium | `src/crypto.rs` (`verify_password`) | Accepted low-iteration downgrade hashes (`iters = 1`) and arbitrarily short/empty salts. | Enforced `MIN_PBKDF2_ITERS = 10_000`, `MAX_PBKDF2_ITERS = 1_000_000`, and `MIN_SALT_BYTES = 16`. |
| SEC-05 | Medium | `src/crypto.rs` (`jwt_verify`, `base64url_decode`) | Accepted duplicate `"alg"` keys in JWT header, non-object JSON payloads, and malformed `len % 4 == 1` base64url strings. | Required a single `"alg": "HS256"` header entry, required JWT payload to be a JSON object (`Value::Dict`), and rejected `len % 4 == 1` base64url inputs. |

---

## 2. Component Security Review Summary

### A. Database Security (`src/database.rs`)
- **SQL Injection Resistance:** Parameterized `?` bindings are passed directly to `rusqlite::params_from_iter` (never interpolated into SQL strings). Verified with DROP TABLE, boolean tautology, and UNION payloads.
- **Transactions & Concurrency:** File-backed SQLite enables `PRAGMA journal_mode = WAL`, `PRAGMA foreign_keys = ON`, and a 5-second `busy_timeout`. Schema migrations run inside `BEGIN IMMEDIATE` transactions with duplicate version validation.
- **Lifecycle:** Closed connections reject all subsequent queries/executions; `Drop` checkpoints WAL and closes cleanly.

### B. HTTP & Networking Security (`src/http.rs`)
- **Server Protections:** Bounded concurrent worker pool (`503 Service Unavailable` backpressure), request body size limit (`413`), header count/size limit (`431`), read timeout (`408`), CRLF response header sanitization, optional CORS and security headers (`X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `X-XSS-Protection: 0`), and clean `Shutdown::Write` TCP `FIN` teardown.
- **Client Protections:** Rejects CRLF injection in URL/method/headers and caps response size (`16 MiB`) and header count (`128`).
- **Known Limitation:** `import http` is plain HTTP/1.1 without native TLS. Terminate HTTPS behind Caddy, Nginx, or Envoy (`DEPLOYMENT.md`).

### C. Cryptographic Security (`src/crypto.rs`)
- **Algorithms Verified Against Standard Vectors:**
  - Pure-Rust FIPS 180-4 SHA-256 (NIST vectors: empty, `"abc"`, multi-block)
  - Pure-Rust RFC 2104 HMAC-SHA256 (RFC 4231 Cases 2 and 6 including >64-byte keys)
  - Salted PBKDF2-HMAC-SHA256 (`lkh$<iters>$<salt>$<dk>`) with constant-time byte comparison (`constant_time_eq`)
  - RFC 7519 HS256 JWT signing & verification enforcing `alg == HS256`, non-empty secret, JSON object payload, `exp`, and `nbf`
- **Known Cryptographic Limitations (Honest Assessment):**
  - `DEFAULT_PBKDF2_ITERS` is currently `10,000` (chosen to keep pure-Rust debug execution practical); OWASP 2023+ recommends `600,000` iterations for PBKDF2-HMAC-SHA256 or migrating to Argon2id for high-security authentication systems.
  - `random_bytes()` avoids adding external crates by combining 4 OS-seeded `RandomState` instances with SHA-256 whitening. While `std::collections::hash_map::RandomState` seeds from OS entropy, high-assurance cryptographic deployments should prefer a direct audited OS CSPRNG (`getrandom`) or external auth provider.
  - Pure-Rust `constant_time_eq` performs a constant-time XOR accumulation in Rust source; aggressive compiler optimizations on non-volatile operations do not carry formal hardware side-channel guarantees (unlike `subtle::ConstantTimeEq`).

### D. Secrets & Logging (`src/logging.rs`, `src/runtime.rs`)
- `import logging` automatically redacts sensitive field keys (`password`, `secret`, `token`, `authorization`, `api_key`, `jwt`, `cookie`, case-insensitive) to `"[REDACTED]"` in both text and JSON formats.
- `env_load` and `env_require` keep secrets outside source code.

### E. Package Manager Integrity (`src/package.rs`)
- `likha.lock` pins exact SemVer versions and SHA-256 content hashes (CRLF-independent) for every dependency; modified files in `.likha/packages/` fail integrity verification at load time.

---

## 3. Dependency & Supply-Chain Audit (`Cargo.toml` / `Cargo.lock`)

### Direct Dependencies
| Crate | Scope | Version | License | Purpose |
|---|---|---|---|---|
| `rusqlite` (`bundled`) | Production runtime | `0.32.1` | MIT | Bundled SQLite 3 database engine (`libsqlite3-sys 0.30.1`, public-domain SQLite C amalgamation) |
| `proptest` | Dev / test only | `1.12.0` | MIT OR Apache-2.0 | Property-based & randomized fuzz testing (never linked into `likha` binaries) |

### Supply-Chain Verification Command
Run locally or in CI with `cargo-audit`:

```bash
cargo install cargo-audit --locked
cargo audit
```

Because Likha ships with **only 1 direct runtime dependency** (`rusqlite`, MIT) and a pure-Rust zero-dependency HTTP/crypto/JSON/LSP/DAP/VS Code stack, its production attack surface and transitive license footprint remain minimal (all production transitive crates are MIT / Apache-2.0 / Public Domain).
