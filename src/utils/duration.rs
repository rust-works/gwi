//! Relative-duration parsing for `--older-than`-style flags.
//!
//! Forked from omni-dev's `cli::log::query::parse_since` (rust-works/omni-dev#2203). Shared by
//! `gwi log` (`--since`/`--until`, `log prune --older-than`) and `drive lease prune`, so both
//! prune commands accept the identical `30m`/`2h`/`1d`/`1w` syntax.

use anyhow::{bail, Context, Result};
use jiff::{SignedDuration, Timestamp};

/// Parses a relative duration like `30m`, `2h`, `1d`, `1w`, `45s` into the
/// absolute cutoff `now - duration`. Shared by every `--older-than`/`--since` flag.
pub fn parse_since(s: &str) -> Result<Timestamp> {
    let s = s.trim();
    let (num, unit) = s.split_at(
        s.find(|c: char| !c.is_ascii_digit())
            .with_context(|| format!("invalid duration: {s} (expected e.g. 30m, 2h, 1d)"))?,
    );
    let n: i64 = num
        .parse()
        .with_context(|| format!("invalid duration: {s} (expected e.g. 30m, 2h, 1d)"))?;
    // Fixed-length units, as before: a day is always 24 hours, a week 168.
    let dur = match unit {
        "s" => Some(SignedDuration::from_secs(n)),
        "m" => SignedDuration::try_from_mins(n),
        "h" => SignedDuration::try_from_hours(n),
        "d" => n.checked_mul(24).and_then(SignedDuration::try_from_hours),
        "w" => n
            .checked_mul(24 * 7)
            .and_then(SignedDuration::try_from_hours),
        other => bail!("invalid duration unit: {other} (use s, m, h, d, or w)"),
    }
    .with_context(|| format!("invalid duration: {s} (out of range)"))?;
    Timestamp::now()
        .checked_sub(dur)
        .ok()
        .with_context(|| format!("invalid duration: {s} (out of range)"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn since_parses_units() {
        for ok in ["45s", "30m", "2h", "1d", "1w", " 2h "] {
            let cutoff = parse_since(ok).unwrap();
            assert!(cutoff < Timestamp::now(), "{ok}");
        }
        assert!(parse_since("10x").is_err());
        assert!(parse_since("h").is_err());
        assert!(parse_since("").is_err());
        assert!(parse_since("30").is_err());
    }

    #[test]
    fn since_units_are_fixed_lengths() {
        let near =
            |a: Timestamp, b: Timestamp| a.duration_since(b).abs() < SignedDuration::from_secs(60);
        assert!(near(
            parse_since("1w").unwrap(),
            parse_since("168h").unwrap()
        ));
        assert!(near(
            parse_since("1d").unwrap(),
            parse_since("24h").unwrap()
        ));
        assert!(near(
            parse_since("1h").unwrap(),
            parse_since("60m").unwrap()
        ));
        assert!(near(
            parse_since("1m").unwrap(),
            parse_since("60s").unwrap()
        ));
    }

    #[test]
    fn since_rejects_oversized_duration() {
        assert!(parse_since("100000000d").is_err()); // subtraction overflow
        assert!(parse_since("9999999999999999w").is_err()); // construction overflow
    }
}
