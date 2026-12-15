use std::cell::RefCell;
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use crate::interpreter::RuntimeError;
use crate::json;
use crate::value::Value;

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
    not_found_handler: Option<Value>,
    cors_origin: Option<String>,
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
                not_found_handler: None,
                cors_origin: None,
            }),
        }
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
    query: Vec<(String, Value)>,
    headers: Vec<(String, Value)>,
    body: String,
}

impl ParsedRequest {
    fn into_likha_value(self, params: Vec<(String, Value)>) -> Value {
        let parsed_json = parse_optional_json_body(&self.headers, &self.body);
        Value::new_dict(vec![
            ("method".to_string(), Value::String(self.method)),
            ("path".to_string(), Value::String(self.path)),
            ("raw_path".to_string(), Value::String(self.raw_path)),
            ("params".to_string(), Value::new_dict(params)),
            ("query".to_string(), Value::new_dict(self.query)),
            ("headers".to_string(), Value::new_dict(self.headers)),
            ("body".to_string(), Value::String(self.body)),
            ("json".to_string(), parsed_json),
        ])
    }
}

/// Starts a routed HTTP/1.1 server for an `HttpServerHandle`.
pub fn serve_server<F>(
    server: &HttpServerHandle,
    addr: &str,
    max_requests: Option<usize>,
    mut invoke_handler: F,
    line: usize,
    column: usize,
) -> Result<(), RuntimeError>
where
    F: FnMut(Value, Value) -> Result<Value, RuntimeError>,
{
    let listener = TcpListener::bind(addr).map_err(|e| RuntimeError {
        message: format!("http server failed to bind '{}': {}", addr, e),
        line,
        column,
    })?;

    let mut handled = 0usize;
    for stream_res in listener.incoming() {
        let mut stream = match stream_res {
            Ok(s) => s,
            Err(_) => continue,
        };

        if let Some(req) = read_parsed_request(&stream) {
            let (cors_origin, matched_route, allowed_methods, not_found_handler) = {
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
                    exact,
                    allowed,
                    state.not_found_handler.clone(),
                )
            };

            let raw_response = if req.method == "OPTIONS" && matched_route.is_none() && cors_origin.is_some() {
                let mut hdrs = Vec::new();
                apply_cors_headers(&mut hdrs, cors_origin.as_deref());
                build_raw_response(204, &hdrs, "")
            } else if let Some((handler, params)) = matched_route {
                let req_val = req.into_likha_value(params);
                match invoke_handler(handler, req_val) {
                    Ok(resp_val) => format_http_response_with_cors(&resp_val, cors_origin.as_deref()),
                    Err(err) => {
                        let mut hdrs = vec![(
                            "Content-Type".to_string(),
                            "application/json; charset=utf-8".to_string(),
                        )];
                        apply_cors_headers(&mut hdrs, cors_origin.as_deref());
                        let err_body = json::stringify(&Value::new_dict(vec![
                            ("error".to_string(), Value::String("Internal Server Error".to_string())),
                            ("message".to_string(), Value::String(err.message)),
                        ]))
                        .unwrap_or_else(|_| "{\"error\":\"Internal Server Error\"}".to_string());
                        build_raw_response(500, &hdrs, &err_body)
                    }
                }
            } else if !allowed_methods.is_empty() {
                let allow_header = allowed_methods.join(", ");
                let mut hdrs = vec![
                    (
                        "Content-Type".to_string(),
                        "application/json; charset=utf-8".to_string(),
                    ),
                    ("Allow".to_string(), allow_header.clone()),
                ];
                apply_cors_headers(&mut hdrs, cors_origin.as_deref());
                let body = json::stringify(&Value::new_dict(vec![
                    ("error".to_string(), Value::String("Method Not Allowed".to_string())),
                    ("method".to_string(), Value::String(req.method)),
                    ("path".to_string(), Value::String(req.path)),
                    ("allowed".to_string(), Value::String(allow_header)),
                ]))
                .unwrap_or_else(|_| "{\"error\":\"Method Not Allowed\"}".to_string());
                build_raw_response(405, &hdrs, &body)
            } else if let Some(nf_handler) = not_found_handler {
                let req_val = req.into_likha_value(Vec::new());
                match invoke_handler(nf_handler, req_val) {
                    Ok(resp_val) => format_http_response_with_cors(&resp_val, cors_origin.as_deref()),
                    Err(err) => {
                        let mut hdrs = vec![(
                            "Content-Type".to_string(),
                            "text/plain; charset=utf-8".to_string(),
                        )];
                        apply_cors_headers(&mut hdrs, cors_origin.as_deref());
                        build_raw_response(500, &hdrs, &format!("Internal Server Error: {}", err.message))
                    }
                }
            } else {
                let mut hdrs = vec![(
                    "Content-Type".to_string(),
                    "application/json; charset=utf-8".to_string(),
                )];
                apply_cors_headers(&mut hdrs, cors_origin.as_deref());
                let body = json::stringify(&Value::new_dict(vec![
                    ("error".to_string(), Value::String("Not Found".to_string())),
                    ("method".to_string(), Value::String(req.method)),
                    ("path".to_string(), Value::String(req.path)),
                ]))
                .unwrap_or_else(|_| "{\"error\":\"Not Found\"}".to_string());
                build_raw_response(404, &hdrs, &body)
            };

            let _ = stream.write_all(raw_response.as_bytes());
            let _ = stream.flush();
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

        if let Some(req) = read_parsed_request(&stream) {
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
            message: format!(
                "HTTP route pattern '{}' must start with '/'.",
                pattern
            ),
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

fn read_parsed_request(stream: &TcpStream) -> Option<ParsedRequest> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }

    let parts: Vec<&str> = request_line
        .trim_end_matches(&['\r', '\n'][..])
        .split_whitespace()
        .collect();
    if parts.len() < 2 {
        return None;
    }
    let method = parts[0].to_ascii_uppercase();
    let raw_path = parts[1].to_string();
    let (path, query) = split_path_and_query(&raw_path);

    let mut headers: Vec<(String, Value)> = Vec::new();
    let mut content_length: usize = 0;

    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).ok()?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse::<usize>().unwrap_or(0);
            }
            if let Some((_, existing)) = headers.iter_mut().find(|(ek, _)| ek == &key) {
                *existing = Value::String(val);
            } else {
                headers.push((key, Value::String(val)));
            }
        }
    }

    let mut body = String::new();
    if content_length > 0 {
        let mut buf = vec![0u8; content_length];
        if reader.read_exact(&mut buf).is_ok() {
            body = String::from_utf8_lossy(&buf).to_string();
        }
    }

    Some(ParsedRequest {
        method,
        path,
        raw_path,
        query,
        headers,
        body,
    })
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

