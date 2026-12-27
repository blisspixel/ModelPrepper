//! Only canonical UTC dates are safe to compare in lexical order.
use crate::{Error, Result};

fn valid_day(day: &str) -> bool {
    !day.starts_with("0000") && crate::news::parse_ymd_days(day).is_some()
}

pub(super) fn validate_since(day: &str) -> Result<()> {
    if valid_day(day) {
        return Ok(());
    }
    Err(Error::new(
        "invalid_discovery_query",
        "use a UTC date in YYYY-MM-DD form with a year from 0001 to 9999",
    ))
}

/// Reject incomplete times and offsets rather than guessing the UTC day.
pub(super) fn utc_day(timestamp: &str) -> Option<&str> {
    let (day, time) = timestamp.strip_suffix('Z')?.split_once('T')?;
    let clock = if let Some((clock, fraction)) = time.split_once('.') {
        if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        clock
    } else {
        time
    };
    let mut fields = clock.split(':');
    for limit in [24, 60, 60] {
        let field = fields.next()?;
        if field.len() != 2
            || !field.bytes().all(|b| b.is_ascii_digit())
            || field.parse::<u8>().ok()? >= limit
        {
            return None;
        }
    }
    (fields.next().is_none() && valid_day(day)).then_some(day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutoff_and_timestamps_share_calendar_bounds() {
        for day in ["0001-01-01", "2000-02-29", "2024-02-29", "9999-12-31"] {
            validate_since(day).unwrap();
            for time in ["00:00:00", "23:59:59.1", "12:34:56.000000001"] {
                assert_eq!(utc_day(&format!("{day}T{time}Z")), Some(day));
            }
        }
        for day in [
            "0000-01-01",
            "10000-01-01",
            "1900-02-29",
            "2025-02-29",
            "2026-04-31",
            "2026-13-01",
            "2026-01-00",
            "2026-1-01",
            "2026-01-01 ",
            "20\u{e9}-01-01",
            "2026-01-0\u{e9}",
        ] {
            assert_eq!(
                validate_since(day).unwrap_err().code,
                "invalid_discovery_query"
            );
            assert_eq!(utc_day(&format!("{day}T00:00:00Z")), None);
        }
    }

    #[test]
    fn unsupported_times_never_supply_a_day() {
        for suffix in [
            "",
            "Z",
            " 10:00:00Z",
            "T10:00:00",
            "T10:00:00z",
            "T10:00:00+00:00",
            "T24:00:00Z",
            "T12:60:00Z",
            "T12:00:60Z",
            "T9:00:00Z",
            "T+1:00:00Z",
            "T10:00Z",
            "T10:00:00:00Z",
            "T10:00:00.Z",
            "T10:00:00.1.2Z",
            "T10:00:00.\u{e9}Z",
            "T10:\u{e9}:00Z",
        ] {
            assert_eq!(utc_day(&format!("2026-12-26{suffix}")), None, "{suffix}");
        }
    }
}
