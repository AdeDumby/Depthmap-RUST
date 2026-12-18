//! Reading request bodies.

use crate::request::Request;
use std::io::{self, BufRead, Read};

/// Why a body could not be read.
#[derive(Debug)]
pub enum BodyError {
    /// The framing is invalid (400).
    Malformed,
    /// The body is larger than allowed (413).
    TooLarge,
    /// The transfer encoding is not supported (501).
    UnsupportedEncoding,
    /// The connection failed.
    Io(io::Error),
}

impl From<io::Error> for BodyError {
    fn from(error: io::Error) -> Self {
        BodyError::Io(error)
    }
}

/// How the body of a request is delimited.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Framing {
    /// A known number of bytes, possibly zero.
    Length(u64),
    /// Chunked transfer encoding.
    Chunked,
}

/// Determines the framing from the headers, rejecting ambiguous requests.
///
/// ```
/// use rustweb::body::{framing, Framing};
/// use rustweb::request::parse_request;
///
/// let request = parse_request("POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 3\r\n\r\n").unwrap();
/// assert_eq!(framing(&request, 10).unwrap(), Framing::Length(3));
/// assert!(framing(&request, 2).is_err());
/// ```
pub fn framing(request: &Request, max: u64) -> Result<Framing, BodyError> {
    let length = request.header("content-length");
    if let Some(encoding) = request.header("transfer-encoding") {
        // Both headers at once is a classic request smuggling vector.
        if length.is_some() {
            return Err(BodyError::Malformed);
        }
        if !encoding.eq_ignore_ascii_case("chunked") {
            return Err(BodyError::UnsupportedEncoding);
        }
        return Ok(Framing::Chunked);
    }
    let Some(length) = length else {
        return Ok(Framing::Length(0));
    };
    if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BodyError::Malformed);
    }
    match length.parse() {
        Ok(n) if n <= max => Ok(Framing::Length(n)),
        _ => Err(BodyError::TooLarge),
    }
}

/// Reads one CRLF terminated line of the chunked format.
fn read_line<R: BufRead>(reader: &mut R) -> Result<String, BodyError> {
    let mut line = String::new();
    reader.take(1024).read_line(&mut line)?;
    line.strip_suffix("\r\n")
        .map(str::to_string)
        .ok_or(BodyError::Malformed)
}

/// Appends exactly `n` bytes to `body`.
fn read_exactly<R: BufRead>(reader: &mut R, n: u64, body: &mut Vec<u8>) -> Result<(), BodyError> {
    if reader.take(n).read_to_end(body)? as u64 != n {
        return Err(BodyError::Malformed);
    }
    Ok(())
}

/// Reads a whole body of at most `max` bytes.
///
/// ```
/// use rustweb::body::{read_body, Framing};
///
/// let mut input = &b"2\r\nhi\r\n0\r\n\r\n"[..];
/// assert_eq!(read_body(&mut input, Framing::Chunked, 10).unwrap(), b"hi");
/// ```
pub fn read_body<R: BufRead>(
    reader: &mut R,
    framing: Framing,
    max: u64,
) -> Result<Vec<u8>, BodyError> {
    let mut body = Vec::new();
    match framing {
        Framing::Length(n) => read_exactly(reader, n, &mut body)?,
        Framing::Chunked => loop {
            let line = read_line(reader)?;
            let size = line.split(';').next().unwrap_or("").trim();
            if size.is_empty() || !size.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(BodyError::Malformed);
            }
            let size = u64::from_str_radix(size, 16).map_err(|_| BodyError::TooLarge)?;
            if size == 0 {
                // Skip optional trailers, up to the blank line.
                for _ in 0..32 {
                    if read_line(reader)?.is_empty() {
                        return Ok(body);
                    }
                }
                return Err(BodyError::Malformed);
            }
            if size > max - body.len() as u64 {
                return Err(BodyError::TooLarge);
            }
            read_exactly(reader, size, &mut body)?;
            if !read_line(reader)?.is_empty() {
                return Err(BodyError::Malformed);
            }
        },
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunked_body_is_limited() {
        let mut input = &b"3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n"[..];
        assert!(matches!(
            read_body(&mut input, Framing::Chunked, 5),
            Err(BodyError::TooLarge)
        ));
    }
}
