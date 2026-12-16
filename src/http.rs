use std::cell::RefCell;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use crate::interpreter::RuntimeError;
use crate::json;
use crate::value::Value;

pub const DEFAULT_MAX_BODY_BYTES: usize = 1_048_576; // 1 MiB
pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_MAX_CONCURRENT: usize = 64;
const MAX_HEADER_COUNT: usize = 100;
const MAX_HEADER_LINE_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
enum RouteSegment {
    Static(String),
    Param(String),
}

#[derive(Clone)]
struct RouteEntry {
    method: String,
    pattern: String,
    segments: Vec<RouteSegment>,
    handler: Value,
}

struct ServerState {
    routes: Vec<RouteEntry>,
    before_middleware: Vec<Value>,
    after_middleware: Vec<Value>,
    not_found_handler: Option<Value>,
    cors_origin: Option<String>,
    max_body_bytes: usize,
    timeout_ms: u64,
    max_concurrent: usize,
    security_headers: bool,
    stop_flag: Arc<AtomicBool>,
}

/// First-class Likha HTTP server object created via `http.create_server()`.
pub struct HttpServerHandle {
    state: RefCell<ServerState>,
}

impl fmt::Debug for HttpServerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.state.borrow().routes.len();
        write!(f, "<http.Server ({} route(s))>", count)
    }
}

impl PartialEq for HttpServerHandle {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl HttpServerHandle {
    pub fn new() -> Self {
        Self {
            state: RefCell::new(ServerState {
                routes: Vec::new(),
                before_middleware: Vec::new(),
                after_middleware: Vec::new(),
                not_found_handler: None,
                cors_origin: None,
                max_body_bytes: DEFAULT_MAX_BODY_BYTES,
                timeout_ms: DEFAULT_TIMEOUT_MS,
                max_concurrent: DEFAULT_MAX_CONCURRENT,
                security_headers: false,
                stop_flag: Arc::new(AtomicBool::new(false)),
            }),
        }
    }

    pub fn set_max_body_size(&self, bytes: usize) {
        self.state.borrow_mut().max_body_bytes = bytes;
    }

    pub fn set_timeout_ms(&self, ms: u64) {
        self.state.borrow_mut().timeout_ms = ms;
    }

    pub fn set_max_concurrent(&self, limit: usize) {
        self.state.borrow_mut().max_concurrent = limit.max(1);
    }

    pub fn enable_security_headers(&self) {
        self.state.borrow_mut().security_headers = true;
    }

    pub fn request_stop(&self) {
        self.state.borrow().stop_flag.store(true, Ordering::SeqCst);
    }

    pub fn reset_stop(&self) {
        self.state.borrow().stop_flag.store(false, Ordering::SeqCst);
    }

    pub fn add_route(
        &self,
        method: &str,
        pattern: &str,
        handler: Value,
        line: usize,
        column: usize,
    ) -> Result<(), RuntimeError> {
        let normalized_method = method.trim().to_ascii_uppercase();
        if normalized_method.is_empty() {
            return Err(RuntimeError {
                message: "HTTP route method cannot be empty.".to_string(),
                line,
                column,
            });
        }
        let normalized_pattern = normalize_pattern(pattern, line, column)?;
        let segments = parse_route_segments(&normalized_pattern);
        self.state.borrow_mut().routes.push(RouteEntry {
            method: normalized_method,
            pattern: normalized_pattern,
            segments,
            handler,
        });
        Ok(())
    }

    pub fn add_before_middleware(&self, handler: Value) {
        self.state.borrow_mut().before_middleware.push(handler);
    }

    pub fn add_after_middleware(&self, handler: Value) {
        self.state.borrow_mut().after_middleware.push(handler);
    }

    pub fn set_not_found(&self, handler: Value) {
        self.state.borrow_mut().not_found_handler = Some(handler);
    }

    pub fn enable_cors(&self, origin: String) {
        self.state.borrow_mut().cors_origin = Some(origin);
    }

    pub fn route_count(&self) -> usize {
        self.state.borrow().routes.len()
    }

