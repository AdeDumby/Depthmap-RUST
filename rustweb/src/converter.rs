//! Resources that are transformed before being sent: Markdown and Handlebars.
//!
//! To support a new resource type, implement [`Converter`] and register it
//! with [`Server::register_converter`](crate::server::Server::register_converter).

use handlebars::Handlebars;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Cursor, Read};

/// Information about the request, available to converters.
///
/// In a template these are `{{method}}`, `{{path}}`, `{{query.name}}` and `{{form.name}}`.
#[derive(Debug, Default, Serialize)]
pub struct Context {
    /// The request method.
    pub method: String,
    /// The requested path, without the query string.
    pub path: String,
    /// Fields of the query string.
    pub query: BTreeMap<String, String>,
    /// Fields of a URL encoded `POST` body.
    pub form: BTreeMap<String, String>,
}

/// Turns the content of a file into the body of a response.
///
/// The output length does not need to be known in advance: it is sent with
/// chunked transfer encoding.
///
/// ```
/// use rustweb::converter::{Context, Converter};
/// use std::io::{self, Read};
///
/// /// Sends `.shout` files in upper case.
/// struct Shout;
///
/// impl Converter for Shout {
///     fn content_type(&self) -> &str {
///         "text/plain; charset=utf-8"
///     }
///     fn convert(
///         &self,
///         mut source: Box<dyn Read + Send>,
///         _: &Context,
///     ) -> io::Result<Box<dyn Read + Send>> {
///         let mut text = String::new();
///         source.read_to_string(&mut text)?;
///         Ok(Box::new(io::Cursor::new(text.to_uppercase())))
///     }
/// }
///
/// let mut out = String::new();
/// Shout.convert(Box::new(&b"hi"[..]), &Context::default()).unwrap().read_to_string(&mut out).unwrap();
/// assert_eq!(out, "HI");
/// ```
pub trait Converter: Send + Sync {
    /// The `Content-Type` of the converted output.
    fn content_type(&self) -> &str;

    /// Converts the source. An error results in a 500 response.
    fn convert(
        &self,
        source: Box<dyn Read + Send>,
        context: &Context,
    ) -> io::Result<Box<dyn Read + Send>>;

    /// Whether these resources also answer `POST` requests.
    fn accepts_post(&self) -> bool {
        false
    }
}

/// Converts Markdown files to HTML pages.
///
/// ```
/// use rustweb::converter::{Context, Converter, Markdown};
/// use std::io::Read;
///
/// let mut html = String::new();
/// Markdown.convert(Box::new(&b"# Title"[..]), &Context::default()).unwrap().read_to_string(&mut html).unwrap();
/// assert!(html.contains("<h1>Title</h1>"));
/// ```
pub struct Markdown;

impl Converter for Markdown {
    fn content_type(&self) -> &str {
        "text/html; charset=utf-8"
    }

    fn convert(
        &self,
        mut source: Box<dyn Read + Send>,
        _: &Context,
    ) -> io::Result<Box<dyn Read + Send>> {
        let mut text = String::new();
        source.read_to_string(&mut text)?;
        let mut html = String::from("<!DOCTYPE html>\n<meta charset=\"utf-8\">\n");
        pulldown_cmark::html::push_html(&mut html, pulldown_cmark::Parser::new(&text));
        Ok(Box::new(Cursor::new(html)))
    }
}

/// Renders Handlebars templates (`.hbs`). Values are HTML escaped by `{{ }}`.
///
/// ```
/// use rustweb::converter::{Context, Converter, Template};
/// use std::io::Read;
///
/// let mut context = Context::default();
/// context.query.insert("name".into(), "<Ada>".into());
/// let mut html = String::new();
/// Template
///     .convert(Box::new(&b"Hi {{query.name}}"[..]), &context)
///     .unwrap()
///     .read_to_string(&mut html)
///     .unwrap();
/// assert_eq!(html, "Hi &lt;Ada&gt;");
/// ```
pub struct Template;

impl Converter for Template {
    fn content_type(&self) -> &str {
        "text/html; charset=utf-8"
    }

    fn convert(
        &self,
        mut source: Box<dyn Read + Send>,
        context: &Context,
    ) -> io::Result<Box<dyn Read + Send>> {
        let mut text = String::new();
        source.read_to_string(&mut text)?;
        let html = Handlebars::new()
            .render_template(&text, context)
            .map_err(io::Error::other)?;
        Ok(Box::new(Cursor::new(html)))
    }

    fn accepts_post(&self) -> bool {
        true
    }
}

/// Converters indexed by file extension (without the dot).
pub type Converters = HashMap<String, Box<dyn Converter>>;

/// The converters enabled by default: `md` and `hbs`.
pub fn default_converters() -> Converters {
    let mut converters: Converters = HashMap::new();
    converters.insert("md".to_string(), Box::new(Markdown));
    converters.insert("hbs".to_string(), Box::new(Template));
    converters
}
