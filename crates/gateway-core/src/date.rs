//! Dates as the config and the command line have them, in UTC.

/// Midnight UTC of the date `YYYY-MM-DD`, in Unix seconds; `None` for
/// anything else, an impossible date (`2026-02-30`), or one before 1970.
pub fn midnight(date: &str) -> Option<u64> {
    let mut parts = date.split('-');
    let mut part = |len: usize| {
        parts
            .next()
            .filter(|p| p.len() == len && p.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|p| p.parse::<u32>().ok())
    };
    let (y, m, d) = (part(4)?, part(2)?, part(2)?);
    if parts.next().is_some() || !(1..=12).contains(&m) || d == 0 {
        return None;
    }
    let days = u64::try_from(days_from_civil(i64::from(y), m, d)).ok()?;
    // A day past the month's end lands in the next month.
    (civil(days) == (i64::from(y), m, d)).then_some(days * 86_400)
}

/// The proleptic Gregorian date of a day count since 1970-01-01
/// (Hinnant's `civil_from_days`).
pub fn civil(days: u64) -> (i64, u32, u32) {
    // Days since 0000-03-01, in 400-year eras of 146,097 days.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Hinnant's
/// `days_from_civil`).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let (m, d) = (i64::from(m), i64::from(d));
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_is_a_day_that_exists() {
        assert_eq!(midnight("2026-11-07"), Some(1_794_009_600));
        assert_eq!(midnight("2000-02-29"), Some(951_782_400));
        assert_eq!(midnight("1970-01-01"), Some(0));
        for bad in [
            "2026-02-29",
            "2026-13-01",
            "2026-11-00",
            "2026-11-31",
            "1969-12-31",
            "2026-1-07",
            "2026-11-07-",
            "26-11-07",
            "2026/11/07",
            "+026-11-07",
            "",
        ] {
            assert_eq!(midnight(bad), None, "{bad}");
        }
        // Every day of four centuries reads back.
        for days in 0..146_097 {
            let (y, m, d) = civil(days);
            assert_eq!(days_from_civil(y, m, d), days as i64);
        }
    }
}
