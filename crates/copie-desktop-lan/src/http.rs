//! Just enough HTTP/1.1 to serve the phone client and its pairing call.
//!
//! Every response closes the connection, so there is no keep-alive state and no
//! pipelining to get wrong. Request heads are capped, targets are percent
//! decoded once, and bodies are read only for the one POST route.

use serde::Serialize;
use std::io::{self, Read, Write};

/// A request head larger than this is not a phone calling this gateway.
const MAX_HEAD: usize = 16 * 1024;

#[derive(Debug)]
pub struct Head {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    /// Bytes already read past the head; a WebSocket handshake leaves its
    /// first frame here.
    pub leftover: Vec<u8>,
}

impl Head {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Header value split on commas, trimmed and lowercased. Used for
    /// `Upgrade`, `Connection` and `Sec-WebSocket-Protocol`.
    pub fn tokens(&self, name: &str) -> Vec<String> {
        self.header(name)
            .unwrap_or_default()
            .split(',')
            .map(|token| token.trim().to_ascii_lowercase())
            .filter(|token| !token.is_empty())
            .collect()
    }

    pub fn query_param(&self, name: &str) -> Option<String> {
        self.query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (url_decode(key) == name).then(|| url_decode(value))
        })
    }
}

/// Read one request head, or `None` when the peer closed before sending one.
pub fn read_head(reader: &mut impl Read) -> io::Result<Option<Head>> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(end) = find_head_end(&buffer) {
            let leftover = buffer[end..].to_vec();
            buffer.truncate(end);
            return parse_head(&buffer, leftover).map(Some);
        }
        if buffer.len() > MAX_HEAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request head too large",
            ));
        }
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            if buffer.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "request head ended early",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}

fn parse_head(head: &[u8], leftover: Vec<u8>) -> io::Result<Head> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n").filter(|line| !line.is_empty());
    let request_line = lines
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing request line"))?;
    let mut parts = request_line.split(' ');
    let method = parts.next().unwrap_or_default().to_ascii_uppercase();
    let target = parts.next().unwrap_or_default();
    if method.is_empty() || target.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "malformed request line",
        ));
    }
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (target, ""),
    };
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    Ok(Head {
        method,
        path: url_decode(path),
        query: query.to_string(),
        headers,
        leftover,
    })
}

/// Read a request body. `max` bounds the allocation, not the response: an
/// oversized body is a client error rather than a reason to grow.
///
/// The head read may already have consumed part (or all) of the body, so the
/// remainder is fetched from the same stream rather than assumed complete.
pub fn read_body(reader: &mut impl Read, head: &Head, max: usize) -> io::Result<Vec<u8>> {
    let length: usize = head
        .header("content-length")
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0);
    if length > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "body too large"));
    }
    let mut body = head.leftover.clone();
    if body.len() > length {
        body.truncate(length);
    }
    while body.len() < length {
        let mut chunk = [0u8; 1024];
        let want = (length - body.len()).min(chunk.len());
        let read = reader.read(&mut chunk[..want])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "request body ended early",
            ));
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Ok(body)
}

