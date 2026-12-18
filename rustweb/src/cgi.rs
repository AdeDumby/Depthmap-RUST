//! CGI: running a program to generate the answer to a request.
//!
//! Only files inside the configured CGI folder are run, at `/cgi-bin/<file>`.

use crate::config::CgiConfig;
use crate::request::Request;
use crate::response::{Response, StatusCode};
use crate::static_files::relative_path;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Largest output accepted from a program, in bytes.
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;

/// The URL prefix of CGI programs.
pub const PREFIX: &str = "/cgi-bin/";

/// Finds the script for a decoded URL path, and the extra path after it.
fn locate(config: &CgiConfig, url_path: &str) -> Result<(PathBuf, String, String), StatusCode> {
    let rest = url_path.strip_prefix(PREFIX).ok_or(StatusCode::NotFound)?;
    let segments: Vec<&str> = rest.split('/').collect();
    let root = config
        .dir
        .canonicalize()
        .map_err(|_| StatusCode::InternalServerError)?;
    for end in 1..=segments.len() {
        let name = segments[..end].join("/");
        let relative = relative_path(&name).ok_or(StatusCode::Forbidden)?;
        let script = config.dir.join(relative);
        if script.is_file() {
            let real = script.canonicalize().map_err(|_| StatusCode::NotFound)?;
            if !real.starts_with(&root) {
                return Err(StatusCode::Forbidden);
            }
            // Not the canonical form: many interpreters reject Windows `\\?\` paths.
            let script =
                std::path::absolute(script).map_err(|_| StatusCode::InternalServerError)?;
            let extra: String = segments[end..].iter().map(|s| format!("/{s}")).collect();
            return Ok((script, format!("{PREFIX}{name}"), extra));
        }
    }
    Err(StatusCode::NotFound)
}

/// Runs the program for a request and turns its output into a response.
pub fn run(
    config: &CgiConfig,
    request: &Request,
    url_path: &str,
    client: IpAddr,
    server: SocketAddr,
) -> Response {
    let (script, script_name, path_info) = match locate(config, url_path) {
        Ok(found) => found,
        Err(status) => return Response::error(status),
    };
    let interpreter = script
        .extension()
        .and_then(|e| e.to_str())
        .and_then(|e| config.interpreters.get(e));
    let mut command = match interpreter.and_then(|words| words.split_first()) {
        Some((program, arguments)) => {
            let mut command = Command::new(program);
            command.args(arguments).arg(&script);
            command
        }
        // Without an interpreter the file itself must be executable.
        None => Command::new(&script),
    };

    // Programs get a clean environment, not the server's secrets.
    command.env_clear();
    for name in ["PATH", "SystemRoot", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    for (name, value) in &request.headers {
        // `Proxy` would become HTTP_PROXY ("httpoxy"); credentials stay here.
        if !["proxy", "authorization", "content-length", "content-type"].contains(&name.as_str())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            command.env(
                format!("HTTP_{}", name.to_ascii_uppercase().replace('-', "_")),
                value,
            );
        }
    }
    command
        .env("GATEWAY_INTERFACE", "CGI/1.1")
        .env("SERVER_SOFTWARE", "rustweb/0.1")
        .env("SERVER_PROTOCOL", request.version.as_str())
        .env("SERVER_NAME", server.ip().to_string())
        .env("SERVER_PORT", server.port().to_string())
        .env("REMOTE_ADDR", client.to_string())
        .env("REQUEST_METHOD", request.method.as_str())
        .env("SCRIPT_NAME", script_name)
        .env("PATH_INFO", path_info)
        .env("QUERY_STRING", request.query())
        .env("CONTENT_LENGTH", request.body.len().to_string())
        .env("CONTENT_TYPE", request.header("content-type").unwrap_or(""));
    if let Some(dir) = script.parent() {
        command.current_dir(dir);
    }

    match execute(
        command,
        request.body.clone(),
        Duration::from_secs(config.timeout_secs),
    ) {
        Ok(output) => parse_output(&output),
        Err(e) => {
            eprintln!("CGI {}: {e}", script.display());
            Response::error(StatusCode::InternalServerError)
        }
    }
}

/// Runs a command, feeding it `input`, and returns its standard output.
fn execute(mut command: Command, input: Vec<u8>, timeout: Duration) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();

    // Separate threads, so that neither pipe can block the other or the timeout.
    thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            // A program may exit without reading its input.
            let _ = stdin.write_all(&input);
        }
    });
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut output = Vec::new();
        let result = match stdout {
            Some(out) => out
                .take(MAX_OUTPUT + 1)
                .read_to_end(&mut output)
                .map(|_| output),
            None => Ok(output),
        };
        let _ = sender.send(result);
    });

    let result = receiver
        .recv_timeout(timeout)
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "program took too long"))
        .and_then(|r| r)
        .and_then(|output| {
            if output.len() as u64 > MAX_OUTPUT {
                return Err(io::Error::other("output too large"));
            }
            loop {
                match child.try_wait()? {
                    Some(status) if status.success() => return Ok(output),
                    Some(status) => return Err(io::Error::other(format!("failed: {status}"))),
                    None if Instant::now() >= deadline => {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "program took too long",
                        ));
                    }
                    None => thread::sleep(Duration::from_millis(10)),
                }
            }
        });
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

/// Parses CGI output: headers, a blank line, then the body.
fn parse_output(output: &[u8]) -> Response {
    let invalid = || Response::error(StatusCode::InternalServerError);
    let mut rest = output;
    let mut status = None;
    let mut has_type = false;
    let mut headers = Vec::new();
    loop {
        let Some(end) = rest.iter().position(|&b| b == b'\n') else {
            return invalid();
        };
        let Ok(line) = std::str::from_utf8(&rest[..end]) else {
            return invalid();
        };
        rest = &rest[end + 1..];
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return invalid();
        };
        let value = value.trim();
        if name.is_empty() || name.contains(char::is_whitespace) || value.contains(char::is_control)
        {
            return invalid();
        }
        match name.to_ascii_lowercase().as_str() {
            "status" => {
                let code = value.split(' ').next().and_then(|c| c.parse().ok());
                let Some(found) = code.and_then(StatusCode::from_code) else {
                    return invalid();
                };
                status = Some(found);
            }
            // The server decides these itself.
            "content-length" | "transfer-encoding" | "connection" | "server" | "date" => {}
            lower => {
                has_type |= lower == "content-type";
                if lower == "location" && status.is_none() {
                    status = Some(StatusCode::Found);
                }
                headers.push((name.to_string(), value.to_string()));
            }
        }
    }
    let status = status.unwrap_or(StatusCode::Ok);
    if !has_type && status != StatusCode::Found {
        return invalid();
    }
    let mut response = Response::new(status);
    response.headers = headers;
    response.body = crate::response::Body::Stream(Box::new(io::Cursor::new(rest.to_vec())));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_status_and_headers() {
        let response = parse_output(b"Status: 404 Nope\r\nContent-Type: text/plain\r\n\r\nx");
        assert_eq!(response.status, StatusCode::NotFound);
    }

    #[test]
    fn output_without_headers_is_an_error() {
        assert_eq!(
            parse_output(b"hello").status,
            StatusCode::InternalServerError
        );
        assert_eq!(
            parse_output(b"\nhello").status,
            StatusCode::InternalServerError
        );
    }
}
