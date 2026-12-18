//! Saving files sent with `POST /upload`.

use crate::form::parse_multipart;
use crate::response::{Response, StatusCode};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Turns a client supplied file name into one that is safe to create.
/// Returns `None` if nothing usable is left.
///
/// ```
/// use rustweb::upload::sanitize_filename;
///
/// assert_eq!(sanitize_filename("../../etc/passwd").as_deref(), Some("passwd"));
/// assert_eq!(sanitize_filename(r"C:\tmp\my file.txt").as_deref(), Some("my file.txt"));
/// assert_eq!(sanitize_filename(".."), None);
/// ```
pub fn sanitize_filename(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next()?;
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " .-_()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() {
        return None;
    }
    // Windows treats these names as devices, whatever the extension.
    let stem = clean
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let numbered = stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.ends_with(|c: char| c.is_ascii_digit());
    if numbered || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) {
        return Some(format!("_{clean}"));
    }
    Some(clean.to_string())
}

/// Writes `data` to a new file, never overwriting: `a.txt`, `1-a.txt`, ...
fn save(dir: &Path, name: &str, data: &[u8]) -> io::Result<String> {
    for n in 0..1000 {
        let candidate = if n == 0 {
            name.to_string()
        } else {
            format!("{n}-{name}")
        };
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(&candidate))
        {
            Ok(mut file) => {
                file.write_all(data)?;
                return Ok(candidate);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("too many files with the same name"))
}

/// Saves every file of a `multipart/form-data` body into `dir`.
///
/// Answers 201 with the saved names as JSON, or 400 if there is no file.
///
/// ```
/// let response = rustweb::upload::receive(&std::env::temp_dir(), "text/plain", b"hi");
/// assert_eq!(response.status.code(), 400);
/// ```
pub fn receive(dir: &Path, content_type: &str, body: &[u8]) -> Response {
    let Some(parts) = parse_multipart(content_type, body) else {
        return Response::error(StatusCode::BadRequest);
    };
    let files: Vec<_> = parts
        .iter()
        .filter_map(|p| Some((sanitize_filename(p.filename.as_deref()?)?, p.data)))
        .collect();
    if files.is_empty() {
        return Response::error(StatusCode::BadRequest);
    }
    let saved: io::Result<Vec<String>> = fs::create_dir_all(dir).and_then(|()| {
        files
            .iter()
            .map(|(name, data)| save(dir, name, data))
            .collect()
    });
    match saved.map(|names| serde_json::to_vec(&names)) {
        Ok(Ok(json)) => Response::new(StatusCode::Created).with_body("application/json", json),
        _ => Response::error(StatusCode::InternalServerError),
    }
}