fn split_path_and_query(raw: &str) -> (String, Vec<(String, Value)>) {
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
            *existing = Value::String(v);
        } else {
            query.push((k, Value::String(v)));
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

fn format_http_response(val: &Value) -> String {
    format_http_response_with_cors(val, None)
}

fn format_http_response_with_cors(val: &Value, cors_origin: Option<&str>) -> String {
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

            // If a handler returned a plain data dict (no status/body/headers keys),
            // automatically serialize it as JSON with 200 OK!
            if !is_response_dict {
                headers.push((
                    "Content-Type".to_string(),
                    "application/json; charset=utf-8".to_string(),
                ));
                apply_cors_headers(&mut headers, cors_origin);
                let json_body =
                    json::stringify(val).unwrap_or_else(|_| val.to_string());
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
            build_raw_response(status, &headers, &body)
        }
        other => {
            let mut headers = vec![(
                "Content-Type".to_string(),
                "text/plain; charset=utf-8".to_string(),
            )];
            apply_cors_headers(&mut headers, cors_origin);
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
        409 => "Conflict",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        _ => "OK",
    };

    let mut out = format!("HTTP/1.1 {} {}\r\n", status, reason);
    for (k, v) in headers {
        out.push_str(&format!("{}: {}\r\n", k, v));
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
                ("name".to_string(), Value::String("Romar Dev".into())),
                ("page".to_string(), Value::String("2".into())),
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
    fn matches_static_and_parameterized_routes() {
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
    }
}
