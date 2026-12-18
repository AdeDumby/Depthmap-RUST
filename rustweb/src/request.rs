//! HTTP request parsing.
use std::collections::HashMap;
use std::io::{self, BufRead, Read};

/// Largest request head (request line plus headers) accepted, in bytes.
pub const MAX_HEAD_SIZE: u64 = 16 * 1024;

/// An HTTP request method.
#[derive(Debug, PartialEq)]
pub enum Method {
    /// The `GET` method.
    Get,
    /// The `HEAD` method.
    Head,
    /// The `POST` method.
    Post,
}

/// An HTTP protocol version.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Version {
    /// HTTP/1.0
    Http10,
    /// HTTP/1.1
    Http11,
}

/// Reasons a request can be rejected while parsing.
#[derive(Debug, PartialEq)]
pub enum ParseError {
    /// The request is not well formed (maps to 400).
    Malformed,
    /// A standard method this server does not allow (maps to 405).
    MethodNotAllowed,
    /// The method is unknown (maps to 501).
    UnsupportedMethod,
    /// The HTTP version is not supported (maps to 505).
    UnsupportedVersion,
}

/// The first line of a request, e.g. `GET /index.html HTTP/1.1`.
#[derive(Debug)]
pub struct RequestLine {
    /// The request method.
    pub method: Method,
    /// The requested resource, e.g. `/index.html`.
    pub target: String,
    /// The protocol version.
    pub version: Version,
}

/// Parses a request line such as `GET /index.html HTTP/1.1`.
///
/// ```
/// use rustweb::request::{parse_request_line, ParseError};
///
/// assert_eq!(parse_request_line("GET / HTTP/1.1").unwrap().target, "/");
/// assert_eq!(parse_request_line("DELETE / HTTP/1.1").unwrap_err(), ParseError::MethodNotAllowed);
/// assert_eq!(parse_request_line("BREW / HTTP/1.1").unwrap_err(), ParseError::UnsupportedMethod);
/// assert_eq!(parse_request_line("GET / HTTP/2.0").unwrap_err(), ParseError::UnsupportedVersion);
/// assert_eq!(parse_request_line("hello").unwrap_err(), ParseError::Malformed);
/// ```
pub fn parse_request_line(line: &str) -> Result<RequestLine, ParseError> {
    let mut parts = line.split(' ');
    let method = parts.next().ok_or(ParseError::Malformed)?;
    let target = parts.next().ok_or(ParseError::Malformed)?;
    let version = parts.next().ok_or(ParseError::Malformed)?;
    if parts.next().is_some() || method.is_empty() || target.is_empty() {
        return Err(ParseError::Malformed);
    }

    let version = match version.as_bytes() {
        b"HTTP/1.0" => Version::Http10,
        b"HTTP/1.1" => Version::Http11,
        [b'H', b'T', b'T', b'P', b'/', major, b'.', minor]
            if major.is_ascii_digit() && minor.is_ascii_digit() =>
        {
            return Err(ParseError::UnsupportedVersion);
        }
        _ => return Err(ParseError::Malformed),
    };
    let method = match method {
        "GET" => Method::Get,
        "HEAD" => Method::Head,
        "POST" => Method::Post,
        "PUT" | "DELETE" | "PATCH" | "OPTIONS" | "TRACE" | "CONNECT" => {
            return Err(ParseError::MethodNotAllowed);
        }
        _ => return Err(ParseError::UnsupportedMethod),
    };

    // Accept the absolute form (`http://host/path`) as well as `/path`.
    let target = match target.strip_prefix("http://") {
        Some(rest) => rest.find('/').map_or("/", |i| &rest[i..]),
        None if target.starts_with('/') => target,
        None => return Err(ParseError::Malformed),
    };

    Ok(RequestLine {
        method,
        target: target.to_string(),
        version,
    })
}

/// A parsed HTTP request.
#[derive(Debug)]
pub struct Request {
    /// The request method.
    pub method: Method,
    /// The requested resource, e.g. `/index.html`.
    pub target: String,
    /// The protocol version.
    pub version: Version,
    /// The request headers. Names are stored in lowercase.
    pub headers: HashMap<String, String>,
    /// The body, empty when parsed from the head alone.
    pub body: Vec<u8>,
}

