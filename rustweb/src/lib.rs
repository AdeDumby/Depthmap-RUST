//! A small HTTP/1.0 and HTTP/1.1 web server library, built on the standard library.
//!
//! - [`server::Server`] accepts connections and answers requests.
//! - [`request`] and [`response`] implement the HTTP protocol.
//! - [`static_files`] serves a folder, with pluggable [`converter`]s and [`range`] requests.
//! - [`cgi`] runs programs, [`upload`] saves files and [`form`] decodes form data.
//!
//! ```no_run
//! use rustweb::config::Config;
//! use rustweb::server::Server;
//! use std::path::Path;
//!
//! let config = Config::load(Path::new("config.toml")).unwrap();
//! Server::bind(config).unwrap().run();
//! ```

#![warn(missing_docs)]

pub mod body;
pub mod cgi;
pub mod config;
pub mod converter;
pub mod form;
pub mod logger;
pub mod range;
pub mod request;
pub mod response;
pub mod server;
pub mod static_files;
pub mod stats;
pub mod upload;
