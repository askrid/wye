//! What the message log says about the gateway that writes it.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use crate::{LISTENING, METRICS_AT, STOPPED, THROUGH, utc};

/// How much of the log's end is read.
const TAIL: i64 = 1 << 20;

/// A gateway that has started and hasn't stopped since.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Running {
    /// When it began to listen, in Unix seconds.
    pub since: u64,
    pub version: String,
    /// Where Prometheus can read its metrics.
    pub metrics: Option<String>,
    /// The proxy it goes through, without a login.
    pub proxy: Option<String>,
}

/// The end of the message log at `path`, as far as there is one.
pub(super) fn tail(path: &Path) -> String {
    let mut tail = Vec::new();
    if let Ok(mut file) = File::open(path) {
        // A log shorter than that is read from its start.
        let _ = file.seek(SeekFrom::End(-TAIL));
        let _ = file.read_to_end(&mut tail);
    }
    String::from_utf8_lossy(&tail).into_owned()
}

/// The gateway that runs, if the last of `log`'s messages about starting and
/// stopping is that one has started. 0.2 wrote neither time nor version, so
/// one of its gateways isn't known.
pub(super) fn running(log: &str) -> Option<Running> {
    let (time, message) = log
        .lines()
        .rev()
        .map(|line| line.split_once("wye: ").unwrap_or_default())
        .find(|(_, message)| message.starts_with(LISTENING) || *message == STOPPED)?;
    let (_, about) = message.strip_suffix(')')?.split_once("(version ")?;
    let (about, proxy) = cut(about, THROUGH);
    let (about, metrics) = cut(about, METRICS_AT);
    Some(Running {
        since: utc::from_stamp(time.trim_end())?,
        version: about.split_once(',')?.0.to_owned(),
        metrics,
        proxy,
    })
}

/// `text` before the last `mark`, and what follows that, if there is one.
fn cut<'a>(text: &'a str, mark: &str) -> (&'a str, Option<String>) {
    match text.rsplit_once(mark) {
        Some((before, after)) => (before, Some(after.to_owned())),
        None => (text, None),
    }
}

/// The last message in `log`.
pub(super) fn last(log: &str) -> Option<&str> {
    log.lines().rev().find(|line| !line.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_says_what_runs_since_when() {
        let start = "2026-11-07T09:15:01Z wye: listening on http://127.0.0.1:9930 (version 0.3.0, \
                     config ~/.wye/wye.toml, usage log ~/.wye/usage.jsonl)\n";
        let stop = "2026-11-07T10:00:00Z wye: stopped\n";
        let failed = "2026-11-07T10:00:01Z wye: cannot listen on 127.0.0.1:9930\n";
        let known = |metrics: Option<&str>, proxy: Option<&str>| {
            Some(Running {
                since: 1_794_042_901,
                version: "0.3.0".into(),
                metrics: metrics.map(str::to_owned),
                proxy: proxy.map(str::to_owned),
            })
        };
        let (at, through) = ("http://127.0.0.1:9931/metrics", "http://proxy.example:3128");
        let with = |more: &str| start.replace(".jsonl)", &format!(".jsonl{more})"));
        let [behind, shown] = [
            format!(", proxy {through}"),
            format!(", metrics at {at}, proxy {through}"),
        ]
        .map(|more| with(&more));
        let known_behind = known(None, Some(through));
        let known_shown = known(Some(at), Some(through));
        let known = known(None, None);
        for (log, expected) in [
            (start.to_owned(), &known),
            (behind, &known_behind),
            (shown, &known_shown),
            (format!("{stop}{start}{failed}\n"), &known),
            (format!("{start}{stop}"), &None),
            (format!("{start}{stop}{failed}"), &None),
            (String::new(), &None),
            (
                "wye: listening on http://127.0.0.1:8080 (config /a, usage log /b)\n".to_owned(),
                &None,
            ),
        ] {
            assert_eq!(&running(&log), expected, "{log}");
        }
        assert_eq!(last(&format!("{start}{failed}\n")), Some(failed.trim_end()));
        assert_eq!(last(""), None);
    }

    #[test]
    fn a_long_log_is_read_from_its_end() {
        let dir = wye_testkit::TempDir::new("messages");
        let log = dir.join("wye.log");
        assert_eq!(tail(&log), "", "a missing log says nothing");
        std::fs::write(&log, format!("{}\nthe end\n", "x".repeat(3 << 20))).unwrap();
        let end = tail(&log);
        assert_eq!((end.len(), last(&end)), (1 << 20, Some("the end")));
    }
}
