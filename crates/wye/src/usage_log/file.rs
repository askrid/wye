//! The usage log as a file: appended, created readable only by its owner, and
//! rotated by the writer task at [`ROTATE_BYTES`]. A rotated file is renamed
//! beside the log ([`log_files::rotated`]) and never deleted: what to keep is
//! the operator's choice. A log that the operator moves or deletes is followed
//! by a new one at its path, and one that failed a write is opened again for
//! the next. Two gateways can write to the same log.

use std::{
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};

use tokio::io::AsyncWriteExt;

use super::unix_nanos;
use crate::{log_files, message};

/// Size at which the log is rotated: the line that reaches it is finished
/// first, so a record never spans two files.
pub(crate) const ROTATE_BYTES: u64 = 64 << 20;

/// The usage log file, rotated at a size.
pub struct UsageFile {
    path: PathBuf,
    /// `None` after a failed write, until the next one opens the path again.
    file: Option<tokio::fs::File>,
    /// Which file that is.
    id: FileId,
    /// When `path` was last seen to name it, in Unix seconds.
    checked: u64,
    /// Bytes in the current file.
    size: u64,
    /// The size each file is rotated at.
    max: u64,
    /// The size the current file is rotated at: `max`, or further on after a
    /// rotation failed, so a failing rename is retried once per `max` bytes,
    /// not on every write.
    limit: u64,
    /// Unix seconds in the last rotated file's name. Two rotations within a
    /// second take successive seconds, so names stay unique and in order.
    last: u64,
    /// Whether a failed rotation was reported; only the first is.
    reported: bool,
}

impl UsageFile {
    /// Opens the usage log at `path`, appending, created with mode 600.
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::with_max(path, ROTATE_BYTES)
    }

    pub(super) fn with_max(path: &Path, max: u64) -> io::Result<Self> {
        let opened = open(path)?;
        let mut log = Self {
            path: path.to_owned(),
            file: None,
            id: opened.id,
            checked: 0,
            size: 0,
            max,
            limit: max,
            last: 0,
            reported: false,
        };
        log.go_on_in(opened);
        Ok(log)
    }

    fn go_on_in(&mut self, opened: Opened) {
        self.file = Some(tokio::fs::File::from_std(opened.file));
        self.id = opened.id;
        self.size = opened.size;
        self.limit = self.max;
    }

    /// Writes `buf`, whole lines, rotating where a line reaches the limit.
    pub(super) async fn write_lines(&mut self, buf: &[u8]) -> io::Result<()> {
        let mut file = self.current().await?;
        let mut rest = buf;
        loop {
            if self.size >= self.limit {
                file.flush().await?;
                self.file = Some(file);
                self.rotate().await;
                file = self.current().await?;
            }
            if rest.is_empty() {
                break;
            }
            let (now, later) = rest
                .split_at_checked(cut(rest, self.limit.saturating_sub(self.size)))
                .unwrap_or((rest, &[]));
            file.write_all(now).await?;
            self.size = self.size.saturating_add(now.len() as u64);
            rest = later;
        }
        file.flush().await?;
        self.file = Some(file);
        Ok(())
    }

    /// The file to write to, taken out: one that failed a write is not put
    /// back, and the next write opens the path again. Once a second at most,
    /// the path is looked at first. When it names another file by then, or
    /// none, the log goes on there.
    async fn current(&mut self) -> io::Result<tokio::fs::File> {
        let now = unix_secs();
        if self.file.is_none() || self.checked != now {
            self.checked = now;
            let path = self.path.clone();
            let held = self.file.is_some().then_some(self.id);
            let found = blocking(move || match held {
                Some(_) if held == named(&path) => Ok(None),
                _ => open(&path).map(Some),
            });
            match found.await {
                Ok(Some(opened)) => self.go_on_in(opened),
                Ok(None) => {}
                // Better the moved file than nowhere.
                Err(_) if self.file.is_some() => {}
                Err(e) => return Err(e),
            }
        }
        self.file
            .take()
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// Renames the log beside itself and opens a new one at its path, or only
    /// opens it if another gateway has renamed the log already. On failure
    /// the current file goes on taking records, and the first failure is
    /// reported.
    async fn rotate(&mut self) {
        let at = unix_secs().max(self.last.saturating_add(1));
        let (path, held) = (self.path.clone(), self.id);
        let rotated = blocking(move || {
            if named(&path) != Some(held) {
                return Ok((open(&path)?, at));
            }
            // The name is taken before it is used, so that no two rotations,
            // at the same time or in different runs, use the same one.
            let mut at = at;
            let to = loop {
                let to = log_files::rotated(&path, at);
                match std::fs::File::create_new(&to) {
                    Ok(_) => break to,
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        at = at.saturating_add(1);
                    }
                    Err(e) => return Err(e),
                }
            };
            if let Err(e) = std::fs::rename(&path, &to) {
                let _ = std::fs::remove_file(&to);
                return Err(e);
            }
            Ok((open(&path)?, at))
        });
        match rotated.await {
            Ok((opened, at)) => {
                self.go_on_in(opened);
                self.last = at;
            }
            Err(e) => {
                if !self.reported {
                    self.reported = true;
                    message(format_args!(
                        "cannot rotate the usage log {}: {e}; it keeps growing",
                        self.path.display()
                    ));
                }
                self.limit = self.size.saturating_add(self.max);
            }
        }
    }
}

