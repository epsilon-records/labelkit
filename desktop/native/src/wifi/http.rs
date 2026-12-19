//! One bounded HTTP/1.1 request per connection. Never interpret paths as files.
use serde::Deserialize;
use std::{
    io::{Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(tag = "action", deny_unknown_fields)]
pub enum Request {
    Review {
        token: String,
    },
    Sign {
        token: String,
        digest: String,
        name: String,
        consent: bool,
    },
}

pub fn serve(mut socket: TcpStream, host: &str, handle: impl FnOnce(Request) -> Option<String>) {
    let timeout = Duration::from_secs(3);
    if socket.set_write_timeout(Some(timeout)).is_err() {
        return;
    }
    let start = Instant::now();
    let mut buf = [0; 8192];
    let mut n = 0;
    let (status, mime, body) = loop {
        let Some(left) = timeout.checked_sub(start.elapsed()) else {
            return;
        };
        if socket.set_read_timeout(Some(left)).is_err() {
            return;
        }
        let Ok(count) = socket.read(&mut buf[n..]) else {
            return;
        };
        if count == 0 {
            return;
        }
        n += count;
        let mut headers = [httparse::EMPTY_HEADER; 48];
        let mut req = httparse::Request::new(&mut headers);
        let offset = match req.parse(&buf[..n]) {
            Ok(httparse::Status::Partial) => continue,
            Ok(httparse::Status::Complete(size)) => size,
            Err(_) => return,
        };
        let header = |key: &str| {
            let mut matching = req
                .headers
                .iter()
                .filter(|h| h.name.eq_ignore_ascii_case(key));
            let value = std::str::from_utf8(matching.next()?.value).ok()?;
            matching.next().is_none().then_some(value)
        };
        if req.version != Some(1)
            || header("Host") != Some(host)
            || req.path != Some("/")
            || req
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("transfer-encoding"))
        {
            return;
        }
        if req.method == Some("GET") {
            break (
                "200 OK",
                "text/html",
                include_str!("phone.html").to_string(),
            );
        }
        if req.method != Some("POST")
            || header("Origin") != Some(format!("http://{host}").as_str())
            || header("Content-Type") != Some("application/json")
        {
            return;
        }
        let Some(size) = header("Content-Length").and_then(|v| v.parse::<usize>().ok()) else {
            return;
        };
        if size > buf.len() - offset {
            return;
        }
        if n < offset + size {
            continue;
        }
        if n != offset + size {
            return;
        }
        let Ok(request) = serde_json::from_slice(&buf[offset..n]) else {
            return;
        };
        break match handle(request) {
            Some(body) => ("200 OK", "application/json", body),
            None => ("403 Forbidden", "application/json", "{}".into()),
        };
    };
    let _ = write!(
        socket,
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: {mime}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: same-origin\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n\r\n{body}",
        body.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Shutdown, TcpListener};

    fn exchange(raw: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut phone = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        phone.write_all(raw.as_bytes()).unwrap();
        phone.shutdown(Shutdown::Write).unwrap();
        let (socket, _) = listener.accept().unwrap();
        serve(socket, "127.0.0.1:1234", |req| match req {
            Request::Review { token } if token == "only" => Some("{}".into()),
            _ => None,
        });
        let mut response = String::new();
        phone.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn loopback_only_fixture() {
        let page = exchange("GET / HTTP/1.1\r\nHost: 127.0.0.1:1234\r\n\r\n");
        assert!(page.contains("Cache-Control: no-store"));
        assert!(page.contains("frame-ancestors 'none'"));
        let body = r#"{"action":"Review","token":"only"}"#;
        let post = format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1:1234\r\nOrigin: http://127.0.0.1:1234\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        assert!(exchange(&post).starts_with("HTTP/1.1 200"));
        assert!(exchange(&post.replace("only", "fake")).starts_with("HTTP/1.1 403"));
        for bad in [
            post.replace("Host: 127", "Host: 126"),
            post.replace("http://127", "http://126"),
            post.replace("POST /", "POST /files"),
            post.replace("application/json", "text/plain"),
            post.replace("Origin:", "Transfer-Encoding: chunked\r\nOrigin:"),
        ] {
            assert!(exchange(&bad).is_empty());
        }
    }
}
