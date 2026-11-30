//! UTC timestamps in exactly the text forms `chrono` produced (#322).
//!
//! gwi moved from `chrono` to [`jiff`], but its files (the lease, insert and
//! import ledgers, the Gmail sync manifest and state) and its JSON, YAML and
//! text output were all written by `chrono`. `jiff`'s own formatting differs:
//! its RFC 3339 form uses the fewest fractional digits that keep the value
//! (`.12` where `chrono` wrote `.120`), and it has no equivalent of `chrono`'s
//! `Display` form. These helpers reproduce `chrono`'s output byte for byte:
//!
//! - [`to_rfc3339`] (and the [`rfc3339`] / [`rfc3339::option`] serde modules) is
//!   `to_rfc3339_opts(SecondsFormat::AutoSi, true)`, which `chrono`'s serde used:
//!   a `Z` suffix and a fraction only when it is non-zero, in groups of 3, 6 or
//!   9 digits.
//! - [`to_rfc3339_secs`] and [`to_rfc3339_millis`] are `SecondsFormat::Secs` and
//!   `SecondsFormat::Millis` with `Z`, both truncating.
//! - [`display`] is `chrono`'s `Display` for `DateTime<Utc>`:
//!   `2026-09-11 10:20:30.120 UTC`.
//!
//! Reading accepts everything `chrono`'s serde wrote, and any RFC 3339 offset
//! (`+00:00` included), with 0 to 9 fractional digits.
//!
//! `jiff`'s `serde` feature is deliberately left off, so a timestamp field
//! without `#[serde(with = "crate::utils::timestamp::rfc3339")]` (or
//! `rfc3339::option`) fails to compile rather than silently changing format.

use std::fmt;

use jiff::Timestamp;

const NANOS_PER_SECOND: i128 = 1_000_000_000;

/// The fractional-second digits `chrono`'s `AutoSi` writes for `ts`: none for a
/// whole second, else the fewest of 3, 6 or 9 that represent it exactly.
fn auto_si_digits(ts: Timestamp) -> usize {
    // The sub-second part of the civil time, which is non-negative even before
    // the epoch (unlike `Timestamp::subsec_nanosecond`).
    let nanos = ts.as_nanosecond().rem_euclid(NANOS_PER_SECOND);
    if nanos == 0 {
        0
    } else if nanos % 1_000_000 == 0 {
        3
    } else if nanos % 1_000 == 0 {
        6
    } else {
        9
    }
}

/// `chrono`'s `to_rfc3339_opts(SecondsFormat::AutoSi, true)`: the form every
/// persisted timestamp is written in.
pub(crate) fn to_rfc3339(ts: Timestamp) -> String {
    format!("{ts:.prec$}", prec = auto_si_digits(ts))
}

/// `chrono`'s `to_rfc3339_opts(SecondsFormat::Secs, true)`: whole seconds,
/// any fraction truncated.
pub(crate) fn to_rfc3339_secs(ts: Timestamp) -> String {
    format!("{ts:.0}")
}

/// `chrono`'s `to_rfc3339_opts(SecondsFormat::Millis, true)`: always three
/// fractional digits, truncated.
pub(crate) fn to_rfc3339_millis(ts: Timestamp) -> String {
    format!("{ts:.3}")
}

/// `chrono`'s `Display` for `DateTime<Utc>`, used in human-readable messages:
/// `2026-09-11 10:20:30 UTC`, with the fraction written as [`to_rfc3339`] does.
pub(crate) fn display(ts: Timestamp) -> Display {
    Display(ts)
}

/// The value [`display`] returns; formats lazily.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Display(Timestamp);

impl fmt::Display for Display {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ts = self.0;
        let digits = auto_si_digits(ts);
        write!(f, "{}", ts.strftime("%Y-%m-%d %H:%M:%S"))?;
        if digits > 0 {
            let nanos = ts.as_nanosecond().rem_euclid(NANOS_PER_SECOND);
            let scaled = nanos / 10_i128.pow(9 - u32::try_from(digits).unwrap_or(9));
            write!(f, ".{scaled:0digits$}")?;
        }
        f.write_str(" UTC")
    }
}