    pub fn list_routes(&self) -> Value {
        let state = self.state.borrow();
        let list: Vec<Value> = state
            .routes
            .iter()
            .map(|r| {
                Value::new_dict(vec![
                    ("method".to_string(), Value::String(r.method.clone())),
                    ("pattern".to_string(), Value::String(r.pattern.clone())),
                ])
            })
            .collect();
        Value::new_list(list)
    }
}

impl Default for HttpServerHandle {
    fn default() -> Self {
        Self::new()
    }
}

struct ParsedRequest {
    method: String,
    path: String,
    raw_path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: String,
}

impl ParsedRequest {
    fn into_likha_value(self, params: Vec<(String, Value)>) -> Value {
        let headers_val: Vec<(String, Value)> = self
            .headers
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        let query_val: Vec<(String, Value)> = self
            .query
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        let parsed_json = parse_optional_json_body(&headers_val, &self.body);
        Value::new_dict(vec![
            ("method".to_string(), Value::String(self.method)),
            ("path".to_string(), Value::String(self.path)),
            ("raw_path".to_string(), Value::String(self.raw_path)),
            ("params".to_string(), Value::new_dict(params)),
            ("query".to_string(), Value::new_dict(query_val)),
            ("headers".to_string(), Value::new_dict(headers_val)),
            ("body".to_string(), Value::String(self.body)),
            ("json".to_string(), parsed_json),
        ])
    }
}

enum InboundEvent {
    Request {
        req: ParsedRequest,
        resp_tx: mpsc::Sender<String>,
    },
    DirectHandled,
}

enum ReadRequestOutcome {
    Ok(ParsedRequest),
    Empty,
    BadRequest(String),
    Timeout,
    TooLarge(usize),
    HeadersTooLarge,
}

struct ActiveWorkerGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for ActiveWorkerGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Starts a hardened, concurrent HTTP/1.1 server for an `HttpServerHandle`.
/// Socket I/O, request-body/header validation, and timeouts run concurrently across bounded
/// worker threads while Likha route/middleware handlers dispatch safely on the runtime thread.
pub fn serve_server<F>(
    server: &HttpServerHandle,
    addr: &str,
    max_requests: Option<usize>,
    mut invoke_handler: F,
    line: usize,
    column: usize,
) -> Result<(), RuntimeError>
where
    F: FnMut(Value, Vec<Value>) -> Result<Value, RuntimeError>,
{
    server.reset_stop();
    let (max_body_bytes, timeout_ms, max_concurrent, stop_flag) = {
        let st = server.state.borrow();
        (
            st.max_body_bytes,
            st.timeout_ms,
            st.max_concurrent,
            Arc::clone(&st.stop_flag),
        )
    };

    let listener = TcpListener::bind(addr).map_err(|e| RuntimeError {
        message: format!("http server failed to bind '{}': {}", addr, e),
        line,
        column,
    })?;
    let _ = listener.set_nonblocking(true);

    let (work_tx, work_rx) = mpsc::sync_channel::<InboundEvent>(max_concurrent.max(8));
    let active_workers = Arc::new(AtomicUsize::new(0));

    let accept_stop = Arc::clone(&stop_flag);
    let accept_workers = Arc::clone(&active_workers);
    let accept_tx = work_tx.clone();
    let accept_handle = thread::spawn(move || {
        let timeout = Duration::from_millis(timeout_ms.max(100));
        while !accept_stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let prev = accept_workers.fetch_add(1, Ordering::SeqCst);
                    if prev >= max_concurrent {
                        accept_workers.fetch_sub(1, Ordering::SeqCst);
                        let resp = build_json_status_response(
                            503,
                            "Service Unavailable",
                            "Server concurrency limit reached; retry shortly.",
                        );
                        write_and_close(&mut stream, &resp);
                        let _ = accept_tx.try_send(InboundEvent::DirectHandled);
                        continue;
                    }

                    let worker_counter = Arc::clone(&accept_workers);
                    let worker_tx = accept_tx.clone();
                    thread::spawn(move || {
                        let _guard = ActiveWorkerGuard {
                            counter: worker_counter,
                        };
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(timeout));
                        let _ = stream.set_write_timeout(Some(timeout));

                        match read_parsed_request_checked(&stream, max_body_bytes) {
                            ReadRequestOutcome::Ok(req) => {
                                let (resp_tx, resp_rx) = mpsc::channel::<String>();
                                if worker_tx
                                    .send(InboundEvent::Request { req, resp_tx })
                                    .is_ok()
                                {
                                    let wait = timeout.max(Duration::from_secs(10));
                                    if let Ok(raw_resp) = resp_rx.recv_timeout(wait) {
                                        write_and_close(&mut stream, &raw_resp);
                                    }
                                }
                            }
                            ReadRequestOutcome::TooLarge(limit) => {
                                let resp = build_json_status_response(
                                    413,
                                    "Payload Too Large",
                                    &format!(
                                        "Request body exceeds maximum size of {} bytes.",
                                        limit
                                    ),
                                );
                                write_and_close(&mut stream, &resp);
                                let _ = worker_tx.try_send(InboundEvent::DirectHandled);
                            }
                            ReadRequestOutcome::HeadersTooLarge => {
                                let resp = build_json_status_response(
                                    431,
                                    "Request Header Fields Too Large",
                                    "Request headers exceed allowed count or size limit.",
                                );
                                write_and_close(&mut stream, &resp);
                                let _ = worker_tx.try_send(InboundEvent::DirectHandled);
                            }
                            ReadRequestOutcome::Timeout => {
                                let resp = build_json_status_response(
                                    408,
                                    "Request Timeout",
                                    "Timed out waiting for complete HTTP request.",
                                );
                                write_and_close(&mut stream, &resp);
                                let _ = worker_tx.try_send(InboundEvent::DirectHandled);
                            }
                            ReadRequestOutcome::BadRequest(msg) => {
                                let resp = build_json_status_response(400, "Bad Request", &msg);
                                write_and_close(&mut stream, &resp);
                                let _ = worker_tx.try_send(InboundEvent::DirectHandled);
                            }
                            ReadRequestOutcome::Empty => {}
                        }
                    });
                }
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    });
    drop(work_tx);

    let mut handled = 0usize;
    loop {
        if stop_flag.load(Ordering::SeqCst) {
            break;
        }
        if let Some(limit) = max_requests {
            if handled >= limit {
                break;
            }
        }

        let event = match work_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(ev) => ev,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };

        match event {
            InboundEvent::DirectHandled => {
                handled += 1;
            }
            InboundEvent::Request { req, resp_tx } => {
                let (
                    cors_origin,
                    security_headers,
                    matched_route,
                    allowed_methods,
                    not_found_handler,
                    before_mw,
                    after_mw,
                ) = {
                    let state = server.state.borrow();
                    let mut exact: Option<(Value, Vec<(String, Value)>)> = None;
                    let mut allowed: Vec<String> = Vec::new();

                    for route in &state.routes {
                        if let Some(params) = match_route(&route.segments, &req.path) {
                            if route.method == req.method || route.method == "ANY" {
                                exact = Some((route.handler.clone(), params));
                                break;
                            }
                            if !allowed.contains(&route.method) {
                                allowed.push(route.method.clone());
                            }
                        }
                    }

                    (
                        state.cors_origin.clone(),
                        state.security_headers,
                        exact,
                        allowed,
                        state.not_found_handler.clone(),
                        state.before_middleware.clone(),
                        state.after_middleware.clone(),
                    )
                };

                let raw_response = if req.method == "OPTIONS"
                    && matched_route.is_none()
                    && cors_origin.is_some()
                {
                    let mut hdrs = Vec::new();
                    apply_cors_headers(&mut hdrs, cors_origin.as_deref());
                    if security_headers {
                        apply_security_headers(&mut hdrs);
                    }
                    build_raw_response(204, &hdrs, "")
                } else {
                    let req_method = req.method.clone();
                    let req_path = req.path.clone();
                    let (matched_handler, params) = match matched_route {
                        Some((h, p)) => (Some(h), p),
                        None => (None, Vec::new()),
                    };
                    let req_val = req.into_likha_value(params);

                    // 1. Run `before` middleware (`app.use(fn(req))`). Non-null return short-circuits.
                    let mut short_circuit: Option<Value> = None;
                    for mw in before_mw {
                        match invoke_handler(mw, vec![req_val.clone()]) {
                            Ok(Value::Null) => {}
                            Ok(resp) => {
                                short_circuit = Some(resp);
                                break;
                            }
                            Err(err) => {
                                short_circuit = Some(make_error_response_dict(500, &err.message));
                                break;
                            }
                        }
                    }

                    // 2. Dispatch route handler (if not short-circuited by middleware).
                    let initial_resp = if let Some(resp) = short_circuit {
                        resp
                    } else if let Some(handler) = matched_handler {
                        match invoke_handler(handler, vec![req_val.clone()]) {
                            Ok(resp) => resp,
                            Err(err) => make_error_response_dict(500, &err.message),
                        }
                    } else if !allowed_methods.is_empty() {
                        let allow_header = allowed_methods.join(", ");
                        let body = json::stringify(&Value::new_dict(vec![
                            (
                                "error".to_string(),
                                Value::String("Method Not Allowed".to_string()),
                            ),
                            ("method".to_string(), Value::String(req_method)),
                            ("path".to_string(), Value::String(req_path)),
                            ("allowed".to_string(), Value::String(allow_header.clone())),
                        ]))
                        .unwrap_or_else(|_| "{\"error\":\"Method Not Allowed\"}".to_string());
                        Value::new_dict(vec![
                            ("status".to_string(), Value::Number(405.0)),
                            (
                                "headers".to_string(),
                                Value::new_dict(vec![
                                    (
                                        "Content-Type".to_string(),
                                        Value::String(
                                            "application/json; charset=utf-8".to_string(),
                                        ),
                                    ),
                                    ("Allow".to_string(), Value::String(allow_header)),
                                ]),
                            ),
                            ("body".to_string(), Value::String(body)),
                        ])
                    } else if let Some(nf_handler) = not_found_handler {
                        match invoke_handler(nf_handler, vec![req_val.clone()]) {
                            Ok(resp) => resp,
                            Err(err) => make_error_response_dict(500, &err.message),
                        }
                    } else {
                        let body = json::stringify(&Value::new_dict(vec![
                            ("error".to_string(), Value::String("Not Found".to_string())),
                            ("method".to_string(), Value::String(req_method)),
                            ("path".to_string(), Value::String(req_path)),
                        ]))
                        .unwrap_or_else(|_| "{\"error\":\"Not Found\"}".to_string());
                        Value::new_dict(vec![
                            ("status".to_string(), Value::Number(404.0)),
                            (
                                "headers".to_string(),
                                Value::new_dict(vec![(
                                    "Content-Type".to_string(),
                                    Value::String("application/json; charset=utf-8".to_string()),
                                )]),
                            ),
                            ("body".to_string(), Value::String(body)),
                        ])
                    };

                    // 3. Normalize response & run `after` middleware hooks (`app.after(fn(req, res))`).
                    let mut resp_dict = normalize_to_response_dict(&initial_resp);
                    for amw in after_mw {
                        match invoke_handler(amw, vec![req_val.clone(), resp_dict.clone()]) {
                            Ok(Value::Null) => {}
                            Ok(updated) => resp_dict = normalize_to_response_dict(&updated),
                            Err(err) => {
                                resp_dict = make_error_response_dict(500, &err.message);
                                break;
                            }
                        }
                    }

                    format_http_response_full(&resp_dict, cors_origin.as_deref(), security_headers)
                };

                let _ = resp_tx.send(raw_response);
                handled += 1;
            }
        }
    }

    // Graceful shutdown: stop accepting new connections and wait briefly for in-flight writes.
    stop_flag.store(true, Ordering::SeqCst);
    let _ = accept_handle.join();
    let drain_deadline = Instant::now() + Duration::from_secs(1);
    while active_workers.load(Ordering::SeqCst) > 0 && Instant::now() < drain_deadline {
        thread::sleep(Duration::from_millis(5));
    }

    Ok(())
}

