//! Times in UTC, as Wye writes and reads them: in the names of rotated logs,
//! in front of the gateway's messages, and in its reports.

use gateway_core::date::{civil, midnight};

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

/// The UTC date and time of `unix_secs`.
fn civil_time(unix_secs: u64) -> ((i64, u32, u32), (u64, u64, u64)) {
    let secs = unix_secs % SECS_PER_DAY;
    (
        civil(unix_secs / SECS_PER_DAY),
        (secs / 3600, secs / 60 % 60, secs % 60),
    )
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
    }
}
