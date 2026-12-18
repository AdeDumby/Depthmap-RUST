//! The TCP server: connections, routing, logging and statistics.

use crate::body::{BodyError, Framing, framing, read_body};
use crate::cgi;
use crate::config::Config;
use crate::converter::{Converter, Converters, default_converters};
use crate::form::percent_decode;
use crate::logger::Logger;
use crate::request::{Method, ParseError, Request, Version, parse_request, read_head};
use crate::response::{Body, Response, StatusCode};
use crate::static_files;
use crate::stats::Stats;
use crate::upload;
use std::io::{self, BufRead, BufReader, BufWriter, ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// How long an idle or stalled connection is kept open.
const TIMEOUT: Duration = Duration::from_secs(5);
/// Most unread input discarded before closing a connection.
const MAX_DISCARDED_INPUT: u64 = 64 * 1024;

/// State shared by all connection threads.
struct State {
    config: Config,
    converters: Converters,
    logger: Logger,
    stats: Stats,
    address: SocketAddr,
}

/// A multi-threaded HTTP server.
///
/// ```no_run
/// use rustweb::config::Config;
/// use rustweb::converter::Markdown;
/// use rustweb::server::Server;
///
/// let config = Config::load(std::path::Path::new("config.toml")).unwrap();
/// let mut server = Server::bind(config).unwrap();
/// server.register_converter("markdown", Markdown);
/// server.run();
/// ```
pub struct Server {
    listener: TcpListener,
    state: State,
}

impl Server {
    /// Opens the log file and starts listening on `config.address`.
    ///
    /// ```
    /// use rustweb::config::Config;
    /// use rustweb::server::Server;
    ///
    /// let mut config = Config::parse(r#"
    ///     address = "127.0.0.1:0"
    ///     root = "public"
    ///     index = "index.html"
    ///     not_found = "404.html"
    ///     log_file = "access.log"
    ///     [mime_types]
    /// "#).unwrap();
    /// config.log_file = std::env::temp_dir().join("rustweb_doc_server.log");
    /// let server = Server::bind(config).unwrap();
    /// assert_ne!(server.local_addr().unwrap().port(), 0);
    /// ```
    pub fn bind(config: Config) -> io::Result<Server> {
        let logger = Logger::open(&config.log_file)?;
        check_folders(&config)?;
        let listener = TcpListener::bind(&config.address)?;
        let address = listener.local_addr()?;
        let state = State {
            config,
            converters: default_converters(),
            logger,
            stats: Stats::default(),
            address,
        };
        Ok(Server { listener, state })
    }

    /// The address the server is listening on.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Transforms files with this extension (without the dot) before sending them.
    pub fn register_converter(&mut self, extension: &str, converter: impl Converter + 'static) {
        self.state
            .converters
            .insert(extension.to_ascii_lowercase(), Box::new(converter));
    }

    /// Serves connections forever, one thread per connection.
    pub fn run(self) {
        let state = Arc::new(self.state);
        for stream in self.listener.incoming() {
            let stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("cannot accept connection: {e}");
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            let state = Arc::clone(&state);
            let spawned = thread::Builder::new().spawn(move || {
                // I/O errors here mean the client went away: nothing to report.
                let _ = handle_connection(stream, &state);
            });
            if let Err(e) = spawned {
                eprintln!("cannot start a thread: {e}");
            }
        }
    }
}

/// The absolute form of a folder that may not exist yet.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(real) => Ok(real),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let absolute = std::path::absolute(path)?;
            match (absolute.parent(), absolute.file_name()) {
                (Some(parent), Some(name)) => Ok(resolve(parent)?.join(name)),
                _ => Ok(absolute),
            }
        }
        Err(e) => Err(e),
    }
}

/// Refuses configurations where uploads could be served or executed, or
/// where program sources could be downloaded.
fn check_folders(config: &Config) -> io::Result<()> {
    let mut folders = vec![("root", resolve(&config.root)?)];
    if let Some(uploads) = &config.uploads {
        folders.push(("uploads", resolve(&uploads.dir)?));
    }
    if let Some(cgi) = &config.cgi {
        folders.push(("cgi", resolve(&cgi.dir)?));
    }
    for (i, (name, path)) in folders.iter().enumerate() {
        for (other, other_path) in &folders[i + 1..] {
            if path.starts_with(other_path) || other_path.starts_with(path) {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    format!("the {name} and {other} folders must not contain each other"),
                ));
            }
        }
    }
    Ok(())
}