/// The log just opened.
struct Opened {
    file: std::fs::File,
    id: FileId,
    size: u64,
}

/// Opens `path` for appending, creating it readable only by its owner. A line
/// that a crash or a full disk cut short is ended first, so that the next
/// record has a line of its own.
fn open(path: &Path) -> io::Result<Opened> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    let mut size = metadata.len();
    if metadata.is_file() && size > 0 && last_byte(path).is_ok_and(|b| b != b'\n') {
        file.write_all(b"\n")?;
        size += 1;
    }
    Ok(Opened {
        file,
        id: FileId::of(&metadata),
        size,
    })
}

/// The file that `path` names now, if any.
fn named(path: &Path) -> Option<FileId> {
    std::fs::metadata(path).ok().map(|m| FileId::of(&m))
}

/// The last byte of the file at `path`.
fn last_byte(path: &Path) -> io::Result<u8> {
    let mut file = std::fs::File::open(path)?;
    file.seek(io::SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    let [last] = last;
    Ok(last)
}

/// What tells two files apart, whatever their names: device and inode. Not
/// known on Windows, where an open log can't be moved.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileId(u64, u64);

impl FileId {
    #[cfg(unix)]
    fn of(metadata: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self(metadata.dev(), metadata.ino())
    }

    #[cfg(not(unix))]
    fn of(_: &std::fs::Metadata) -> Self {
        Self(0, 0)
    }
}

/// Runs `f`, which waits for the disk, off the runtime's own threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(io::Error::other(e)))
}

fn unix_secs() -> u64 {
    unix_nanos() / 1_000_000_000
}

/// How much of `rest` (whole lines) to write when `room` bytes are left
/// before the limit: through the end of the line that reaches it, else all.
fn cut(rest: &[u8], room: u64) -> usize {
    let from = usize::try_from(room)
        .unwrap_or(usize::MAX)
        .saturating_sub(1);
    rest.get(from..)
        .and_then(|tail| tail.iter().position(|&b| b == b'\n'))
        .map_or(rest.len(), |i| from + i + 1)
}

#[cfg(test)]
mod tests {
    use wye_testkit::TempDir;

    use super::*;

    fn lines(range: std::ops::Range<usize>) -> Vec<String> {
        // Lengths vary, so lines cross the limit at every offset.
        range
            .map(|i| format!("{{\"n\":{i},\"pad\":\"{}\"}}\n", "x".repeat(i % 37)))
            .collect()
    }

    /// The log's files, oldest first: rotated ones by name, then the log.
    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_line_is_cut_where_it_reaches_the_limit() {
        let buf = b"aaaa\nbb\ncc\n";
        assert_eq!(cut(buf, 1), 5, "the first line reaches it");
        assert_eq!(cut(buf, 5), 5, "it ends exactly at the limit");
        assert_eq!(cut(buf, 6), 8);
        assert_eq!(cut(buf, 100), buf.len());
        assert_eq!(cut(buf, 0), 5);
        assert_eq!(cut(b"no newline", 3), 10);
    }

    #[tokio::test]
    async fn rotation_keeps_records_whole_in_order_and_deletes_nothing() {
        let dir = TempDir::new("rotation");
        let path = dir.join("usage.jsonl");
        let max = 1000;
        let mut log = UsageFile::with_max(&path, max).unwrap();
        let written = lines(0..2000);
        // Batches of 1 to 30 lines, as the writer sends them.
        let mut i = 0;
        while i < written.len() {
            let end = (i + 1 + i % 30).min(written.len());
            log.write_lines(written[i..end].concat().as_bytes())
                .await
                .unwrap();
            i = end;
        }
        let files = files(&dir);
        let longest = written.iter().map(String::len).max().unwrap() as u64;
        let (log_file, rotated) = files.split_last().unwrap();
        assert_eq!(log_file, &path, "the log sorts after its rotated files");
        assert!(rotated.len() > 50, "{}", rotated.len());
        let mut read = Vec::new();
        for file in &files {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(text.is_empty() || text.ends_with('\n'), "{file:?}");
            if file != &path {
                let name = file.file_name().unwrap().to_str().unwrap();
                assert!(log_files::is_rotated(&path, name), "{name}");
                let size = text.len() as u64;
                assert!(size >= max && size < max + longest, "{name}: {size}");
            }
            read.extend(text.split_inclusive('\n').map(str::to_owned));
        }
        assert_eq!(read, written, "every record once, whole, in order");
        #[cfg(unix)]
        for file in &files {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{file:?}: {mode:o}");
        }
    }

