//! End-to-end tests: a real server on a free port, spoken to over TCP.

use rustweb::config::{CgiConfig, Config, UploadConfig};
use rustweb::converter::{Context, Converter};
use rustweb::server::Server;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

#[cfg(unix)]
const INTERPRETER: &[&str] = &["sh"];
#[cfg(unix)]
const EXTENSION: &str = "sh";
#[cfg(unix)]
const SCRIPTS: &[(&str, &str)] = &[
    (
        "echo.sh",
        "printf 'Content-Type: text/plain\\n\\n%s %s %s ' \"$REQUEST_METHOD\" \"$QUERY_STRING\" \"$PATH_INFO\"\ncat\n",
    ),
    ("fail.sh", "exit 1\n"),
    ("slow.sh", "exec sleep 30\n"),
];

#[cfg(windows)]
const INTERPRETER: &[&str] = &["cmd", "/C"];
#[cfg(windows)]
const EXTENSION: &str = "cmd";
#[cfg(windows)]
const SCRIPTS: &[(&str, &str)] = &[
    (
        "echo.cmd",
        "@echo off\r\necho Content-Type: text/plain\r\necho.\r\necho %REQUEST_METHOD% %QUERY_STRING% %PATH_INFO%\r\nfindstr \"^\"\r\n",
    ),
    ("fail.cmd", "@exit /b 1\r\n"),
    ("slow.cmd", "@ping -n 6 127.0.0.1 >nul\r\n"),
];

struct Panics;

impl Converter for Panics {
    fn content_type(&self) -> &str {
        "text/plain"
    }
    fn convert(&self, _: Box<dyn Read + Send>, _: &Context) -> io::Result<Box<dyn Read + Send>> {
        panic!("converter bug (expected in this test)")
    }
}

