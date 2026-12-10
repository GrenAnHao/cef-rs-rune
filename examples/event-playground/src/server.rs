//! Pure-`std` in-process loopback HTTP/1.1 test server for `event-playground`.

use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const MAX_REQUEST_HEADER_BYTES: usize = 32 * 1024;
const MAX_UPLOAD_BODY_BYTES: usize = 2 * 1024 * 1024;
const DEMO_BASIC_AUTH: &str = "Basic ZGVtbzpzZWNyZXQ="; // demo:secret

pub struct LoopbackServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl LoopbackServer {
    pub fn start() -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("bind 127.0.0.1:0 failed: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("local_addr failed: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking failed: {e}"))?;

        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let base_for_thread = base_url.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        let join = thread::Builder::new()
            .name("playground-http".into())
            .spawn(move || {
                while !stop_flag.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let url = base_for_thread.clone();
                            let _ = thread::Builder::new()
                                .name("playground-http-conn".into())
                                .spawn(move || handle_connection(stream, &url));
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(20));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| format!("spawn server thread failed: {e}"))?;

        Ok(Self {
            base_url,
            stop,
            join: Some(join),
        })
    }

    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_http_request(stream: &mut TcpStream) -> Option<ParsedHttpRequest> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end;
    loop {
        if buf.len() > MAX_REQUEST_HEADER_BYTES {
            return None;
        }
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }

    let head_str = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut lines = head_str.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_ascii_uppercase();
    let raw_target = parts.next()?;
    let path = raw_target
        .split(['?', '#'])
        .next()
        .unwrap_or("/")
        .to_owned();