const MAX_CLIENT_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_CLIENT_HEADERS: usize = 128;

/// Pure-Rust synchronous HTTP/1.1 client for `http.get`, `http.post`, and `http.request`.
pub fn send_http_request(
    method: &str,
    url: &str,
    body: Option<&Value>,
    extra_headers: &[(String, String)],
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    let err = |msg: String| RuntimeError {
        message: msg,
        line,
        column,
    };

    if method.contains(['\r', '\n', ' ']) || method.trim().is_empty() {
        return Err(err(format!("Invalid HTTP method '{}'.", method)));
    }
    if url.contains(['\r', '\n']) {
        return Err(err(
            "HTTP URL must not contain CR or LF characters.".to_string()
        ));
    }

    let (host, port, path) = parse_http_url(url, line, column)?;
    let mut headers: Vec<(String, String)> = Vec::with_capacity(extra_headers.len() + 4);
    for (k, v) in extra_headers {
        if k.contains(['\r', '\n', ':']) || k.trim().is_empty() {
            return Err(err(format!("Invalid HTTP request header name '{}'.", k)));
        }
        headers.push((k.trim().to_string(), sanitize_header_text(v)));
    }

    let connect_addr = format!("{}:{}", host, port);
    let mut stream = TcpStream::connect(&connect_addr).map_err(|e| {
        err(format!(
            "HTTP client failed to connect to '{}': {}",
            connect_addr, e
        ))
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let mut body_str = String::new();
    let mut auto_json = false;
    if let Some(b) = body {
        match b {
            Value::Null => {}
            Value::String(s) => body_str = s.clone(),
            Value::Dict(_) | Value::List(_) | Value::Tuple(_) | Value::Instance(_) => {
                body_str = json::stringify(b)
                    .map_err(|m| err(format!("HTTP client JSON encode error: {}", m)))?;
                auto_json = true;
            }
            other => body_str = other.to_string(),
        }
    }

    if auto_json
        && !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        headers.push((
            "Content-Type".to_string(),
            "application/json; charset=utf-8".to_string(),
        ));
    }

    let host_header = if port == 80 {
        host.clone()
    } else {
        format!("{}:{}", host, port)
    };
    let method_upper = method.trim().to_ascii_uppercase();
    let mut raw_req = format!("{} {} HTTP/1.1\r\n", method_upper, path);
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        raw_req.push_str(&format!("Host: {}\r\n", host_header));
    }
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
    {
        raw_req.push_str("User-Agent: Likha/2.1\r\n");
    }
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("connection"))
    {
        raw_req.push_str("Connection: close\r\n");
    }
    for (k, v) in &headers {
        raw_req.push_str(&format!("{}: {}\r\n", k, v));
    }
    if (!body_str.is_empty() || matches!(method_upper.as_str(), "POST" | "PUT" | "PATCH"))
        && !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-length"))
    {
        raw_req.push_str(&format!("Content-Length: {}\r\n", body_str.len()));
    }
    raw_req.push_str("\r\n");
    raw_req.push_str(&body_str);

    stream
        .write_all(raw_req.as_bytes())
        .map_err(|e| err(format!("HTTP client write failed: {}", e)))?;
    stream
        .flush()
        .map_err(|e| err(format!("HTTP client flush failed: {}", e)))?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    let n = reader
        .read_line(&mut status_line)
        .map_err(|e| err(format!("HTTP client failed to read status line: {}", e)))?;
    if n == 0 {
        return Err(err("HTTP client received empty response.".to_string()));
    }
    let status_parts: Vec<&str> = status_line.split_whitespace().collect();
    let status_code = status_parts
        .get(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            err(format!(
                "Invalid HTTP status line: '{}'",
                status_line.trim()
            ))
        })?;

    let mut resp_headers: Vec<(String, Value)> = Vec::new();
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;

    loop {
        if resp_headers.len() >= MAX_CLIENT_HEADERS {
            return Err(err(format!(
                "HTTP response exceeded maximum header count ({}).",
                MAX_CLIENT_HEADERS
            )));
        }
        let mut hline = String::new();
        let read = reader
            .read_line(&mut hline)
            .map_err(|e| err(format!("HTTP client header read failed: {}", e)))?;
        if read == 0 {
            break;
        }
        let trimmed = hline.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                let parsed_len = val
                    .parse::<usize>()
                    .map_err(|_| err(format!("Invalid Content-Length header '{}'.", val)))?;
                if parsed_len > MAX_CLIENT_RESPONSE_BYTES {
                    return Err(err(format!(
                        "HTTP response Content-Length ({}) exceeds client limit ({} bytes).",
                        parsed_len, MAX_CLIENT_RESPONSE_BYTES
                    )));
                }
                content_length = Some(parsed_len);
            } else if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            }
            if let Some((_, existing)) = resp_headers.iter_mut().find(|(ek, _)| ek == &key) {
                *existing = Value::String(val);
            } else {
                resp_headers.push((key, Value::String(val)));
            }
        }
    }

    let resp_body = if is_chunked {
        read_chunked_body(&mut reader, line, column)?
    } else if let Some(len) = content_length {
        let mut buf = vec![0u8; len];
        reader
            .read_exact(&mut buf)
            .map_err(|e| err(format!("HTTP client body read failed: {}", e)))?;
        String::from_utf8_lossy(&buf).to_string()
    } else {
        let mut buf = Vec::new();
        let mut limited = reader.take((MAX_CLIENT_RESPONSE_BYTES + 1) as u64);
        limited
            .read_to_end(&mut buf)
            .map_err(|e| err(format!("HTTP client body read failed: {}", e)))?;
        if buf.len() > MAX_CLIENT_RESPONSE_BYTES {
            return Err(err(format!(
                "HTTP response body exceeded client limit ({} bytes).",
                MAX_CLIENT_RESPONSE_BYTES
            )));
        }
        String::from_utf8_lossy(&buf).to_string()
    };

    let parsed_json = parse_optional_json_body(&resp_headers, &resp_body);
    Ok(Value::new_dict(vec![
        ("status".to_string(), Value::Number(status_code as f64)),
        ("headers".to_string(), Value::new_dict(resp_headers)),
        ("body".to_string(), Value::String(resp_body)),
        ("json".to_string(), parsed_json),
    ]))
}