/// Starts a server on its own temporary folder; returns its address and folder.
fn start(name: &str) -> (SocketAddr, PathBuf) {
    let dir = std::env::temp_dir().join(format!("rustweb_it_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let public = dir.join("public");
    fs::create_dir_all(public.join("sub")).unwrap();
    fs::create_dir_all(public.join("empty")).unwrap();
    fs::write(public.join("index.html"), "home").unwrap();
    fs::write(public.join("sub/index.html"), "sub home").unwrap();
    fs::write(public.join("a b.txt"), "spaced").unwrap();
    fs::write(public.join("404.html"), "custom missing").unwrap();
    fs::write(public.join("doc.md"), "# Hello").unwrap();
    fs::write(public.join("bad.boom"), "x").unwrap();
    fs::write(dir.join("secret.txt"), "secret").unwrap();

    fs::write(public.join("digits.txt"), "0123456789").unwrap();
    fs::write(
        public.join("form.hbs"),
        "{{method}} {{form.name}}{{query.q}}",
    )
    .unwrap();
    fs::write(public.join("broken.hbs"), "{{#if}}").unwrap();
    let scripts = dir.join("cgi-bin");
    fs::create_dir_all(&scripts).unwrap();
    for (file, text) in SCRIPTS {
        fs::write(scripts.join(file), text).unwrap();
    }

    let mut config = Config::parse(
        r#"
        address = "127.0.0.1:0"
        root = "public"
        index = "index.html"
        not_found = "404.html"
        log_file = "access.log"
        [mime_types]
        html = "text/html"
        txt = "text/plain"
        "#,
    )
    .unwrap();
    config.root = public;
    config.max_body_bytes = 4096;
    config.uploads = Some(UploadConfig {
        dir: dir.join("uploads"),
    });
    config.cgi = Some(CgiConfig {
        dir: scripts,
        timeout_secs: 2,
        interpreters: HashMap::from([(
            EXTENSION.to_string(),
            INTERPRETER.iter().map(|s| s.to_string()).collect(),
        )]),
    });
    config.log_file = dir.join("logs/access.log");

    let mut server = Server::bind(config).unwrap();
    server.register_converter("boom", Panics);
    let address = server.local_addr().unwrap();
    thread::spawn(move || server.run());
    (address, dir)
}

/// Sends raw bytes and reads until the server closes the connection.
fn send(address: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn get(address: SocketAddr, target: &str) -> String {
    send(
        address,
        &format!("GET {target} HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n"),
    )
}

fn assert_status(response: &str, code: u16) {
    assert!(
        response.starts_with(&format!("HTTP/1.1 {code} ")),
        "expected {code}: {response}"
    );
}

#[test]
fn serves_files_and_index() {
    let (address, _) = start("files");
    for (target, body) in [
        ("/", "home"),
        ("/sub", "sub home"),
        ("/a%20b.txt?q=1", "spaced"),
    ] {
        let response = get(address, target);
        assert_status(&response, 200);
        assert!(response.ends_with(body), "{response}");
        for header in ["Server: ", "Date: ", "Content-Type: ", "Content-Length: "] {
            assert!(response.contains(header), "{header} missing: {response}");
        }
    }
}

#[test]
fn head_sends_headers_only() {
    let (address, _) = start("head");
    let response = send(address, "HEAD / HTTP/1.0\r\n\r\n");
    assert_status(&response, 200);
    assert!(response.contains("Content-Length: 4\r\n"));
    assert!(response.ends_with("\r\n\r\n"));
}

#[test]
fn error_codes() {
    let (address, _) = start("errors");
    let missing = get(address, "/nope");
    assert_status(&missing, 404);
    assert!(missing.ends_with("custom missing"));
    assert_status(&get(address, "/empty"), 404);
    assert_status(&get(address, "/index.html/"), 404);
    assert_status(&get(address, "/../secret.txt"), 403);
    assert_status(&get(address, "/%2e%2e/secret.txt"), 403);
    assert_status(&get(address, "/%zz"), 400);
    assert_status(&send(address, "nonsense\r\n\r\n"), 400);
    assert_status(&send(address, "GET / HTTP/1.1\r\n\r\n"), 400);
    let post = send(
        address,
        "POST / HTTP/1.1\r\nHost: t\r\nContent-Length: 3\r\n\r\nabc",
    );
    assert_status(&post, 405);
    assert!(post.contains("Allow: GET, HEAD\r\n"));
    assert_status(&send(address, "DELETE / HTTP/1.1\r\nHost: t\r\n\r\n"), 405);
    assert_status(&get(address, "/bad.boom"), 500);
    assert_status(&send(address, "BREW / HTTP/1.1\r\nHost: t\r\n\r\n"), 501);
    assert_status(&send(address, "GET / HTTP/2.0\r\nHost: t\r\n\r\n"), 505);
}

#[test]
fn keep_alive_serves_several_requests_and_skips_bodies() {
    let (address, _) = start("keepalive");
    let response = send(
        address,
        "GET / HTTP/1.1\r\nHost: t\r\nContent-Length: 3\r\n\r\nabc\
         GET /sub HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(response.matches("HTTP/1.1 200 OK").count(), 2, "{response}");
    assert!(response.contains("Connection: keep-alive"));
    assert!(response.ends_with("sub home"));
}

#[test]
fn http10_closes_unless_asked() {
    let (address, _) = start("http10");
    assert!(send(address, "GET / HTTP/1.0\r\n\r\n").contains("Connection: close"));
    let kept = send(address, "GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\n");
    assert!(kept.contains("Connection: keep-alive"));
}

#[test]
fn markdown_is_converted_and_chunked() {
    let (address, _) = start("markdown");
    let response = get(address, "/doc.md");
    assert!(response.contains("Transfer-Encoding: chunked"));
    assert!(response.contains("<h1>Hello</h1>"));
    assert!(response.ends_with("0\r\n\r\n"));

    let old = send(
        address,
        "GET /doc.md HTTP/1.0\r\nConnection: keep-alive\r\n\r\n",
    );
    assert!(!old.contains("chunked"));
    assert!(old.contains("Connection: close"));
}

#[test]
fn stats_and_log() {
    let (address, dir) = start("stats");
    get(address, "/");
    get(address, "/nope");
    get(address, "/nope");
    let stats = get(address, "/stats");
    assert!(stats.contains("Content-Type: application/json"));
    assert!(
        stats.ends_with(r#"{"total_requests":3,"errors":{"404":2}}"#),
        "{stats}"
    );

    let log = fs::read_to_string(dir.join("logs/access.log")).unwrap();
    let line = log.lines().nth(1).unwrap();
    assert!(line.starts_with("127.0.0.1 ["), "{line}");
    assert!(line.contains("GMT] \"GET /nope\" 404"), "{line}");
}

fn post(address: SocketAddr, target: &str, content_type: &str, body: &str) -> String {
    send(
        address,
        &format!(
            "POST {target} HTTP/1.1\r\nHost: t\r\nContent-Type: {content_type}\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
}

#[test]
fn range_requests() {
    let (address, _) = start("range");
    let ask = |range: &str| {
        send(
            address,
            &format!("GET /digits.txt HTTP/1.0\r\nRange: {range}\r\n\r\n"),
        )
    };
    let part = ask("bytes=2-4");
    assert_status(&part, 206);
    assert!(part.contains("Content-Range: bytes 2-4/10\r\n"));
    assert!(part.contains("Content-Length: 3\r\n"));
    assert!(part.ends_with("\r\n\r\n234"));
    assert!(ask("bytes=-2").ends_with("\r\n\r\n89"));
    let outside = ask("bytes=50-");
    assert_status(&outside, 416);
    assert!(outside.contains("Content-Range: bytes */10\r\n"));
    assert_status(&ask("lines=1-2"), 200);
}

#[test]
fn templates_render_query_and_form() {
    let (address, _) = start("template");
    assert!(get(address, "/form.hbs?q=hi").contains("GET hi"));
    let urlencoded = "application/x-www-form-urlencoded";
    let response = post(address, "/form.hbs", urlencoded, "name=%3Cb%3E");
    assert_status(&response, 200);
    assert!(response.contains("POST &lt;b&gt;"), "{response}");
    assert_status(&get(address, "/broken.hbs"), 500);
    assert_status(&post(address, "/digits.txt", urlencoded, "a=1"), 405);
}

#[test]
fn chunked_request_bodies_and_limits() {
    let (address, _) = start("bodies");
    let head = "POST /form.hbs HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\
                Content-Type: application/x-www-form-urlencoded\r\n";
    let chunked =
        format!("{head}Transfer-Encoding: chunked\r\n\r\n5\r\nname=\r\n3\r\nAda\r\n0\r\n\r\n");
    assert!(send(address, &chunked).contains("POST Ada"));
    let big = format!("{head}Content-Length: 5000\r\n\r\n");
    assert_status(&send(address, &big), 413);
    let bad = format!("{head}Content-Length: x\r\n\r\n");
    assert_status(&send(address, &bad), 400);
    let both = format!("{head}Content-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n");
    assert_status(&send(address, &both), 400);
    let expect = format!("{head}Expect: 100-continue\r\nContent-Length: 3\r\n\r\na=1");
    assert!(send(address, &expect).starts_with("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK"));
}

#[test]
fn uploads_are_saved_safely() {
    let (address, dir) = start("upload");
    let multipart = "multipart/form-data; boundary=XX";
    let body = "--XX\r\nContent-Disposition: form-data; name=\"f\"; filename=\"../../evil.txt\"\r\n\
                \r\ndata\r\n--XX--\r\n";
    let first = post(address, "/upload", multipart, body);
    assert_status(&first, 201);
    assert!(first.ends_with(r#"["evil.txt"]"#), "{first}");
    assert!(post(address, "/upload", multipart, body).ends_with(r#"["1-evil.txt"]"#));
    let saved = fs::read_to_string(dir.join("uploads/evil.txt")).unwrap();
    assert_eq!(saved, "data");
    assert!(!dir.parent().unwrap().join("evil.txt").exists());

    assert_status(&get(address, "/upload"), 405);
    assert_status(&post(address, "/upload", "text/plain", "x"), 400);
    let foreign = "POST /upload HTTP/1.1\r\nHost: t\r\nOrigin: http://other.example\r\n\
                   Content-Length: 0\r\nConnection: close\r\n\r\n";
    assert_status(&send(address, foreign), 403);
}

#[test]
fn cgi_runs_programs() {
    let (address, _) = start("cgi");
    let target = format!("/cgi-bin/echo.{EXTENSION}/extra?x=1");
    let response = post(address, &target, "text/plain", "body");
    assert_status(&response, 200);
    assert!(response.contains("POST x=1 /extra"), "{response}");
    assert!(response.contains("body"), "{response}");
    assert!(response.contains("Transfer-Encoding: chunked"));

    assert_status(&get(address, &format!("/cgi-bin/fail.{EXTENSION}")), 500);
    assert_status(&get(address, &format!("/cgi-bin/slow.{EXTENSION}")), 500);
    assert_status(&get(address, "/cgi-bin/none"), 404);
    assert_status(&get(address, "/cgi-bin/../secret.txt"), 403);
}

#[test]
fn folders_must_not_overlap() {
    let (_, dir) = start("overlap");
    let mut config = Config::parse(
        r#"
        root = "public"
        index = "index.html"
        not_found = "404.html"
        log_file = "access.log"
        [mime_types]
        "#,
    )
    .unwrap();
    config.address = "127.0.0.1:0".to_string();
    config.root = dir.join("public");
    config.log_file = dir.join("access.log");
    config.uploads = Some(UploadConfig {
        dir: dir.join("public/uploads"),
    });
    assert!(Server::bind(config).is_err());
}
