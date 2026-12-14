//! Daily UTC window for starting payload requests. A window never grants permission.
use crate::{Error, Result};

pub(crate) const ALWAYS: &str = "always";

pub(crate) fn is_always(text: &str) -> bool {
    text == ALWAYS
}

fn invalid() -> Error {
    Error::new(
        "invalid_download_window",
        "Use always or a daily UTC window like 22:00-06:00. Use two distinct times from 00:00 to 23:59.",
    )
}

fn minute(text: &str) -> Result<u64> {
    let pair = |digits: &str| {
        if digits.len() != 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        digits.parse::<u64>().map_err(|_| invalid())
    };
    let (hour, minute) = text.split_once(':').ok_or_else(invalid)?;
    let (hour, minute) = (pair(hour)?, pair(minute)?);
    if hour >= 24 || minute >= 60 {
        return Err(invalid());
    }
    Ok(hour * 60 + minute)
}

fn parse(text: &str) -> Result<Option<(u64, u64)>> {
    if is_always(text) {
        return Ok(None);
    }
    let (start, end) = text.split_once('-').ok_or_else(invalid)?;
    let (start, end) = (minute(start)?, minute(end)?);
    if start == end {
        return Err(invalid());
    }
    Ok(Some((start, end)))
}

/// Accept exactly `always` or two distinct 24-hour times in `HH:MM-HH:MM` form.
pub fn validate(text: &str) -> Result<()> {
    parse(text).map(|_| ())
}

/// Include the start minute and exclude the end minute, also across midnight.
pub fn allows(text: &str, unix_seconds: u64) -> Result<bool> {
    let Some((start, end)) = parse(text)? else {
        return Ok(true);
    };
    let now = unix_seconds % 86_400 / 60;
    Ok(if start < end {
        (start..end).contains(&now)
    } else {
        now >= start || now < end
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_window_repeats_daily_at_minute_boundaries() {
        for day in [0_u64, 86_400, 20_000 * 86_400] {
            let active = |second: u64| allows("01:00-01:01", day + second).unwrap();
            assert!(!active(3599));
            assert!(active(3600));
            assert!(active(3659));
            assert!(!active(3660));
        }
        assert!(allows("always", u64::MAX).unwrap());
    }

    #[test]
    fn overnight_window_wraps_and_midnight_can_be_either_endpoint() {
        let active = |second| allows("23:59-00:01", second).unwrap();
        assert!(active(0));
        assert!(!active(60));
        assert!(!active(86_339));
        assert!(active(86_340));
        assert!(active(86_459));
        assert!(!active(86_460));
        assert!(!allows("23:59-00:00", 86_400).unwrap());
        assert!(allows("00:00-23:59", 86_400).unwrap());
    }

    #[test]
    fn invalid_ranges_fail_closed_at_validation_and_use() {
        for bad in [
            "",
            "ALWAYS",
            "always ",
            " 01:00-02:00",
            "00:00-00:00",
            "09:15-09:15",
            "24:00-00:15",
            "23:00-24:00",
            "12:60-13:00",
            "01:00-2:00",
            "1:00-02:00",
            "01:00-02:0",
            "01:00-02:00Z",
            "01:00-02:00-03:00",
            "+1:00-02:00",
            "é:00-02:00",
        ] {
            assert_eq!(
                validate(bad).unwrap_err().code,
                "invalid_download_window",
                "{bad:?}"
            );
            assert!(allows(bad, 0).is_err(), "{bad:?}");
        }
    }
}
