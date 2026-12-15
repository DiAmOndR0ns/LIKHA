use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use crate::interpreter::RuntimeError;
use crate::value::Value;

/// Starts a synchronous HTTP/1.1 server on `addr`, invoking `dispatch(req_value)`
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

        if let Some(req_val) = read_http_request(&stream) {
            let response = match dispatch(req_val) {
                Ok(resp_val) => format_http_response(&resp_val),
                Err(err) => build_raw_response(
                    500,
                    &[("Content-Type".to_string(), "text/plain; charset=utf-8".to_string())],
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

fn read_http_request(stream: &TcpStream) -> Option<Value> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }

    let parts: Vec<&str> = request_line.trim_end_matches(&['\r', '\n'][..]).split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }
    let method = parts[0].to_string();
    let raw_path = parts[1].to_string();
    let (path, query_entries) = split_path_and_query(&raw_path);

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

    Some(Value::new_dict(vec![
        ("method".to_string(), Value::String(method)),
        ("path".to_string(), Value::String(path)),
        ("raw_path".to_string(), Value::String(raw_path)),
        ("query".to_string(), Value::new_dict(query_entries)),
        ("headers".to_string(), Value::new_dict(headers)),
        ("body".to_string(), Value::String(body)),
    ]))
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

fn format_http_response(val: &Value) -> String {
    match val {
        Value::Dict(entries) => {
            let borrowed = entries.borrow();
            let mut status: u16 = 200;
            let mut body = String::new();
            let mut headers: Vec<(String, String)> = Vec::new();

            for (k, v) in borrowed.iter() {
                match k.as_str() {
                    "status" => {
                        if let Value::Number(n) = v {
                            status = *n as u16;
                        }
                    }
                    "body" => {
                        body = v.to_string();
                    }
                    "headers" => {
                        if let Value::Dict(hdrs) = v {
                            for (hk, hv) in hdrs.borrow().iter() {
                                headers.push((hk.clone(), hv.to_string()));
                            }
                        }
                    }
                    _ => {}
                }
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
            build_raw_response(status, &headers, &body)
        }
        other => build_raw_response(
            200,
            &[(
                "Content-Type".to_string(),
                "text/plain; charset=utf-8".to_string(),
            )],
            &other.to_string(),
        ),
    }
}

fn build_raw_response(status: u16, headers: &[(String, String)], body: &str) -> String {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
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
}
