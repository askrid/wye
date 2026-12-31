//! The usage log's file names: what the writer renames a full log to, and how
//! `wye report` finds those files again.
//!
//! A rotated log is `<stem>-<UTC time>.<extension>` beside the log
//! (`usage-20261107T091500Z.jsonl` for `usage.jsonl`), so the rotated files
//! of one log sort by name in the order they were written, and the log
//! itself (`usage.jsonl`, since `.` sorts after `-`) after them.

use std::path::{Path, PathBuf};

use crate::utc;

/// The name `log` is renamed to when it is rotated at `unix_secs`.
pub(crate) fn rotated(log: &Path, unix_secs: u64) -> PathBuf {
    let (prefix, suffix) = affixes(log);
    log.with_file_name(format!("{prefix}{}{suffix}", utc::compact(unix_secs)))
}

/// Whether the file `name`, beside `log`, is one that [`rotated`] named. A
/// copy such as `usage-backup.jsonl` isn't.
pub(crate) fn is_rotated(log: &Path, name: &str) -> bool {
    let (prefix, suffix) = affixes(log);
    let time = name
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(&suffix));
    time.is_some_and(|time| {
        time.len() == "20261107T091500Z".len()
            && time.bytes().enumerate().all(|(i, b)| match i {
                8 => b == b'T',
                15 => b == b'Z',
                _ => b.is_ascii_digit(),
            })
    })
}

/// `<stem>-` and `.<extension>` (empty without one) of `log`'s file name.
fn affixes(log: &Path) -> (String, String) {
    let stem = log
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let suffix = log
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (format!("{stem}-"), suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_files_sort_before_the_log_in_the_order_written() {
        let log = Path::new("/home/a/.wye/usage.jsonl");
        let first = rotated(log, 1_794_042_900);
        assert_eq!(
            first,
            Path::new("/home/a/.wye/usage-20261107T091500Z.jsonl")
        );
        let second = rotated(log, 1_794_042_901);
        let mut names = [log, &second, &first].map(|p| p.file_name().unwrap().to_owned());
        names.sort();
        assert_eq!(
            names,
            [&first, &second, &log.to_path_buf()].map(|p| p.file_name().unwrap().to_owned())
        );
        let name = |p: &Path| p.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(is_rotated(log, &name(&first)));
        for other in [
            "usage.jsonl",
            "usage-.jsonl",
            "wye.log",
            "usage-1.log",
            "usage.jsonl.1",
            "usage-backup.jsonl",
            "usage-20261107T091500Z-copy.jsonl",
            "usage-20261107-091500Z.jsonl",
        ] {
            assert!(!is_rotated(log, other), "{other}");
        }
        // A log without an extension rotates to names without one.
        let bare = Path::new("usage");
        assert_eq!(rotated(bare, 0), Path::new("usage-19700101T000000Z"));
    }
}
