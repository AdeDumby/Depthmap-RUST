//! Access logging.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;

/// Writes one line per request to a log file. Safe to share between threads.
pub struct Logger {
    file: Mutex<File>,
}

impl Logger {
    /// Opens the log file in append mode, creating it (and its folder) if needed.
    ///
    /// ```
    /// use rustweb::logger::Logger;
    /// let path = std::env::temp_dir().join("rustweb_doc.log");
    /// let logger = Logger::open(&path).unwrap();
    /// logger.log("127.0.0.1".parse().unwrap(), "GET /", 200);
    /// assert!(std::fs::read_to_string(&path).unwrap().contains("\"GET /\" 200"));
    /// ```
    pub fn open(path: &Path) -> std::io::Result<Logger> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Logger {
            file: Mutex::new(file),
        })
    }

    /// Records one request: client address, date, request and status code.
    ///
    /// Control characters and quotes in `request` are escaped, so a client
    /// cannot forge extra log lines.
    pub fn log(&self, client: IpAddr, request: &str, status: u16) {
        let request: String = request
            .chars()
            .take(2048)
            .flat_map(char::escape_default)
            .collect();
        let line = format!(
            "{} [{}] \"{}\" {}\n",
            client,
            httpdate::fmt_http_date(SystemTime::now()),
            request,
            status
        );
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_line_per_request() {
        let path = std::env::temp_dir().join("rustweb_test_access.log");
        let _ = std::fs::remove_file(&path);

        let logger = Logger::open(&path).unwrap();
        logger.log("127.0.0.1".parse().unwrap(), "GET /", 200);

        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("127.0.0.1"));
        assert!(content.contains("\"GET /\" 200"));
        let _ = std::fs::remove_file(&path);
    }
}