/// Percent decoding for paths and query values. `+` is a space in a query
/// string, which is the only place a phone encodes one that way.
pub fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                match (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                    (Some(high), Some(low)) => {
                        out.push(high * 16 + low);
                        index += 3;
                    }
                    _ => {
                        out.push(b'%');
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

pub fn respond(
    writer: &mut impl Write,
    status: u16,
    content_type: &str,
    body: &[u8],
    extra: &[(&str, &str)],
) -> io::Result<()> {
    let mut response = Vec::with_capacity(body.len() + 256);
    let reason = reason_phrase(status);
    response.extend_from_slice(format!("HTTP/1.1 {status} {reason}\r\n").as_bytes());
    response.extend_from_slice(format!("Content-Type: {content_type}\r\n").as_bytes());
    response.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
    response.extend_from_slice(b"Connection: close\r\nCache-Control: no-store\r\n");
    response.extend_from_slice(b"X-Content-Type-Options: nosniff\r\n");
    for (name, value) in extra {
        response.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    response.extend_from_slice(b"\r\n");
    response.extend_from_slice(body);
    writer.write_all(&response)?;
    writer.flush()
}

pub fn respond_json(
    writer: &mut impl Write,
    status: u16,
    value: &impl Serialize,
) -> io::Result<()> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    respond(writer, status, "application/json", &body, &[])
}

pub fn json_error(writer: &mut impl Write, status: u16, message: &str) -> io::Result<()> {
    respond_json(writer, status, &serde_json::json!({ "error": message }))
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        101 => "Switching Protocols",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn head(text: &str) -> Head {
        let mut cursor = Cursor::new(text.as_bytes().to_vec());
        read_head(&mut cursor).unwrap().unwrap()
    }

    #[test]
    fn a_request_is_split_into_method_path_and_headers() {
        let request = head("GET /api/files?session=a&path=b%2Fc HTTP/1.1\r\nHost: x\r\nUpgrade: WebSocket\r\n\r\n");
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/api/files");
        assert_eq!(request.query_param("session").as_deref(), Some("a"));
        assert_eq!(request.query_param("path").as_deref(), Some("b/c"));
        assert_eq!(request.tokens("upgrade"), vec!["websocket"]);
        assert!(request.leftover.is_empty());
    }

    #[test]
    fn bytes_after_the_head_are_preserved_for_the_websocket() {
        let request = head("GET /ws HTTP/1.1\r\n\r\nxx");
        assert_eq!(request.leftover, b"xx");
    }

    #[test]
    fn a_closed_connection_reports_end_of_stream() {
        let mut cursor = Cursor::new(Vec::new());
        assert!(read_head(&mut cursor).unwrap().is_none());
    }

    #[test]
    fn oversized_heads_are_refused() {
        let text = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD + 1024));
        let mut cursor = Cursor::new(text.into_bytes());
        assert!(read_head(&mut cursor).is_err());
    }

    #[test]
    fn bodies_are_capped_and_never_exceed_content_length() {
        let request = head("POST /pair HTTP/1.1\r\nContent-Length: 4\r\n\r\nabcdef");
        let mut stream = Cursor::new(Vec::new());
        assert_eq!(read_body(&mut stream, &request, 16).unwrap(), b"abcd");
        assert!(read_body(&mut stream, &request, 2).is_err());
    }

    #[test]
    fn a_body_that_arrives_after_the_head_is_read_from_the_stream() {
        let request = head("POST /pair HTTP/1.1\r\nContent-Length: 5\r\n\r\nab");
        let mut stream = Cursor::new(b"cde".to_vec());
        assert_eq!(read_body(&mut stream, &request, 16).unwrap(), b"abcde");
    }

    #[test]
    fn a_truncated_body_is_an_error_rather_than_a_short_body() {
        let request = head("POST /pair HTTP/1.1\r\nContent-Length: 9\r\n\r\nab");
        let mut stream = Cursor::new(b"cde".to_vec());
        assert!(read_body(&mut stream, &request, 16).is_err());
    }

    #[test]
    fn responses_carry_length_type_and_close() {
        let mut out = Vec::new();
        respond(&mut out, 200, "text/plain", b"hi", &[("X-Test", "1")]).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(text.contains("Content-Length: 2\r\n"));
        assert!(text.contains("Connection: close\r\n"));
        assert!(text.contains("X-Test: 1\r\n"));
        assert!(text.ends_with("\r\n\r\nhi"));
    }

    #[test]
    fn percent_decoding_keeps_broken_escapes_literal() {
        assert_eq!(url_decode("a%20b"), "a b");
        assert_eq!(url_decode("a+b"), "a b");
        assert_eq!(url_decode("100%"), "100%");
        assert_eq!(url_decode("%zz"), "%zz");
    }
}
