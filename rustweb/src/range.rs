//! The `Range` request header.

/// What to send for a `Range` header.
#[derive(Debug, PartialEq)]
pub enum Range {
    /// The whole resource: no usable range was asked for.
    Full,
    /// The bytes from `start` to `end`, both included (206).
    Partial {
        /// First byte.
        start: u64,
        /// Last byte.
        end: u64,
    },
    /// The range is outside the resource (416).
    Unsatisfiable,
}

/// Interprets a `Range` header for a resource of `length` bytes.
///
/// Only a single `bytes` range is supported. Anything else, including several
/// ranges, is ignored, which HTTP allows.
///
/// ```
/// use rustweb::range::{parse_range, Range};
///
/// assert_eq!(parse_range("bytes=2-", 10), Range::Partial { start: 2, end: 9 });
/// assert_eq!(parse_range("bytes=-3", 10), Range::Partial { start: 7, end: 9 });
/// assert_eq!(parse_range("bytes=20-", 10), Range::Unsatisfiable);
/// assert_eq!(parse_range("bytes=0-1,4-5", 10), Range::Full);
/// ```
pub fn parse_range(header: &str, length: u64) -> Range {
    let number = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    let Some((first, last)) = header
        .strip_prefix("bytes=")
        .and_then(|s| s.split_once('-'))
    else {
        return Range::Full;
    };
    let (start, end) = match (number(first), number(last)) {
        // The last `n` bytes.
        (None, Some(n)) if first.is_empty() => {
            if n == 0 || length == 0 {
                return Range::Unsatisfiable;
            }
            (length.saturating_sub(n), length - 1)
        }
        (Some(start), None) if last.is_empty() => (start, u64::MAX),
        (Some(start), Some(end)) if start <= end => (start, end),
        _ => return Range::Full,
    };
    if start >= length {
        return Range::Unsatisfiable;
    }
    Range::Partial {
        start,
        end: end.min(length - 1),
    }
}