impl Request {
    /// Returns the value of a header, looking it up case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_lowercase()).map(|v| v.as_str())
    }
    /// The query string, without the `?`.
    pub fn query(&self) -> &str {
        self.target.split_once('?').map_or("", |(_, query)| query)
    }

    /// Whether the connection should stay open after answering this request.
    pub fn keep_alive(&self) -> bool {
        let has_token = |token: &str| {
            self.header("connection")
                .is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
        };
        if has_token("close") {
            false
        } else {
            has_token("keep-alive") || self.version == Version::Http11
        }
    }
}

impl Version {
    /// The version as it appears on the wire.
    pub fn as_str(&self) -> &'static str {
        match self {
            Version::Http10 => "HTTP/1.0",
            Version::Http11 => "HTTP/1.1",
        }
    }
}

impl Method {
    /// The method name as it appears on the wire, e.g. `GET`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Post => "POST",
        }
    }
}

/// Parses a complete request head (request line plus headers) from text.
///
/// HTTP/1.1 requests must carry a `Host` header.
///
/// ```
/// let request = rustweb::request::parse_request("GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
/// assert_eq!(request.header("HOST"), Some("x"));
/// assert!(request.keep_alive());
/// ```
pub fn parse_request(text: &str) -> Result<Request, ParseError> {
    let mut lines = text.lines();
    let first = lines.next().ok_or(ParseError::Malformed)?;
    let RequestLine {
        method,
        target,
        version,
    } = parse_request_line(first)?;

    let mut headers: HashMap<String, String> = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or(ParseError::Malformed)?;
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(ParseError::Malformed);
        }
        let name = name.to_ascii_lowercase();
        let value = value.trim();
        match headers.get_mut(&name) {
            Some(_) if name == "host" || name == "content-length" => {
                return Err(ParseError::Malformed);
            }
            Some(existing) => {
                existing.push_str(", ");
                existing.push_str(value);
            }
            None => {
                headers.insert(name, value.to_string());
            }
        }
    }
    if version == Version::Http11 && !headers.contains_key("host") {
        return Err(ParseError::Malformed);
    }

    Ok(Request {
        method,
        target,
        version,
        headers,
        body: Vec::new(),
    })
}

/// Reads one request head (request line plus headers) from a reader.
///
/// Empty lines before the request line are skipped. Returns `Ok(None)` if the
/// client closed the connection before sending a complete head, and an
/// [`io::ErrorKind::InvalidData`] error if the head is not UTF-8 or is larger
/// than [`MAX_HEAD_SIZE`].
///
/// ```
/// let mut input = &b"GET / HTTP/1.0\r\n\r\nrest"[..];
/// let head = rustweb::request::read_head(&mut input).unwrap().unwrap();
/// assert_eq!(head, "GET / HTTP/1.0\r\n\r\n");
/// assert_eq!(input, b"rest");
/// ```
pub fn read_head<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut limited = reader.take(MAX_HEAD_SIZE);
    let mut head = String::new();
    loop {
        let mut line = String::new();
        let read = limited.read_line(&mut line)?;
        if limited.limit() == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request head too large",
            ));
        }
        if read == 0 {
            return Ok(None);
        }
        let blank = line == "\r\n" || line == "\n";
        if blank && head.is_empty() {
            continue;
        }
        head.push_str(&line);
        if blank {
            return Ok(Some(head));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simple_get() {
        let rl = parse_request_line("GET /index.html HTTP/1.1").unwrap();
        assert_eq!(rl.method, Method::Get);
        assert_eq!(rl.target, "/index.html");
        assert_eq!(rl.version, Version::Http11);
    }

    #[test]
    fn reads_until_blank_line() {
        let mut input = &b"GET / HTTP/1.1\r\nHost: x\r\n\r\nBODY"[..];
        let head = read_head(&mut input).unwrap().unwrap();
        assert_eq!(head, "GET / HTTP/1.1\r\nHost: x\r\n\r\n");
    }

    #[test]
    fn empty_input_means_closed() {
        let mut input = &b""[..];
        assert!(read_head(&mut input).unwrap().is_none());
    }

    #[test]
    fn keep_alive_defaults() {
        let r11 = parse_request("GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let r10 = parse_request("GET / HTTP/1.0\r\n\r\n").unwrap();
        let close =
            parse_request("GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
        assert!(r11.keep_alive());
        assert!(!r10.keep_alive());
        assert!(!close.keep_alive());
    }

    #[test]
    fn http11_requires_host() {
        assert_eq!(
            parse_request("GET / HTTP/1.1\r\n\r\n").unwrap_err(),
            ParseError::Malformed
        );
    }

    #[test]
    fn oversized_head_is_rejected() {
        let big = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(20_000));
        let error = read_head(&mut big.as_bytes()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