/// Parses an RFC 3339 timestamp with any offset (`Z`, `+00:00`, `+02:00`) and
/// 0 to 9 fractional digits, as `chrono`'s `DateTime<Utc>` parsing did.
pub(crate) fn parse(s: &str) -> Result<Timestamp, jiff::Error> {
    s.parse()
}

/// `chrono`'s `NaiveDate::parse_from_str(s, "%Y-%m-%d")`, which user-supplied
/// dates (`--since`, `--until`, `--date-between`) are parsed with.
pub(crate) fn parse_ymd(s: &str) -> Option<jiff::civil::Date> {
    jiff::civil::Date::strptime("%Y-%m-%d", s).ok()
}

/// The instant a UTC civil datetime names (`chrono`'s `NaiveDateTime::and_utc`).
///
/// `jiff`'s timestamps stop a day short of the civil range at each end
/// (`9999-12-30T22:00Z` at the top), where `chrono`'s went on; a civil time
/// past either end becomes [`Timestamp::MAX`] or [`Timestamp::MIN`], which
/// orders the same against every representable instant.
pub(crate) fn from_utc(dt: jiff::civil::DateTime) -> Timestamp {
    jiff::tz::Offset::UTC
        .to_timestamp(dt)
        .unwrap_or(if dt.year() > 0 {
            Timestamp::MAX
        } else {
            Timestamp::MIN
        })
}

/// The UTC civil datetime of `ts`, for its calendar fields.
pub(crate) fn to_utc(ts: Timestamp) -> jiff::civil::DateTime {
    jiff::tz::Offset::UTC.to_datetime(ts)
}

/// `chrono`'s `DateTime::from_timestamp_millis`: `None` when out of range.
pub(crate) fn from_millis(ms: i64) -> Option<Timestamp> {
    Timestamp::from_millisecond(ms).ok()
}

/// `chrono`'s `DateTime::timestamp_millis`: milliseconds since the epoch,
/// rounded down (`Timestamp::as_millisecond` rounds toward zero, which differs
/// before 1970).
pub(crate) fn as_millis(ts: Timestamp) -> i64 {
    // In range: |nanoseconds| / 10^6 for any `Timestamp` fits an `i64`.
    i64::try_from(ts.as_nanosecond().div_euclid(1_000_000)).unwrap_or(i64::MIN)
}

/// Serde for a [`Timestamp`] field, in `chrono`'s serde format:
/// `#[serde(with = "crate::utils::timestamp::rfc3339")]`.
pub(crate) mod rfc3339 {
    use jiff::Timestamp;
    use serde::{Deserialize, Deserializer, Serializer};

