//! Times in UTC, as Wye writes and reads them: in the names of rotated logs,
//! in front of the gateway's messages, and in `wye report --since`.

/// Now, in Unix seconds.
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

const SECS_PER_DAY: u64 = 86_400;

/// `unix_secs` as `20261107T091500Z`.
pub(crate) fn compact(unix_secs: u64) -> String {
    let ((y, m, d), (hh, mm, ss)) = civil_time(unix_secs);
    format!("{y:04}{m:02}{d:02}T{hh:02}{mm:02}{ss:02}Z")
}

/// `unix_secs` as `2026-11-07 09:15:00 UTC`.
pub(crate) fn readable(unix_secs: u64) -> String {
    let ((y, m, d), (hh, mm, ss)) = civil_time(unix_secs);
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02} UTC")
}

/// `unix_secs` as `2026-11-07T09:15:00Z`: when a message was logged.
pub(crate) fn stamp(unix_secs: u64) -> String {
    let ((y, m, d), (hh, mm, ss)) = civil_time(unix_secs);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// The time that [`stamp`] wrote, in Unix seconds.
pub(crate) fn from_stamp(stamp: &str) -> Option<u64> {
    let stamp = stamp.strip_suffix('Z').filter(|rest| rest.len() == 19)?;
    let (date, time) = stamp.split_once('T')?;
    let mut parts = time.splitn(3, ':').map(|part| part.parse::<u64>().ok());
    let (hh, mm, ss) = (parts.next()??, parts.next()??, parts.next()??);
    Some(midnight(date)? + hh * 3600 + mm * 60 + ss)
}

/// Midnight UTC of the date `YYYY-MM-DD`, in Unix seconds; `None` for
/// anything else, an impossible date (`2026-02-30`), or one before 1970.
pub(crate) fn midnight(date: &str) -> Option<u64> {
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
    (civil(days) == (i64::from(y), m, d)).then_some(days * SECS_PER_DAY)
}

/// The UTC date and time of `unix_secs`.
fn civil_time(unix_secs: u64) -> ((i64, u32, u32), (u64, u64, u64)) {
    let secs = unix_secs % SECS_PER_DAY;
    (
        civil(unix_secs / SECS_PER_DAY),
        (secs / 3600, secs / 60 % 60, secs % 60),
    )
}

/// The proleptic Gregorian date of a day count since 1970-01-01
/// (Hinnant's `civil_from_days`).
fn civil(days: u64) -> (i64, u32, u32) {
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
    fn times_read_as_utc() {
        assert_eq!(compact(0), "19700101T000000Z");
        // 2026-11-07 09:15:00 UTC.
        assert_eq!(compact(1_794_042_900), "20261107T091500Z");
        assert_eq!(readable(1_794_042_900), "2026-11-07 09:15:00 UTC");
        assert_eq!(readable(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(stamp(1_794_042_901), "2026-11-07T09:15:01Z");
        assert_eq!(from_stamp("2026-11-07T09:15:01Z"), Some(1_794_042_901));
        for bad in [
            "wye:",
            "2026-11-07T09:15Z",
            "2026-11-07T09:15:01",
            "T::Z",
            "",
        ] {
            assert_eq!(from_stamp(bad), None, "{bad}");
        }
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
