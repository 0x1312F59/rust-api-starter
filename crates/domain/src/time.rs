use chrono::{DateTime, DurationRound, TimeDelta, Utc};

/// Current time truncated to millisecond precision.
///
/// MongoDB stores dates with millisecond precision while SQL backends keep
/// microseconds. Truncating at the source means a value read back from any
/// backend compares equal to the value that was written.
pub fn now() -> DateTime<Utc> {
    truncate(Utc::now())
}

/// Truncates a timestamp to millisecond precision.
pub fn truncate(ts: DateTime<Utc>) -> DateTime<Utc> {
    ts.duration_trunc(TimeDelta::milliseconds(1)).unwrap_or(ts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    #[test]
    fn now_has_millisecond_precision() {
        assert_eq!(now().nanosecond() % 1_000_000, 0);
    }
}
