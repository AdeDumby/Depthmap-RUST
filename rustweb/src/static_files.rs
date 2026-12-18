//! Serving static files from a folder.

use crate::config::Config;
use crate::converter::{Context, Converters};
use crate::form::{parse_urlencoded, percent_decode};
use crate::range::{Range, parse_range};
use crate::request::{Method, Request};
use crate::response::{Response, StatusCode};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Looks up the `Content-Type` for a path in the configured MIME table.
fn content_type<'a>(config: &'a Config, path: &Path) -> &'a str {
    extension(path)
        .and_then(|ext| config.mime_types.get(&ext))
        .map_or("application/octet-stream", String::as_str)
}

/// The lowercase extension of a path.
fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// Builds a 404 response, using the configured page if it can be read.
fn not_found(config: &Config) -> Response {
    let page = config.root.join(&config.not_found);
    match fs::read(&page) {
        Ok(bytes) => {
            Response::new(StatusCode::NotFound).with_body(content_type(config, &page), bytes)
        }
        Err(_) => Response::error(StatusCode::NotFound),
    }
}

/// Maps a file system error to a response.
fn failure(config: &Config, error: &io::Error) -> Response {
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename => {
            not_found(config)
        }
        ErrorKind::PermissionDenied => Response::error(StatusCode::Forbidden),
        _ => Response::error(StatusCode::InternalServerError),
    }
}

/// Turns a decoded URL path into a relative file path, refusing anything
/// that could leave the root folder.
pub(crate) fn relative_path(url_path: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for segment in url_path.split('/') {
        match segment {
            "" | "." => {}
            ".." => return None,
            s if s.contains(['\\', ':']) => return None,
            s => path.push(s),
        }
    }
    Some(path)
}

/// Sends a file, or the part of it asked for by `range`.
fn send_file(config: &Config, path: &Path, mut file: File, range: Option<&str>) -> Response {
    let read = |file: &mut File| -> io::Result<Response> {
        let length = file.metadata()?.len();
        let range = range.map_or(Range::Full, |header| parse_range(header, length));
        let (status, start, count, content_range) = match range {
            Range::Full => (StatusCode::Ok, 0, length, None),
            Range::Partial { start, end } => (
                StatusCode::PartialContent,
                start,
                end - start + 1,
                Some(format!("bytes {start}-{end}/{length}")),
            ),
            Range::Unsatisfiable => {
                return Ok(Response::error(StatusCode::RangeNotSatisfiable)
                    .with_header("Content-Range", &format!("bytes */{length}")));
            }
        };
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(count).read_to_end(&mut bytes)?;
        let mut response = Response::new(status)
            .with_body(content_type(config, path), bytes)
            .with_header("Accept-Ranges", "bytes");
        if let Some(value) = content_range {
            response = response.with_header("Content-Range", &value);
        }
        Ok(response)
    };
    read(&mut file).unwrap_or_else(|e| failure(config, &e))
}

/// Builds the response for a request, serving files from the configured root.
///
/// Files whose extension has a converter are transformed before being sent.
/// `POST` is only allowed on converters that accept it, such as templates.
///
/// ```
/// use rustweb::config::Config;
/// use rustweb::converter::default_converters;
/// use rustweb::request::parse_request;
///
/// let config = Config::parse(r#"
///     root = "public"
///     index = "index.html"
///     not_found = "404.html"
///     log_file = "access.log"
///     [mime_types]
/// "#).unwrap();
/// let request = parse_request("GET /../secret HTTP/1.0\r\n\r\n").unwrap();
/// let response = rustweb::static_files::serve(&config, &default_converters(), &request);
/// assert_eq!(response.status.code(), 403);
/// ```
pub fn serve(config: &Config, converters: &Converters, request: &Request) -> Response {
    let url_path = request.target.split(['?', '#']).next().unwrap_or("");
    let Some(decoded) = percent_decode(url_path) else {
        return Response::error(StatusCode::BadRequest);
    };
    let Some(relative) = relative_path(&decoded) else {
        return Response::error(StatusCode::Forbidden);
    };

    // A missing root folder is a server problem, not a client one.
    let Ok(root) = config.root.canonicalize() else {
        return Response::error(StatusCode::InternalServerError);
    };
    let mut path = match root.join(relative).canonicalize() {
        Ok(p) => p,
        Err(e) => return failure(config, &e),
    };
    if path.is_dir() {
        path = match path.join(&config.index).canonicalize() {
            Ok(p) => p,
            Err(e) => return failure(config, &e),
        };
    } else if decoded.ends_with('/') {
        return not_found(config);
    }

    // Security: symbolic links must not lead outside the root folder.
    if !path.starts_with(&root) {
        return Response::error(StatusCode::Forbidden);
    }

    let converter = extension(&path).and_then(|ext| converters.get(&ext));
    if request.method == Method::Post && !converter.is_some_and(|c| c.accepts_post()) {
        return Response::error(StatusCode::MethodNotAllowed).with_header("Allow", "GET, HEAD");
    }
    let file = match File::open(&path) {
        Ok(f) => f,
        Err(e) => return failure(config, &e),
    };
    let Some(converter) = converter else {
        // Ranges apply to GET. `If-Range` cannot be checked, so send everything.
        let range = request
            .header("range")
            .filter(|_| request.method == Method::Get && request.header("if-range").is_none());
        return send_file(config, &path, file, range);
    };

    let is_form = request
        .header("content-type")
        .is_some_and(|t| t.starts_with("application/x-www-form-urlencoded"));
    let context = Context {
        method: request.method.as_str().to_string(),
        path: decoded,
        query: parse_urlencoded(request.query()),
        form: match std::str::from_utf8(&request.body) {
            Ok(body) if is_form => parse_urlencoded(body),
            _ => Default::default(),
        },
    };
    match converter.convert(Box::new(file), &context) {
        Ok(body) => Response::new(StatusCode::Ok).with_stream(converter.content_type(), body),
        Err(_) => Response::error(StatusCode::InternalServerError),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_to_leave_the_root() {
        assert_eq!(relative_path("/a/../../b"), None);
        assert_eq!(relative_path("/a\\..\\b"), None);
        assert_eq!(relative_path("//a/./b"), Some(PathBuf::from("a/b")));
    }
}