    /// Writes [`super::to_rfc3339`].
    pub(crate) fn serialize<S: Serializer>(ts: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::to_rfc3339(*ts))
    }

    /// Reads anything [`super::parse`] accepts.
    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Timestamp, D::Error> {
        let s = std::borrow::Cow::<str>::deserialize(d)?;
        super::parse(&s).map_err(serde::de::Error::custom)
    }

    /// Serde for an `Option<Timestamp>` field. `None` is `null`; pair it with
    /// `default` when the field may be missing, as for any `with` field.
    pub(crate) mod option {
        use jiff::Timestamp;
        use serde::{Deserialize, Deserializer, Serializer};

        /// Writes `null` or [`super::super::to_rfc3339`].
        #[allow(clippy::ref_option)] // The signature serde's `with` requires.
        pub(crate) fn serialize<S: Serializer>(
            ts: &Option<Timestamp>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            match ts {
                Some(ts) => s.serialize_some(&super::super::to_rfc3339(*ts)),
                None => s.serialize_none(),
            }
        }

        /// Reads `null` or anything [`super::super::parse`] accepts.
        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Option<Timestamp>, D::Error> {
            Option::<std::borrow::Cow<'de, str>>::deserialize(d)?
                .map(|s| super::super::parse(&s).map_err(serde::de::Error::custom))
                .transpose()
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// `(seconds, nanoseconds)` and the strings `chrono` 0.4.45 produced for them:
    /// `to_rfc3339_opts(AutoSi, true)`, `(Secs, true)`, `(Millis, true)` and
    /// `Display`. Captured from `chrono` before it was removed (#322).
    const CHRONO_FORMS: &[(i64, i32, &str, &str, &str, &str)] = &[
        (
            0,
            0,
            "1970-01-01T00:00:00Z",
            "1970-01-01T00:00:00Z",
            "1970-01-01T00:00:00.000Z",
            "1970-01-01 00:00:00 UTC",
        ),
        (
            1_789_122_030,
            0,
            "2026-09-11T10:20:30Z",
            "2026-09-11T10:20:30Z",
            "2026-09-11T10:20:30.000Z",
            "2026-09-11 10:20:30 UTC",
        ),
        (
            1_789_122_030,
            120_000_000,
            "2026-09-11T10:20:30.120Z",
            "2026-09-11T10:20:30Z",
            "2026-09-11T10:20:30.120Z",
            "2026-09-11 10:20:30.120 UTC",
        ),
        (
            1_789_122_030,
            123_456_000,
            "2026-09-11T10:20:30.123456Z",
            "2026-09-11T10:20:30Z",
            "2026-09-11T10:20:30.123Z",
            "2026-09-11 10:20:30.123456 UTC",
        ),
        (
            1_789_122_030,
            123_456_789,
            "2026-09-11T10:20:30.123456789Z",
            "2026-09-11T10:20:30Z",
            "2026-09-11T10:20:30.123Z",
            "2026-09-11 10:20:30.123456789 UTC",
        ),
        (
            1_789_122_030,
            999_999_999,
            "2026-09-11T10:20:30.999999999Z",
            "2026-09-11T10:20:30Z",
            "2026-09-11T10:20:30.999Z",
            "2026-09-11 10:20:30.999999999 UTC",
        ),
        (
            1_789_122_030,
            1_000,
            "2026-09-11T10:20:30.000001Z",
            "2026-09-11T10:20:30Z",
            "2026-09-11T10:20:30.000Z",
            "2026-09-11 10:20:30.000001 UTC",
        ),
        (
            1_789_122_030,
            1,
            "2026-09-11T10:20:30.000000001Z",
            "2026-09-11T10:20:30Z",
            "2026-09-11T10:20:30.000Z",
            "2026-09-11 10:20:30.000000001 UTC",
        ),
        (
            -1,
            500_000_000,
            "1969-12-31T23:59:59.500Z",
            "1969-12-31T23:59:59Z",
            "1969-12-31T23:59:59.500Z",
            "1969-12-31 23:59:59.500 UTC",
        ),
        (
            -62_135_596_800,
            0,
            "0001-01-01T00:00:00Z",
            "0001-01-01T00:00:00Z",
            "0001-01-01T00:00:00.000Z",
            "0001-01-01 00:00:00 UTC",
        ),
        (
            253_402_207_199,
            999_999_999,
            "9999-12-30T21:59:59.999999999Z",
            "9999-12-30T21:59:59Z",
            "9999-12-30T21:59:59.999Z",
            "9999-12-30 21:59:59.999999999 UTC",
        ),
    ];

    fn ts(secs: i64, nanos: i32) -> Timestamp {
        // A negative `secs` with positive `nanos` is how `chrono` stores a
        // pre-epoch fraction; `jiff` wants both parts to share a sign.
        Timestamp::from_nanosecond(i128::from(secs) * NANOS_PER_SECOND + i128::from(nanos)).unwrap()
    }

    #[test]
    fn formats_match_chrono() {
        for &(secs, nanos, auto, whole, millis, shown) in CHRONO_FORMS {
            let t = ts(secs, nanos);
            assert_eq!(to_rfc3339(t), auto, "{secs}.{nanos}");
            assert_eq!(to_rfc3339_secs(t), whole, "{secs}.{nanos}");
            assert_eq!(to_rfc3339_millis(t), millis, "{secs}.{nanos}");
            assert_eq!(display(t).to_string(), shown, "{secs}.{nanos}");
        }
    }

    /// Pins [`CHRONO_FORMS`] to `chrono` itself while it is still a dependency.
    #[test]
    fn chrono_forms_are_what_chrono_writes() {
        use chrono::{DateTime, SecondsFormat};
        for &(secs, nanos, auto, whole, millis, shown) in CHRONO_FORMS {
            let c = DateTime::from_timestamp(secs, u32::try_from(nanos).unwrap()).unwrap();
            assert_eq!(c.to_rfc3339_opts(SecondsFormat::AutoSi, true), auto);
            assert_eq!(c.to_rfc3339_opts(SecondsFormat::Secs, true), whole);
            assert_eq!(c.to_rfc3339_opts(SecondsFormat::Millis, true), millis);
            assert_eq!(c.to_string(), shown);
            assert_eq!(serde_json::to_string(&c).unwrap(), format!("\"{auto}\""));
        }
        for (old, new) in crate::test_support::CHRONO_TIMESTAMP_FIXTURES {
            let c: DateTime<chrono::Utc> = serde_json::from_str(&format!("\"{old}\"")).unwrap();
            assert_eq!(
                serde_json::to_string(&c).unwrap(),
                format!("\"{new}\""),
                "{old}"
            );
        }
    }

    /// Sweeps many instants through both crates while `chrono` is a dependency.
    #[test]
    fn helpers_agree_with_chrono_across_a_sweep() {
        use chrono::{DateTime, SecondsFormat};
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        for i in 0..20_000_u32 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let secs =
                i64::try_from(x % 253_402_207_199).unwrap() - 62_135_596_800 * i64::from(i % 2);
            let nanos = match i % 4 {
                0 => 0,
                1 => u32::try_from(x % 1_000).unwrap() * 1_000_000,
                2 => u32::try_from(x % 1_000_000).unwrap() * 1_000,
                _ => u32::try_from(x % 1_000_000_000).unwrap(),
            };
            let c = DateTime::from_timestamp(secs, nanos).unwrap();
            let t = ts(secs, i32::try_from(nanos).unwrap());
            assert_eq!(
                to_rfc3339(t),
                c.to_rfc3339_opts(SecondsFormat::AutoSi, true)
            );
            assert_eq!(
                to_rfc3339_secs(t),
                c.to_rfc3339_opts(SecondsFormat::Secs, true)
            );
            assert_eq!(
                to_rfc3339_millis(t),
                c.to_rfc3339_opts(SecondsFormat::Millis, true)
            );
            assert_eq!(display(t).to_string(), c.to_string());
            assert_eq!(as_millis(t), c.timestamp_millis());
            let back: DateTime<chrono::Utc> = to_rfc3339(t).parse().unwrap();
            assert_eq!(back, c);
            assert_eq!(parse(&c.to_rfc3339()).unwrap(), t);
        }
    }

    /// Dates `chrono`'s `%Y-%m-%d` accepted (`Some`) or refused (`None`).
    const CHRONO_YMD: &[(&str, Option<&str>)] = &[
        ("2026-07-01", Some("2026-07-01")),
        ("2026-7-1", Some("2026-07-01")),
        ("2024-02-29", Some("2024-02-29")),
        ("0001-01-01", Some("0001-01-01")),
        ("2026-02-29", None),
        ("2026-13-01", None),
        ("2026-00-10", None),
        ("2026-01-32", None),
        ("2026/07/01", None),
        ("2026-07-01T00:00:00Z", None),
        ("2026-07", None),
        ("", None),
        ("not-a-date", None),
        ("today", None),
    ];

    #[test]
    fn parse_ymd_matches_chrono() {
        for &(input, want) in CHRONO_YMD {
            let got = parse_ymd(input).map(|d| d.to_string());
            assert_eq!(got.as_deref(), want, "{input:?}");
        }
    }

    /// Pins [`CHRONO_YMD`] to `chrono` itself while it is still a dependency.
    #[test]
    fn chrono_ymd_is_what_chrono_parses() {
        for &(input, want) in CHRONO_YMD {
            let got = chrono::NaiveDate::parse_from_str(input, "%Y-%m-%d")
                .ok()
                .map(|d| d.to_string());
            assert_eq!(got.as_deref(), want, "{input:?}");
        }
    }

    #[test]
    fn parse_reads_every_chrono_form() {
        for &(secs, nanos, auto, ..) in CHRONO_FORMS {
            assert_eq!(parse(auto).unwrap(), ts(secs, nanos), "{auto}");
        }
        for (old, new) in crate::test_support::CHRONO_TIMESTAMP_FIXTURES {
            assert_eq!(to_rfc3339(parse(old).unwrap()), *new, "{old}");
        }
        assert!(parse("2026-09-11").is_err());
        assert!(parse("2026-09-11T10:20:30").is_err());
        assert!(parse("not a timestamp").is_err());
    }

    #[test]
    fn utc_civil_conversions_round_trip() {
        let dt = jiff::civil::date(2026, 9, 11).at(10, 20, 30, 120_000_000);
        let t = from_utc(dt);
        assert_eq!(to_rfc3339(t), "2026-09-11T10:20:30.120Z");
        assert_eq!(to_utc(t), dt);
        assert_eq!(
            from_utc(jiff::civil::date(9999, 12, 31).at(23, 59, 59, 0)),
            Timestamp::MAX
        );
        assert_eq!(
            from_utc(jiff::civil::date(-9999, 1, 1).at(0, 0, 0, 0)),
            Timestamp::MIN
        );
    }

    #[test]
    fn from_millis_matches_chrono() {
        assert_eq!(
            to_rfc3339(from_millis(1_700_000_000_123).unwrap()),
            "2023-11-14T22:13:20.123Z"
        );
        assert_eq!(
            to_rfc3339(from_millis(-1).unwrap()),
            "1969-12-31T23:59:59.999Z"
        );
        assert_eq!(from_millis(i64::MAX), None);
        assert_eq!(
            as_millis(from_millis(1_700_000_000_123).unwrap()),
            1_700_000_000_123
        );
        assert_eq!(as_millis(ts(-1, 999_999_999)), -1);
        assert_eq!(as_millis(ts(0, 0)), 0);
    }

    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    struct Fields {
        #[serde(with = "rfc3339")]
        at: Timestamp,
        #[serde(default, with = "rfc3339::option")]
        maybe: Option<Timestamp>,
    }

    #[test]
    fn serde_round_trips_in_chrono_format() {
        let json = r#"{"at":"2026-09-11T10:20:30.12+00:00","maybe":"2026-09-11T10:20:30Z"}"#;
        let fields: Fields = serde_json::from_str(json).unwrap();
        assert_eq!(
            serde_json::to_string(&fields).unwrap(),
            r#"{"at":"2026-09-11T10:20:30.120Z","maybe":"2026-09-11T10:20:30Z"}"#
        );

        let fields: Fields = serde_json::from_str(r#"{"at":"1970-01-01T00:00:00Z"}"#).unwrap();
        assert_eq!(fields.maybe, None);
        assert_eq!(
            serde_json::to_string(&fields).unwrap(),
            r#"{"at":"1970-01-01T00:00:00Z","maybe":null}"#
        );
        let null: Fields =
            serde_json::from_str(r#"{"at":"1970-01-01T00:00:00Z","maybe":null}"#).unwrap();
        assert_eq!(null, fields);

        // A YAML document, as `--output yaml` writes, keeps the same string.
        assert_eq!(
            serde_yaml::to_string(&fields).unwrap(),
            "at: 1970-01-01T00:00:00Z\nmaybe: null\n"
        );

        let err = serde_json::from_str::<Fields>(r#"{"at":"yesterday"}"#).unwrap_err();
        assert!(
            err.to_string().contains("yesterday") || err.is_data(),
            "{err}"
        );
    }
}
