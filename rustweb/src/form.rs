//! Decoding of form data: URL encoded fields and `multipart/form-data`.

use std::collections::BTreeMap;

/// Decodes `%XX` escapes. Returns `None` if the result is not valid text.
///
/// ```
/// assert_eq!(rustweb::form::percent_decode("a%20b").as_deref(), Some("a b"));
/// assert_eq!(rustweb::form::percent_decode("%zz"), None);
/// ```
pub fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = text.bytes();
    let mut out = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            out.push((high * 16 + low) as u8);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).ok().filter(|s| !s.contains('\0'))
}

/// Parses `a=1&b=two+words`, as found in query strings and URL encoded forms.
/// Invalid pairs are skipped; the last value of a repeated name wins.
///
/// ```
/// let fields = rustweb::form::parse_urlencoded("name=Ada+L&x=%26");
/// assert_eq!(fields["name"], "Ada L");
/// assert_eq!(fields["x"], "&");
/// ```
pub fn parse_urlencoded(text: &str) -> BTreeMap<String, String> {
    let decode = |s: &str| percent_decode(&s.replace('+', " "));
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((decode(name)?, decode(value)?))
        })
        .collect()
}

/// One part of a `multipart/form-data` body.
#[derive(Debug, PartialEq)]
pub struct Part<'a> {
    /// The form field name.
    pub name: String,
    /// The file name given by the client, for file fields. Not safe to use as a path.
    pub filename: Option<String>,
    /// The content of the part.
    pub data: &'a [u8],
}

/// The position of `needle` in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The value of `key="..."` in a `Content-Disposition` header.
fn disposition_value(header: &str, key: &str) -> Option<String> {
    header.split(';').find_map(|item| {
        let (name, value) = item.trim().split_once('=')?;
        (name == key).then(|| value.trim_matches('"').to_string())
    })
}

/// Splits a `multipart/form-data` body. Returns `None` if it is malformed.
///
/// ```
/// let body = b"--XX\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a.txt\"\r\n\r\nhi\r\n--XX--\r\n";
/// let parts = rustweb::form::parse_multipart("multipart/form-data; boundary=XX", body).unwrap();
/// assert_eq!(parts[0].filename.as_deref(), Some("a.txt"));
/// assert_eq!(parts[0].data, b"hi");
/// ```
pub fn parse_multipart<'a>(content_type: &str, body: &'a [u8]) -> Option<Vec<Part<'a>>> {
    let mut items = content_type.split(';').map(str::trim);
    if !items.next()?.eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    let boundary = items
        .find_map(|i| i.strip_prefix("boundary="))?
        .trim_matches('"');
    if boundary.is_empty() || boundary.len() > 70 {
        return None;
    }
    let first = format!("--{boundary}");
    let delimiter = format!("\r\n--{boundary}");

    let mut rest = &body[find(body, first.as_bytes())? + first.len()..];
    let mut parts = Vec::new();
    while !rest.starts_with(b"--") {
        rest = rest.strip_prefix(b"\r\n")?;
        let head_end = find(rest, b"\r\n\r\n")?;
        let head = std::str::from_utf8(&rest[..head_end]).ok()?;
        rest = &rest[head_end + 4..];
        let end = find(rest, delimiter.as_bytes())?;
        let disposition = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-disposition")
                .then_some(value)
        })?;
        parts.push(Part {
            name: disposition_value(disposition, "name")?,
            filename: disposition_value(disposition, "filename"),
            data: &rest[..end],
        });
        rest = &rest[end + delimiter.len()..];
    }
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_multipart_is_rejected() {
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"f\"\r\n\r\nhi";
        assert_eq!(
            parse_multipart("multipart/form-data; boundary=XX", body),
            None
        );
    }
}
