# Deploying Likha Backends Securely in Production (`v1.7.0`)

This guide covers recommended configuration, TLS termination, secret management, SQLite durability, and graceful shutdown for production Likha backends.

---

## 1. Recommended Server Hardening Defaults

```python
import http
import database
import logging

env_load(".env")
let jwt_secret = env_require("JWT_SECRET")

logging.set_level(env_get("LOG_LEVEL") or "info")
logging.set_format("json")

let db = database.connect(env_get("DATABASE_URI") or "sqlite://data/app.db")
db.set_busy_timeout(5000)

let app = http.create_server()
app.enable_security_headers()
app.set_max_body_size(1048576)   # 1 MiB body limit (returns 413 if exceeded)
app.set_timeout(5000)            # 5s socket read/write timeout (returns 408 on stall)
app.set_max_concurrent(64)       # bounded concurrency (returns 503 under overload)
```

### Built-In Protections
- **Request Body & Header Limits:** Oversized `Content-Length` returns `413 Payload Too Large` before allocating; excessive headers return `431 Request Header Fields Too Large`.
- **Slowloris Protection:** Every accepted TCP socket enforces `read_timeout` and `write_timeout`, returning `408 Request Timeout` on stalled connections without blocking healthy clients.
- **Concurrent Socket I/O:** Connection acceptance, header/body parsing, and response flushing run across bounded worker threads with `503 Service Unavailable` backpressure.
- **Security Headers & CRLF Protection:** `app.enable_security_headers()` sets `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, and `X-XSS-Protection: 0`. Response headers are automatically stripped of `\r`/`\n` to prevent header injection.
- **Secret Redaction in Logs:** `import logging` automatically redacts sensitive keys (`password`, `secret`, `token`, `authorization`, `api_key`, `jwt`, `cookie`) to `"[REDACTED]"`.

---

## 2. TLS / HTTPS Deployment Architecture

Likha's built-in HTTP server intentionally focuses on fast, zero-dependency HTTP/1.1 over localhost/private networks. In production, terminate TLS in front of Likha using a battle-tested reverse proxy (**Caddy**, **Nginx**, **Cloudflare Tunnel**, or a cloud load balancer like **Railway / Render / Fly.io**):

### Option A — Caddy (Automatic Let's Encrypt HTTPS)

```caddyfile
api.example.com {
    reverse_proxy 127.0.0.1:8080
    encode gzip
}
```

### Option B — Nginx with TLS 1.3

```nginx
server {
    listen 443 ssl http2;
    server_name api.example.com;

    ssl_certificate     /etc/letsencrypt/live/api.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/api.example.com/privkey.pem;
    ssl_protocols       TLSv1.2 TLSv1.3;

    client_max_body_size 1m;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_read_timeout 15s;
    }
}
```

Bind Likha to `127.0.0.1:8080` (or `0.0.0.0:8080` inside an isolated container network) so only your TLS reverse proxy can reach it directly.

---

## 3. Secrets & Environment Configuration

- Never commit `.env` files or hardcode `JWT_SECRET` in `.src` files.
- Call `env_load(".env")` for local development — it **never** overwrites environment variables already injected by Docker, Kubernetes, Railway, or Fly.io.
- Call `env_require("JWT_SECRET")` at startup so misconfigured deployments fail fast with a clear error before accepting traffic.
- Generate strong 256-bit secrets with `crypto.random_hex(32)` and compare API keys with `crypto.constant_time_eq(a, b)`.

---

## 4. SQLite Durability & Clean Shutdown

- File-backed SQLite databases automatically enable `PRAGMA journal_mode = WAL`, `PRAGMA synchronous = NORMAL`, `PRAGMA foreign_keys = ON`, and `PRAGMA busy_timeout = 5000`.
- Always use parameterized queries (`db.execute("... VALUES (?)", [val])`) and `db.migrate([...])` for atomic transactional schema upgrades.
- On shutdown (`app.stop()`), call `db.checkpoint()` and `db.close()` (also executed automatically when the `DatabaseHandle` drops) so WAL frames are cleanly flushed to disk.

---

## 5. Reproducible Container Builds

Use `likha install --frozen` + `likha build --emit exe --release` in your multi-stage `Dockerfile`:

```dockerfile
RUN likha install --frozen && \
    likha check && \
    likha build --emit exe --release -o /app/server
```

That verifies every dependency's SHA-256 checksum against `likha.lock` and compiles your app + packages into a single standalone native binary.
