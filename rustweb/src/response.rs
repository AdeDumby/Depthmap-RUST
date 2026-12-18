//! HTTP responses.

use crate::request::Version;
use std::fmt;
use std::io::{self, Read, Write};
use std::time::SystemTime;

/// HTTP status codes supported by the server.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StatusCode {
    /// 200 OK
    Ok,
    /// 201 Created
    Created,
    /// 206 Partial Content
    PartialContent,
    /// 302 Found
    Found,
    /// 400 Bad Request
    BadRequest,
    /// 403 Forbidden
    Forbidden,
    /// 404 Not Found
    NotFound,
    /// 405 Method Not Allowed
    MethodNotAllowed,
    /// 413 Content Too Large
    PayloadTooLarge,
    /// 416 Range Not Satisfiable
    RangeNotSatisfiable,
    /// 500 Internal Server Error
    InternalServerError,
    /// 501 Not Implemented
    NotImplemented,
    /// 505 HTTP Version Not Supported
    VersionNotSupported,
}

impl StatusCode {
    /// The numeric code, e.g. `404`.
    ///
    /// ```
    /// assert_eq!(rustweb::response::StatusCode::NotFound.code(), 404);
    /// ```
    pub fn code(&self) -> u16 {
        match self {
            StatusCode::Ok => 200,
            StatusCode::Created => 201,
            StatusCode::PartialContent => 206,
            StatusCode::Found => 302,
            StatusCode::BadRequest => 400,
            StatusCode::Forbidden => 403,
            StatusCode::NotFound => 404,
            StatusCode::MethodNotAllowed => 405,
            StatusCode::PayloadTooLarge => 413,
            StatusCode::RangeNotSatisfiable => 416,
            StatusCode::InternalServerError => 500,
            StatusCode::NotImplemented => 501,
            StatusCode::VersionNotSupported => 505,
        }
    }

    /// The status for a numeric code, if the server supports it.
    ///
    /// ```
    /// use rustweb::response::StatusCode;
    /// assert_eq!(StatusCode::from_code(302), Some(StatusCode::Found));
    /// assert_eq!(StatusCode::from_code(999), None);
    /// ```
    pub fn from_code(code: u16) -> Option<StatusCode> {
        use StatusCode::*;
        [
            Ok,
            Created,
            PartialContent,
            Found,
            BadRequest,
            Forbidden,
            NotFound,
            MethodNotAllowed,
            PayloadTooLarge,
            RangeNotSatisfiable,
            InternalServerError,
            NotImplemented,
            VersionNotSupported,
        ]
        .into_iter()
        .find(|status| status.code() == code)
    }

    /// The standard reason phrase, e.g. `Not Found`.
    pub fn reason(&self) -> &'static str {
        match self {
            StatusCode::Ok => "OK",
            StatusCode::Created => "Created",
            StatusCode::PartialContent => "Partial Content",
            StatusCode::Found => "Found",
            StatusCode::BadRequest => "Bad Request",
            StatusCode::Forbidden => "Forbidden",
            StatusCode::NotFound => "Not Found",
            StatusCode::MethodNotAllowed => "Method Not Allowed",
            StatusCode::PayloadTooLarge => "Content Too Large",
            StatusCode::RangeNotSatisfiable => "Range Not Satisfiable",
            StatusCode::InternalServerError => "Internal Server Error",
            StatusCode::NotImplemented => "Not Implemented",
            StatusCode::VersionNotSupported => "HTTP Version Not Supported",
        }
    }
}

/// The body of a response.
pub enum Body {
    /// Content of known size, sent with `Content-Length`.
    Bytes(Vec<u8>),
    /// Content of unknown size, sent chunked to HTTP/1.1 clients. HTTP/1.0
    /// clients get it as is, and the connection is closed to mark the end.
    Stream(Box<dyn Read + Send>),
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Body::Bytes(bytes) => write!(f, "Bytes({} bytes)", bytes.len()),
            Body::Stream(_) => f.write_str("Stream"),
        }
    }
}

/// An HTTP response.
///
/// ```
/// use rustweb::request::Version;
/// use rustweb::response::{Response, StatusCode};
///
/// let mut out = Vec::new();
/// Response::new(StatusCode::Ok)
///     .with_body("text/plain", b"hi".to_vec())
///     .write_to(&mut out, Version::Http11)
///     .unwrap();
/// assert!(out.ends_with(b"Content-Length: 2\r\n\r\nhi"));
/// ```
#[derive(Debug)]
pub struct Response {
    /// The status code.
    pub status: StatusCode,
    /// Extra headers (`Server`, `Date` and the framing headers are added automatically).
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Body,
    /// If true, the body is left out when sending (for `HEAD`),
    /// but the headers still describe it.
    pub head_only: bool,
}

