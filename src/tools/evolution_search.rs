use anyhow::{ensure, Context, Result};
use jiff::{SignedDuration, Timestamp};

pub(super) const DEFAULT_LIMIT: usize = 20;
pub(super) const MAX_LIMIT: usize = 100;
const MAX_RANGE_DAYS: i64 = 31;

pub(super) fn default_limit() -> usize {
    DEFAULT_LIMIT
}

pub(super) fn validate_limit(limit: usize) -> Result<usize> {
    ensure!(
        (1..=MAX_LIMIT).contains(&limit),
        "Limit must be between 1 and {MAX_LIMIT}"
    );
    Ok(limit)
}

pub(super) fn parse_range(start: &str, end: &str) -> Result<(Timestamp, Timestamp)> {
    let start = parse_boundary(start).context("Invalid start time")?;
    let end = parse_boundary(end).context("Invalid end time")?;
    ensure!(start < end, "The end time must be after the start time");
    ensure!(
        end.duration_since(start) <= SignedDuration::from_secs(MAX_RANGE_DAYS * 86_400),
        "Search is limited to a {MAX_RANGE_DAYS}-day range"
    );
    Ok((start, end))
}

fn parse_boundary(value: &str) -> Result<Timestamp> {
    let bytes = value.as_bytes();
    let has_seconds = matches!(bytes, [.., b'Z'] if bytes.len() == 20)
        || (bytes.len() == 25 && matches!(bytes[19], b'+' | b'-') && bytes[22] == b':');
    ensure!(
        has_seconds
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes[10] == b'T'
            && bytes[13] == b':'
            && bytes[16] == b':',
        "Use RFC 3339 in whole seconds with Z or an explicit offset"
    );
    Ok(value.parse()?)
}
