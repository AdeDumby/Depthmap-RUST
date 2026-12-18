//! Request statistics, served by the server as JSON on `/stats`.

use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// A snapshot of the statistics.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    /// Total number of requests served.
    pub total_requests: u64,
    /// Number of requests per error code. Codes never returned are absent.
    pub errors: BTreeMap<u16, u64>,
}

/// Thread-safe request counters.
///
/// ```
/// let stats = rustweb::stats::Stats::default();
/// stats.record(200);
/// stats.record(404);
/// assert_eq!(stats.to_json().unwrap(), r#"{"total_requests":2,"errors":{"404":1}}"#);
/// ```
#[derive(Debug, Default)]
pub struct Stats {
    inner: Mutex<Snapshot>,
}

impl Stats {
    /// Counts one answered request.
    pub fn record(&self, status: u16) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.total_requests += 1;
        if status >= 400 {
            *inner.errors.entry(status).or_insert(0) += 1;
        }
    }

    /// Returns a copy of the current counters.
    pub fn snapshot(&self) -> Snapshot {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Serializes the current counters to JSON.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string(&self.snapshot())
    }
}