/// Answers requests on one connection until it has to be closed.
fn handle_connection(stream: TcpStream, state: &State) -> io::Result<()> {
    let peer = stream.peer_addr()?.ip();
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = BufWriter::new(stream);

    loop {
        let head = match read_head(&mut reader) {
            Ok(Some(head)) => head,
            Ok(None) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::InvalidData => {
                let response = Response::error(StatusCode::BadRequest);
                finish(state, peer, "-", &response);
                response
                    .with_header("Connection", "close")
                    .write_to(&mut writer, Version::Http11)?;
                break;
            }
            Err(e) => return Err(e),
        };

        let first_line = head.lines().next().unwrap_or("");
        let logged = first_line
            .rsplit_once(' ')
            .map_or(first_line, |(start, _)| start);

        let (mut response, version, mut keep_alive) = match parse_request(&head) {
            Ok(mut request) => match receive_body(&mut reader, &mut writer, state, &request) {
                Ok(body) => {
                    request.body = body;
                    let keep_alive = request.keep_alive();
                    (route(state, &request, peer), request.version, keep_alive)
                }
                Err(BodyError::Io(e)) => return Err(e),
                // The rest of the body is unread: the connection cannot be reused.
                Err(error) => (body_rejection(&error), request.version, false),
            },
            Err(error) => (rejection(error), Version::Http11, false),
        };

        if first_line.starts_with("HEAD ") {
            response = response.for_head();
        }
        // HTTP/1.0 has no chunked encoding: closing marks the end of a stream.
        if version == Version::Http10 && matches!(response.body, Body::Stream(_)) {
            keep_alive = false;
        }
        finish(state, peer, logged, &response);

        let connection = if keep_alive { "keep-alive" } else { "close" };
        response
            .with_header("Connection", connection)
            .write_to(&mut writer, version)?;
        if !keep_alive {
            break;
        }
    }

    // Close gracefully: closing with unread data could reset the connection
    // before the client has received the response.
    writer.get_ref().shutdown(Shutdown::Write)?;
    reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(500)))?;
    io::copy(&mut reader.take(MAX_DISCARDED_INPUT), &mut io::sink())?;
    Ok(())
}

/// Logs a request and counts it.
fn finish(state: &State, peer: IpAddr, request: &str, response: &Response) {
    state.stats.record(response.status.code());
    state.logger.log(peer, request, response.status.code());
}

/// Reads the body, first telling a waiting client to go ahead.
fn receive_body<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    state: &State,
    request: &Request,
) -> Result<Vec<u8>, BodyError> {
    let max = state.config.max_body_bytes;
    let framing = framing(request, max)?;
    let waiting = request
        .header("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"));
    if waiting && request.version == Version::Http11 && framing != Framing::Length(0) {
        writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        writer.flush()?;
    }
    read_body(reader, framing, max)
}

/// The response for a body that could not be read.
fn body_rejection(error: &BodyError) -> Response {
    Response::error(match error {
        BodyError::TooLarge => StatusCode::PayloadTooLarge,
        BodyError::UnsupportedEncoding => StatusCode::NotImplemented,
        BodyError::Malformed | BodyError::Io(_) => StatusCode::BadRequest,
    })
}

/// Whether a `POST` comes from a page of another site. Browsers send `Origin`,
/// so this stops other sites from submitting to a local server.
fn is_cross_origin(request: &Request) -> bool {
    request.header("origin").is_some_and(|origin| {
        let host = origin.split_once("://").map(|(_, host)| host);
        host.is_none() || host != request.header("host")
    })
}

/// The response for a request that could not be parsed.
fn rejection(error: ParseError) -> Response {
    match error {
        ParseError::Malformed => Response::error(StatusCode::BadRequest),
        ParseError::MethodNotAllowed => {
            Response::error(StatusCode::MethodNotAllowed).with_header("Allow", "GET, HEAD, POST")
        }
        ParseError::UnsupportedMethod => Response::error(StatusCode::NotImplemented),
        ParseError::UnsupportedVersion => Response::error(StatusCode::VersionNotSupported),
    }
}

/// Chooses what answers a valid request. A panic becomes a 500 response.
fn route(state: &State, request: &Request, client: IpAddr) -> Response {
    let response = panic::catch_unwind(AssertUnwindSafe(|| dispatch(state, request, client)))
        .unwrap_or_else(|_| Response::error(StatusCode::InternalServerError));

    match request.method {
        Method::Head => response.for_head(),
        Method::Get | Method::Post => response,
    }
}

/// Picks the statistics, upload, CGI or static file handler.
fn dispatch(state: &State, request: &Request, client: IpAddr) -> Response {
    let post = request.method == Method::Post;
    if post && is_cross_origin(request) {
        return Response::error(StatusCode::Forbidden);
    }
    let path = request.target.split(['?', '#']).next().unwrap_or("");

    if path == "/stats" {
        if post {
            return Response::error(StatusCode::MethodNotAllowed).with_header("Allow", "GET, HEAD");
        }
        return match state.stats.to_json() {
            Ok(json) => {
                Response::new(StatusCode::Ok).with_body("application/json", json.into_bytes())
            }
            Err(_) => Response::error(StatusCode::InternalServerError),
        };
    }
    if let (Some(uploads), "/upload") = (&state.config.uploads, path) {
        if !post {
            return Response::error(StatusCode::MethodNotAllowed).with_header("Allow", "POST");
        }
        let content_type = request.header("content-type").unwrap_or("");
        return upload::receive(&uploads.dir, content_type, &request.body);
    }
    if let Some(config) = &state.config.cgi {
        match percent_decode(path) {
            Some(decoded) if decoded.starts_with(cgi::PREFIX) => {
                return cgi::run(config, request, &decoded, client, state.address);
            }
            _ => {}
        }
    }
    static_files::serve(&state.config, &state.converters, request)
}