fn read_chunked_body<R: BufRead>(
    reader: &mut R,
    line: usize,
    column: usize,
) -> Result<String, RuntimeError> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line).unwrap_or(0) == 0 {
            break;
        }
        let hex = size_line.trim().split(';').next().unwrap_or("0");
        let size = usize::from_str_radix(hex, 16).map_err(|_| RuntimeError {
            message: format!("Invalid HTTP chunk size '{}'.", hex),
            line,
            column,
        })?;
        if size == 0 {
            break;
        }
        if out.len().saturating_add(size) > MAX_CLIENT_RESPONSE_BYTES {
            return Err(RuntimeError {
                message: format!(
                    "HTTP chunked response exceeded client limit ({} bytes).",
                    MAX_CLIENT_RESPONSE_BYTES
                ),
                line,
                column,
            });
        }
        let mut chunk = vec![0u8; size];
        if reader.read_exact(&mut chunk).is_err() {
            break;
        }
        out.extend_from_slice(&chunk);
        let mut crlf = String::new();
        let _ = reader.read_line(&mut crlf);
    }
    Ok(String::from_utf8_lossy(&out).to_string())
}

fn parse_http_url(
    url: &str,
    line: usize,
    column: usize,
) -> Result<(String, u16, String), RuntimeError> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") {
        return Err(RuntimeError {
            message: "HTTPS is not yet supported in the built-in HTTP client; use http:// URLs."
                .to_string(),
            line,
            column,
        });
    }
    let Some(rest) = trimmed.strip_prefix("http://") else {
        return Err(RuntimeError {
            message: format!("HTTP client URL '{}' must start with 'http://'.", url),
            line,
            column,
        });
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() {
        return Err(RuntimeError {
            message: format!("Missing host in URL '{}'.", url),
            line,
            column,
        });
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => {
            let parsed = p.parse::<u16>().map_err(|_| RuntimeError {
                message: format!("Invalid port '{}' in URL '{}'.", p, url),
                line,
                column,
            })?;
            (h.to_string(), parsed)
        }
        None => (authority.to_string(), 80),
    };
    Ok((host, port, path))
}