impl Response {
    /// Creates an empty response with the given status.
    pub fn new(status: StatusCode) -> Self {
        Response {
            status,
            headers: Vec::new(),
            body: Body::Bytes(Vec::new()),
            head_only: false,
        }
    }

    /// Creates an error response with a short plain text body.
    pub fn error(status: StatusCode) -> Self {
        let text = format!("{} {}\n", status.code(), status.reason());
        Response::new(status).with_body("text/plain; charset=utf-8", text.into_bytes())
    }

    /// Sets the body and its `Content-Type`.
    pub fn with_body(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.body = Body::Bytes(body);
        self.with_header("Content-Type", content_type)
    }

    /// Sets a body of unknown length and its `Content-Type`.
    pub fn with_stream(mut self, content_type: &str, body: Box<dyn Read + Send>) -> Self {
        self.body = Body::Stream(body);
        self.with_header("Content-Type", content_type)
    }

    /// Adds a header to the response.
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    /// Marks this as the answer to a `HEAD` request: headers only, no body.
    pub fn for_head(mut self) -> Self {
        self.head_only = true;
        self
    }

    /// Sends the response, framed for a client speaking `version`.
    pub fn write_to<W: Write>(self, writer: &mut W, version: Version) -> io::Result<()> {
        let mut head = format!(
            "HTTP/1.1 {} {}\r\n",
            self.status.code(),
            self.status.reason()
        );
        head.push_str("Server: rustweb/0.1\r\n");
        head.push_str(&format!(
            "Date: {}\r\n",
            httpdate::fmt_http_date(SystemTime::now())
        ));
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        let chunked = version == Version::Http11;
        match &self.body {
            Body::Bytes(bytes) => head.push_str(&format!("Content-Length: {}\r\n", bytes.len())),
            Body::Stream(_) if chunked => head.push_str("Transfer-Encoding: chunked\r\n"),
            Body::Stream(_) => {}
        }
        head.push_str("\r\n");
        writer.write_all(head.as_bytes())?;

        if !self.head_only {
            match self.body {
                Body::Bytes(bytes) => writer.write_all(&bytes)?,
                Body::Stream(mut source) if chunked => write_chunked(&mut source, writer)?,
                Body::Stream(mut source) => {
                    io::copy(&mut source, writer)?;
                }
            }
        }
        writer.flush()
    }
}

/// Copies `source` to `writer` using chunked transfer encoding.
fn write_chunked<W: Write>(source: &mut dyn Read, writer: &mut W) -> io::Result<()> {
    let mut buffer = [0; 8192];
    loop {
        let n = match source.read(&mut buffer) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n == 0 {
            return writer.write_all(b"0\r\n\r\n");
        }
        write!(writer, "{n:X}\r\n")?;
        writer.write_all(&buffer[..n])?;
        writer.write_all(b"\r\n")?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(response: Response, version: Version) -> String {
        let mut out = Vec::new();
        response.write_to(&mut out, version).unwrap();
        String::from_utf8(out).unwrap()
    }

    fn streamed() -> Response {
        Response::new(StatusCode::Ok).with_stream("text/plain", Box::new(&b"hello"[..]))
    }

    #[test]
    fn serializes_status_line_and_length() {
        let text = send(
            Response::new(StatusCode::NotFound).with_body("text/plain", b"nope".to_vec()),
            Version::Http11,
        );
        assert!(text.starts_with("HTTP/1.1 404 Not Found\r\n"));
        assert!(text.contains("Server: "));
        assert!(text.contains("Date: "));
        assert!(text.contains("Content-Length: 4\r\n"));
        assert!(text.ends_with("\r\n\r\nnope"));
    }

    #[test]
    fn head_keeps_length_but_drops_body() {
        let text = send(
            Response::new(StatusCode::Ok)
                .with_body("text/plain", b"hello".to_vec())
                .for_head(),
            Version::Http11,
        );
        assert!(text.contains("Content-Length: 5\r\n"));
        assert!(text.ends_with("\r\n\r\n"));
    }

    #[test]
    fn streams_are_chunked_on_http11() {
        let text = send(streamed(), Version::Http11);
        assert!(text.contains("Transfer-Encoding: chunked\r\n"));
        assert!(!text.contains("Content-Length"));
        assert!(text.ends_with("\r\n\r\n5\r\nhello\r\n0\r\n\r\n"));
    }

    #[test]
    fn streams_are_plain_on_http10() {
        let text = send(streamed(), Version::Http10);
        assert!(!text.contains("chunked"));
        assert!(text.ends_with("\r\n\r\nhello"));
    }
}
