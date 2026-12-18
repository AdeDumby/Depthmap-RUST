//! Server configuration, loaded from a TOML file.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The server configuration.
#[derive(Debug, Deserialize)]
pub struct Config {
    /// Address and port to listen on. Defaults to `127.0.0.1:8080`.
    #[serde(default = "default_address")]
    pub address: String,
    /// Folder containing the static files to serve.
    pub root: PathBuf,
    /// File served when the requested resource is a folder.
    pub index: String,
    /// File (inside `root`) used as the body of 404 responses.
    pub not_found: String,
    /// Path of the access log file.
    pub log_file: PathBuf,
    /// Maps file extensions (without the dot) to MIME types.
    pub mime_types: HashMap<String, String>,
    /// Largest request body accepted, in bytes. Defaults to 10 MiB.
    #[serde(default = "default_max_body")]
    pub max_body_bytes: u64,
    /// Enables `POST /upload`. Disabled when absent.
    pub uploads: Option<UploadConfig>,
    /// Enables `/cgi-bin/`. Disabled when absent.
    pub cgi: Option<CgiConfig>,
}

/// Settings of file uploads.
#[derive(Debug, Deserialize)]
pub struct UploadConfig {
    /// Folder where uploaded files are saved. Must be outside `root`.
    pub dir: PathBuf,
}

/// Settings of CGI programs.
#[derive(Debug, Deserialize)]
pub struct CgiConfig {
    /// Folder containing the programs. Must be outside `root`.
    pub dir: PathBuf,
    /// Seconds a program may run. Defaults to 5.
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// Command used to run each extension, e.g. `py = ["python"]`.
    #[serde(default)]
    pub interpreters: HashMap<String, Vec<String>>,
}

fn default_max_body() -> u64 {
    10 * 1024 * 1024
}

fn default_timeout() -> u64 {
    5
}

fn default_address() -> String {
    "127.0.0.1:8080".to_string()
}

impl Config {
    /// Parses a configuration from TOML text.
    ///
    /// ```
    /// let cfg = rustweb::config::Config::parse(r#"
    ///     root = "public"
    ///     index = "index.html"
    ///     not_found = "404.html"
    ///     log_file = "access.log"
    ///     [mime_types]
    ///     html = "text/html"
    /// "#).unwrap();
    /// assert_eq!(cfg.index, "index.html");
    /// ```
    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| format!("invalid config: {e}"))
    }

    /// Loads a configuration from a TOML file.
    ///
    /// Relative paths inside it are resolved against the working directory.
    ///
    /// ```
    /// use std::path::Path;
    /// assert!(rustweb::config::Config::load(Path::new("missing.toml")).is_err());
    /// ```
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Config::parse(&text)
    }
}