fn make_error_response_dict(status: u16, message: &str) -> Value {
    let body = json::stringify(&Value::new_dict(vec![
        (
            "error".to_string(),
            Value::String("Internal Server Error".to_string()),
        ),
        ("message".to_string(), Value::String(message.to_string())),
    ]))
    .unwrap_or_else(|_| "{\"error\":\"Internal Server Error\"}".to_string());
    Value::new_dict(vec![
        ("status".to_string(), Value::Number(status as f64)),
        (
            "headers".to_string(),
            Value::new_dict(vec![(
                "Content-Type".to_string(),
                Value::String("application/json; charset=utf-8".to_string()),
            )]),
        ),
        ("body".to_string(), Value::String(body)),
    ])
}

fn normalize_to_response_dict(val: &Value) -> Value {
    match val {
        Value::Dict(entries) => {
            let borrowed = entries.borrow();
            let is_response_dict = borrowed
                .iter()
                .any(|(k, _)| matches!(k.as_str(), "status" | "body" | "headers"));
            if !is_response_dict {
                let json_body = json::stringify(val).unwrap_or_else(|_| val.to_string());
                return Value::new_dict(vec![
                    ("status".to_string(), Value::Number(200.0)),
                    (
                        "headers".to_string(),
                        Value::new_dict(vec![(
                            "Content-Type".to_string(),
                            Value::String("application/json; charset=utf-8".to_string()),
                        )]),
                    ),
                    ("body".to_string(), Value::String(json_body)),
                ]);
            }
            let mut status = 200.0;
            let mut body = String::new();
            let mut headers_val: Option<Value> = None;
            for (k, v) in borrowed.iter() {
                match k.as_str() {
                    "status" => {
                        if let Value::Number(n) = v {
                            status = *n;
                        }
                    }
                    "body" => {
                        body = match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                    }
                    "headers" => {
                        if matches!(v, Value::Dict(_)) {
                            headers_val = Some(v.clone());
                        }
                    }
                    _ => {}
                }
            }
            let headers = headers_val.unwrap_or_else(|| {
                Value::new_dict(vec![(
                    "Content-Type".to_string(),
                    Value::String("text/plain; charset=utf-8".to_string()),
                )])
            });
            Value::new_dict(vec![
                ("status".to_string(), Value::Number(status)),
                ("headers".to_string(), headers),
                ("body".to_string(), Value::String(body)),
            ])
        }
        other => Value::new_dict(vec![
            ("status".to_string(), Value::Number(200.0)),
            (
                "headers".to_string(),
                Value::new_dict(vec![(
                    "Content-Type".to_string(),
                    Value::String("text/plain; charset=utf-8".to_string()),
                )]),
            ),
            ("body".to_string(), Value::String(other.to_string())),
        ]),
    }
}