    let mut headers = Vec::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let name = k.trim().to_owned();
            let val = v.trim().to_owned();
            if name.eq_ignore_ascii_case("content-length")
                && let Ok(len) = val.parse::<usize>()
            {
                content_length = len.min(MAX_UPLOAD_BODY_BYTES);
            }
            headers.push((name, val));
        }
    }

    let mut body = Vec::with_capacity(content_length);
    let already = buf.len().saturating_sub(header_end);
    if already > 0 {
        let take = already.min(content_length);
        body.extend_from_slice(&buf[header_end..header_end + take]);
    }
    while body.len() < content_length {
        let remaining = content_length - body.len();
        let to_read = remaining.min(tmp.len());
        let n = stream.read(&mut tmp[..to_read]).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }

    Some(ParsedHttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    if !body.is_empty() {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
}

pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn handle_connection(mut stream: TcpStream, base_url: &str) {
    let Some(req) = read_http_request(&mut stream) else {
        return;
    };

    if req.method == "OPTIONS" {
        write_response(
            &mut stream,
            204,
            "No Content",
            "text/plain; charset=utf-8",
            &[
                ("Access-Control-Allow-Origin", "*"),
                ("Access-Control-Allow-Methods", "GET, POST, PUT, OPTIONS"),
                ("Access-Control-Allow-Headers", "*"),
            ],
            b"",
        );
        return;
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            let html = crate::web_ui::render_dashboard_html(base_url);
            write_response(
                &mut stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                &[],
                html.as_bytes(),
            );
        }
        ("GET", "/echo-headers") => {
            let mut hdr_json = String::from("{");
            for (idx, (k, v)) in req.headers.iter().enumerate() {
                if idx > 0 {
                    hdr_json.push(',');
                }
                hdr_json.push_str(&json_escape(&k.to_ascii_lowercase()));
                hdr_json.push(':');
                hdr_json.push_str(&json_escape(v));
            }
            hdr_json.push('}');
            let body = format!(
                "{{\"ok\":true,\"method\":{},\"path\":{},\"headers\":{hdr_json}}}",
                json_escape(&req.method),
                json_escape(&req.path),
            );
            write_response(
                &mut stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                &[],
                body.as_bytes(),
            );
        }
        ("POST" | "PUT", "/upload") => {
            let content_type = header_value(&req.headers, "content-type").unwrap_or("");
            let preview_raw = String::from_utf8_lossy(&req.body);
            let preview: String = preview_raw.chars().take(240).collect();
            let body = format!(
                "{{\"ok\":true,\"source\":\"real-server\",\"method\":{},\"contentType\":{},\"bytes\":{},\"preview\":{}}}",
                json_escape(&req.method),
                json_escape(content_type),
                req.body.len(),
                json_escape(&preview),
            );
            write_response(
                &mut stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                &[],
                body.as_bytes(),
            );
        }
        ("GET", "/blocked") => {
            let body = b"{\"ok\":true,\"reachedServer\":true,\"note\":\"URL block hook is OFF\"}";
            write_response(
                &mut stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                &[],
                body,
            );
        }
        ("GET", "/api/mock") => {
            let body = b"{\"ok\":true,\"source\":\"real-server\",\"message\":\"Live server response (mock hook is OFF)\"}";
            write_response(
                &mut stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                &[],
                body,
            );
        }
        ("GET", "/filter-demo") => {
            let body = b"<!doctype html><html><body style=\"font-family:Segoe UI,sans-serif;background:#0f172a;color:#e2e8f0;padding:24px\"><h2>Response Filter Demo</h2><p id=\"filter-target\">Payload: RAW_SENSITIVE_MARKER</p></body></html>";
            write_response(
                &mut stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                &[],
                body,
            );
        }
        ("GET", "/cookie-test") => {
            let received = header_value(&req.headers, "cookie").unwrap_or("");
            let body = format!(
                "{{\"ok\":true,\"receivedCookieHeader\":{}}}",
                json_escape(received)
            );
            write_response(
                &mut stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                &[
                    ("Set-Cookie", "session_ok=playground; Path=/"),
                    ("Set-Cookie", "blocked_tracker=evil123; Path=/"),
                ],
                body.as_bytes(),
            );
        }
        ("GET", "/auth") => {
            if header_value(&req.headers, "authorization") == Some(DEMO_BASIC_AUTH) {
                let body = b"{\"ok\":true,\"authenticated\":true,\"user\":\"demo\"}";
                write_response(
                    &mut stream,
                    200,
                    "OK",
                    "application/json; charset=utf-8",
                    &[],
                    body,
                );
            } else {
                write_response(
                    &mut stream,
                    401,
                    "Unauthorized",
                    "application/json; charset=utf-8",
                    &[("WWW-Authenticate", "Basic realm=\"PlaygroundLab\"")],
                    b"{\"ok\":false,\"authenticated\":false}",
                );
            }
        }
        ("GET", "/download/report.txt") => {
            write_response(
                &mut stream,
                200,
                "OK",
                "text/plain; charset=utf-8",
                &[(
                    "Content-Disposition",
                    "attachment; filename=\"playground-report.txt\"",
                )],
                b"cef-rs-rune event-playground download sample\r\nstatus=ok\r\n",
            );
        }
        ("GET", "/popup-target") => {
            let body = b"<!doctype html><html><body style=\"font-family:Segoe UI,sans-serif;background:#0f172a;color:#e2e8f0;padding:24px\"><h2>Popup Target Reached</h2><p>Opened from event-playground.</p></body></html>";
            write_response(
                &mut stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                &[],
                body,
            );
        }
        ("GET", "/forbidden-nav") => {
            let body = b"<!doctype html><html><body style=\"font-family:Segoe UI,sans-serif;background:#0f172a;color:#e2e8f0;padding:24px\"><h2>Forbidden Navigation Page</h2><p>NavigationFilter is currently OFF.</p><p><a href=\"/\">Back to Lab</a></p></body></html>";
            write_response(
                &mut stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                &[],
                body,
            );
        }
        ("GET", "/ok-nav") => {
            let body = b"<!doctype html><html><body style=\"font-family:Segoe UI,sans-serif;background:#0f172a;color:#e2e8f0;padding:24px\"><h2>Allowed Navigation Page</h2><p>Navigation succeeded.</p><p><a href=\"/\">Back to Lab</a></p></body></html>";
            write_response(
                &mut stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                &[],
                body,
            );
        }
        _ => {
            write_response(
                &mut stream,
                404,
                "Not Found",
                "application/json; charset=utf-8",
                &[],
                b"{\"ok\":false,\"error\":\"not_found\"}",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    fn raw_http_call(addr: &str, req: &str) -> String {
        let host_port = addr.trim_start_matches("http://");
        let mut stream = TcpStream::connect(host_port).expect("connect loopback");
        stream.write_all(req.as_bytes()).expect("write request");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).expect("read response");
        resp
    }

    #[test]
    fn loopback_server_handles_echo_upload_auth_and_cookies() {
        let srv = LoopbackServer::start().expect("start loopback");

        let echo = raw_http_call(
            srv.base_url(),
            "GET /echo-headers HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Playground-Hook: active\r\n\r\n",
        );
        assert!(echo.contains("200 OK"));
        assert!(echo.contains("x-playground-hook"));
        assert!(echo.contains("active"));

        let post = raw_http_call(
            srv.base_url(),
            "POST /upload HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 13\r\n\r\n{\"hello\":123}",
        );
        assert!(post.contains("\"bytes\":13"));
        assert!(post.contains("\"source\":\"real-server\""));

        let unauth = raw_http_call(
            srv.base_url(),
            "GET /auth HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert!(unauth.contains("401 Unauthorized"));

        let auth = raw_http_call(
            srv.base_url(),
            &format!(
                "GET /auth HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: {DEMO_BASIC_AUTH}\r\n\r\n"
            ),
        );
        assert!(auth.contains("\"authenticated\":true"));

        let cookie = raw_http_call(
            srv.base_url(),
            "GET /cookie-test HTTP/1.1\r\nHost: 127.0.0.1\r\nCookie: session_ok=playground\r\n\r\n",
        );
        assert!(cookie.contains("Set-Cookie: session_ok=playground"));
        assert!(cookie.contains("Set-Cookie: blocked_tracker=evil123"));
        assert!(cookie.contains("session_ok=playground"));
    }
}