    #[tokio::test]
    async fn an_existing_log_is_appended_and_rotated_names_are_never_replaced() {
        let dir = TempDir::new("rotation-kept");
        let path = dir.join("usage.jsonl");
        std::fs::write(&path, "an old line past the limit\n").unwrap();
        // Names the next rotations would take, from an earlier run.
        let now = unix_nanos() / 1_000_000_000;
        let taken: Vec<_> = (now..now + 5)
            .map(|at| log_files::rotated(&path, at))
            .collect();
        for file in &taken {
            std::fs::write(file, "kept\n").unwrap();
        }
        let mut log = UsageFile::with_max(&path, 10).unwrap();
        log.write_lines(b"a new line\nanother\n").await.unwrap();
        for file in &taken {
            assert_eq!(std::fs::read_to_string(file).unwrap(), "kept\n");
        }
        let files = files(&dir);
        assert_eq!(files.len(), taken.len() + 3, "{files:?}");
        let text: Vec<_> = files
            .iter()
            .filter(|f| !taken.contains(f))
            .map(|f| std::fs::read_to_string(f).unwrap())
            .collect();
        // The old file was already at the limit, so it rotated first.
        assert_eq!(
            text,
            ["an old line past the limit\n", "a new line\n", "another\n"]
        );
    }

    /// The one that is behind goes on in the file that the other began.
    #[cfg(unix)]
    #[tokio::test]
    async fn two_gateways_can_share_a_log() {
        let dir = TempDir::new("rotation-shared");
        let path = dir.join("usage.jsonl");
        let mut first = UsageFile::with_max(&path, 10).unwrap();
        let mut second = UsageFile::with_max(&path, 10).unwrap();
        first.write_lines(b"a line past the limit\n").await.unwrap();
        second.rotate().await;
        assert!(!second.reported);
        second.write_lines(b"next\n").await.unwrap();
        let text: Vec<_> = files(&dir)
            .iter()
            .map(|file| std::fs::read_to_string(file).unwrap())
            .collect();
        assert_eq!(text, ["a line past the limit\n", "next\n"]);
    }

    /// A crash or a full disk leaves a line without its end.
    #[tokio::test]
    async fn a_line_cut_short_does_not_take_the_next_with_it() {
        let dir = TempDir::new("log-torn");
        let path = dir.join("usage.jsonl");
        std::fs::write(&path, "{\"n\":1}\n{\"n\":").unwrap();
        let mut log = UsageFile::open(&path).unwrap();
        log.write_lines(b"{\"n\":2}\n").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"n\":1}\n{\"n\":\n{\"n\":2}\n"
        );
    }

    #[tokio::test]
    async fn a_failed_write_loses_its_own_lines_only() {
        let dir = TempDir::new("log-failed");
        let path = dir.join("usage.jsonl");
        let mut log = UsageFile::open(&path).unwrap();
        log.write_lines(b"1\n").await.unwrap();
        // Opened for reading only, so no write to it succeeds.
        let read_only = std::fs::File::open(&path).unwrap();
        log.file = Some(tokio::fs::File::from_std(read_only));
        assert!(log.write_lines(b"2\n").await.is_err());
        log.write_lines(b"3\n").await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "1\n3\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_log_that_was_moved_or_deleted_goes_on_at_its_path() {
        let dir = TempDir::new("log-moved");
        let (path, moved) = (dir.join("usage.jsonl"), dir.join("moved"));
        let mut log = UsageFile::open(&path).unwrap();
        log.write_lines(b"1\n").await.unwrap();
        std::fs::rename(&path, &moved).unwrap();
        // As if a second had passed.
        log.checked = 0;
        log.write_lines(b"2\n").await.unwrap();
        std::fs::remove_file(&path).unwrap();
        log.checked = 0;
        log.write_lines(b"3\n").await.unwrap();
        assert_eq!(std::fs::read_to_string(&moved).unwrap(), "1\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "3\n");
        assert_eq!(log.size, 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_log_that_cannot_rotate_keeps_its_records() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("rotation-denied");
        let path = dir.join("usage.jsonl");
        let mut log = UsageFile::with_max(&path, 10).unwrap();
        std::fs::set_permissions(&*dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        // A superuser renames anyway; there is nothing to test then.
        let denied = std::fs::write(dir.join("probe"), "").is_err();
        let written = lines(0..50).concat();
        log.write_lines(written.as_bytes()).await.unwrap();
        std::fs::set_permissions(&*dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        if denied {
            assert_eq!(files(&dir), std::slice::from_ref(&path));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), written);
            assert!(log.reported);
            // Retried after another `max` bytes, not on every write.
            assert!(log.limit > log.size, "{} {}", log.limit, log.size);
        }
    }
}