/// Starts a low-level synchronous HTTP/1.1 server on `addr`, invoking `dispatch(req_value)`
/// for each incoming request. If `max_requests` is `Some(n)`, exits cleanly after `n` requests.
pub fn serve_http<F>(
    addr: &str,
    max_requests: Option<usize>,
    mut dispatch: F,
    line: usize,
    column: usize,
) -> Result<(), RuntimeError>
where
    F: FnMut(Value) -> Result<Value, RuntimeError>,
{
    let listener = TcpListener::bind(addr).map_err(|e| RuntimeError {
        message: format!("http_serve() failed to bind '{}': {}", addr, e),
        line,
        column,
    })?;

    let mut handled = 0usize;
    for stream_res in listener.incoming() {
        let mut stream = match stream_res {
            Ok(s) => s,
            Err(_) => continue,
        };

        let _ = stream.set_read_timeout(Some(Duration::from_millis(DEFAULT_TIMEOUT_MS)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(DEFAULT_TIMEOUT_MS)));
        match read_parsed_request_checked(&stream, DEFAULT_MAX_BODY_BYTES) {
            ReadRequestOutcome::Ok(req) => {
                let req_val = req.into_likha_value(Vec::new());
                let response = match dispatch(req_val) {
                    Ok(resp_val) => format_http_response(&resp_val),
                    Err(err) => build_raw_response(
                        500,
                        &[(
                            "Content-Type".to_string(),
                            "text/plain; charset=utf-8".to_string(),
                        )],
                        &format!("Internal Server Error: {}", err.message),
                    ),
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
            ReadRequestOutcome::TooLarge(limit) => {
                let resp = build_json_status_response(
                    413,
                    "Payload Too Large",
                    &format!("Request body exceeds maximum size of {} bytes.", limit),
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            ReadRequestOutcome::HeadersTooLarge => {
                let resp = build_json_status_response(
                    431,
                    "Request Header Fields Too Large",
                    "Request headers exceed allowed count or size limit.",
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            ReadRequestOutcome::Timeout => {
                let resp = build_json_status_response(
                    408,
                    "Request Timeout",
                    "Timed out waiting for complete HTTP request.",
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            ReadRequestOutcome::BadRequest(msg) => {
                let resp = build_json_status_response(400, "Bad Request", &msg);
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            ReadRequestOutcome::Empty => {}
        }

        handled += 1;
        if let Some(limit) = max_requests {
            if handled >= limit {
                break;
            }
        }
    }

    Ok(())
}

fn normalize_pattern(pattern: &str, line: usize, column: usize) -> Result<String, RuntimeError> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() || !trimmed.starts_with('/') {
        return Err(RuntimeError {
            message: format!("HTTP route pattern '{}' must start with '/'.", pattern),
            line,
            column,
        });
    }
    if trimmed.len() > 1 {
        Ok(trimmed.trim_end_matches('/').to_string())
    } else {
        Ok("/".to_string())
    }
}

fn parse_route_segments(pattern: &str) -> Vec<RouteSegment> {
    if pattern == "/" {
        return Vec::new();
    }
    pattern
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            if let Some(param) = seg.strip_prefix(':') {
                RouteSegment::Param(param.to_string())
            } else {
                RouteSegment::Static(seg.to_string())
            }
        })
        .collect()
}

fn match_route(segments: &[RouteSegment], req_path: &str) -> Option<Vec<(String, Value)>> {
    let path_parts: Vec<&str> = if req_path == "/" {
        Vec::new()
    } else {
        req_path
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect()
    };

    if path_parts.len() != segments.len() {
        return None;
    }

    let mut params = Vec::new();
    for (seg, actual) in segments.iter().zip(path_parts.iter()) {
        match seg {
            RouteSegment::Static(expected) => {
                if expected != actual {
                    return None;
                }
            }
            RouteSegment::Param(name) => {
                params.push((name.clone(), Value::String(url_decode(actual))));
            }
        }
    }

    Some(params)
}

fn read_parsed_request_checked(stream: &TcpStream, max_body_bytes: usize) -> ReadRequestOutcome {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    match reader.read_line(&mut request_line) {
        Ok(0) => return ReadRequestOutcome::Empty,
        Ok(_) => {}
        Err(ref e)
            if matches!(
                e.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ) =>
        {
            return ReadRequestOutcome::Timeout;
        }
        Err(_) => return ReadRequestOutcome::Empty,
    }
    if request_line.len() > MAX_HEADER_LINE_BYTES {
        return ReadRequestOutcome::HeadersTooLarge;
    }

    let parts: Vec<&str> = request_line
        .trim_end_matches(&['\r', '\n'][..])
        .split_whitespace()
        .collect();
    if parts.len() < 2 {
        return ReadRequestOutcome::BadRequest("Malformed HTTP request line.".to_string());
    }
    let method = parts[0].to_ascii_uppercase();
    let raw_path = parts[1].to_string();
    let (path, query) = split_path_and_query(&raw_path);

    let mut headers: Vec<(String, String)> = Vec::new();
    let mut content_length: usize = 0;

    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(ref e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                return ReadRequestOutcome::Timeout;
            }
            Err(_) => return ReadRequestOutcome::Empty,
        }
        if line.len() > MAX_HEADER_LINE_BYTES {
            return ReadRequestOutcome::HeadersTooLarge;
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADER_COUNT {
            return ReadRequestOutcome::HeadersTooLarge;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                match val.parse::<usize>() {
                    Ok(len) => {
                        if len > max_body_bytes {
                            return ReadRequestOutcome::TooLarge(max_body_bytes);
                        }
                        content_length = len;
                    }
                    Err(_) => {
                        return ReadRequestOutcome::BadRequest(
                            "Invalid Content-Length header.".to_string(),
                        );
                    }
                }
            }
            if let Some((_, existing)) = headers.iter_mut().find(|(ek, _)| ek == &key) {
                *existing = val;
            } else {
                headers.push((key, val));
            }
        }
    }

    let mut body = String::new();
    if content_length > 0 {
        let mut buf = vec![0u8; content_length];
        match reader.read_exact(&mut buf) {
            Ok(()) => {
                body = String::from_utf8_lossy(&buf).to_string();
            }
            Err(ref e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                return ReadRequestOutcome::Timeout;
            }
            Err(_) => {
                return ReadRequestOutcome::BadRequest("Incomplete HTTP request body.".to_string());
            }
        }
    }

    ReadRequestOutcome::Ok(ParsedRequest {
        method,
        path,
        raw_path,
        query,
        headers,
        body,
    })
}

fn write_and_close(stream: &mut TcpStream, response: &str) {
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

fn build_json_status_response(status: u16, error: &str, message: &str) -> String {
    let body = json::stringify(&Value::new_dict(vec![
        ("error".to_string(), Value::String(error.to_string())),
        ("message".to_string(), Value::String(message.to_string())),
    ]))
    .unwrap_or_else(|_| format!("{{\"error\":\"{}\"}}", error));
    build_raw_response(
        status,
        &[(
            "Content-Type".to_string(),
            "application/json; charset=utf-8".to_string(),
        )],
        &body,
    )
}

fn parse_optional_json_body(headers: &[(String, Value)], body: &str) -> Value {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }
    let is_json_header = headers.iter().any(|(k, v)| {
        k == "content-type"
            && matches!(v, Value::String(s) if s.to_ascii_lowercase().contains("application/json"))
    });
    if is_json_header || trimmed.starts_with('{') || trimmed.starts_with('[') {
        json::parse(trimmed).unwrap_or(Value::Null)
    } else {
        Value::Null
    }
}

fn split_path_and_query(raw: &str) -> (String, Vec<(String, String)>) {
    let Some((path, qs)) = raw.split_once('?') else {
        return (raw.to_string(), Vec::new());
    };
    let mut query = Vec::new();
    for pair in qs.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (url_decode(k), url_decode(v)),
            None => (url_decode(pair), String::new()),
        };
        if let Some((_, existing)) = query.iter_mut().find(|(ek, _)| ek == &k) {
            *existing = v;
        } else {
            query.push((k, v));
        }
    }
    (path.to_string(), query)
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(byte) = u8::from_str_radix(hex_str, 16) {
                    out.push(byte);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn apply_cors_headers(headers: &mut Vec<(String, String)>, cors_origin: Option<&str>) {
    let Some(origin) = cors_origin else {
        return;
    };
    let mut ensure = |key: &str, val: &str| {
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
            headers.push((key.to_string(), val.to_string()));
        }
    };
    ensure("Access-Control-Allow-Origin", origin);
    ensure(
        "Access-Control-Allow-Methods",
        "GET, POST, PUT, PATCH, DELETE, OPTIONS",
    );
    ensure(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization",
    );
}

fn apply_security_headers(headers: &mut Vec<(String, String)>) {
    let mut ensure = |key: &str, val: &str| {
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
            headers.push((key.to_string(), val.to_string()));
        }
    };
    ensure("X-Content-Type-Options", "nosniff");
    ensure("X-Frame-Options", "DENY");
    ensure("Referrer-Policy", "no-referrer");
    ensure("X-XSS-Protection", "0");
}

fn sanitize_header_text(s: &str) -> String {
    s.chars().filter(|&c| c != '\r' && c != '\n').collect()
}

fn format_http_response(val: &Value) -> String {
    format_http_response_full(val, None, false)
}

fn format_http_response_full(
    val: &Value,
    cors_origin: Option<&str>,
    security_headers: bool,
) -> String {
    match val {
        Value::Dict(entries) => {
            let borrowed = entries.borrow();
            let mut status: u16 = 200;
            let mut body = String::new();
            let mut headers: Vec<(String, String)> = Vec::new();
            let mut is_response_dict = false;

            for (k, v) in borrowed.iter() {
                match k.as_str() {
                    "status" => {
                        is_response_dict = true;
                        if let Value::Number(n) = v {
                            status = *n as u16;
                        }
                    }
                    "body" => {
                        is_response_dict = true;
                        body = match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                    }
                    "headers" => {
                        is_response_dict = true;
                        if let Value::Dict(hdrs) = v {
                            for (hk, hv) in hdrs.borrow().iter() {
                                headers.push((hk.clone(), hv.to_string()));
                            }
                        }
                    }
                    _ => {}
                }
            }

            if !is_response_dict {
                headers.push((
                    "Content-Type".to_string(),
                    "application/json; charset=utf-8".to_string(),
                ));
                apply_cors_headers(&mut headers, cors_origin);
                if security_headers {
                    apply_security_headers(&mut headers);
                }
                let json_body = json::stringify(val).unwrap_or_else(|_| val.to_string());
                return build_raw_response(200, &headers, &json_body);
            }

            if !headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            {
                headers.push((
                    "Content-Type".to_string(),
                    "text/plain; charset=utf-8".to_string(),
                ));
            }
            apply_cors_headers(&mut headers, cors_origin);
            if security_headers {
                apply_security_headers(&mut headers);
            }
            build_raw_response(status, &headers, &body)
        }
        other => {
            let mut headers = vec![(
                "Content-Type".to_string(),
                "text/plain; charset=utf-8".to_string(),
            )];
            apply_cors_headers(&mut headers, cors_origin);
            if security_headers {
                apply_security_headers(&mut headers);
            }
            build_raw_response(200, &headers, &other.to_string())
        }
    }
}

fn build_raw_response(status: u16, headers: &[(String, String)], body: &str) -> String {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    };

    let mut out = format!("HTTP/1.1 {} {}\r\n", status, reason);
    for (k, v) in headers {
        let safe_k = sanitize_header_text(k);
        let safe_v = sanitize_header_text(v);
        if !safe_k.is_empty() {
            out.push_str(&format!("{}: {}\r\n", safe_k, safe_v));
        }
    }
    out.push_str(&format!("Content-Length: {}\r\n", body.len()));
    out.push_str("Connection: close\r\n\r\n");
    out.push_str(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_query_strings_and_formats_responses() {
        let (path, q) = split_path_and_query("/api/users?name=Romar+Dev&page=2");
        assert_eq!(path, "/api/users");
        assert_eq!(
            q,
            vec![
                ("name".to_string(), "Romar Dev".to_string()),
                ("page".to_string(), "2".to_string()),
            ]
        );

        let resp = format_http_response(&Value::new_dict(vec![
            ("status".into(), Value::Number(201.0)),
            (
                "headers".into(),
                Value::new_dict(vec![(
                    "Content-Type".into(),
                    Value::String("application/json".into()),
                )]),
            ),
            ("body".into(), Value::String("{\"ok\":true}".into())),
        ]));
        assert!(resp.starts_with("HTTP/1.1 201 Created\r\n"));
        assert!(resp.contains("Content-Type: application/json\r\n"));
        assert!(resp.ends_with("\r\n\r\n{\"ok\":true}"));
    }

    #[test]
    fn matches_static_and_parameterized_routes_and_parses_urls() {
        let segs = parse_route_segments("/students/:id/courses/:code");
        let params = match_route(&segs, "/students/42/courses/BSIT%20101").expect("should match");
        assert_eq!(
            params,
            vec![
                ("id".to_string(), Value::String("42".into())),
                ("code".to_string(), Value::String("BSIT 101".into())),
            ]
        );
        assert!(match_route(&segs, "/students/42").is_none());
        assert!(match_route(&parse_route_segments("/"), "/").is_some());

        let (host, port, path) =
            parse_http_url("http://127.0.0.1:8080/api/items?a=1", 1, 1).unwrap();
        assert_eq!(host, "127.0.0.1");
        assert_eq!(port, 8080);
        assert_eq!(path, "/api/items?a=1");
        assert!(parse_http_url("https://example.com", 1, 1).is_err());
    }
}
