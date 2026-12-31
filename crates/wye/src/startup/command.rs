//! Runs a command that the config names, such as one that asks a keychain,
//! for the secret it prints.

use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use gateway_core::duration::show;

/// Where its programs are looked for, whoever runs Wye. A gateway in the
/// background doesn't have the `PATH` of a shell, and what `wye check` finds,
/// that gateway has to find too.
const PATH: &str = "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin";

/// How long it may take: enough to unlock a password manager.
const LIMIT: Duration = Duration::from_secs(60);

/// How long its output may still come once it has ended. A program that it
/// has left running may keep the pipe for good.
const REST: Duration = Duration::from_secs(1);

/// How much of its output is read. No header holds as much.
const MOST_BYTES: u64 = 64 * 1024;

/// How many characters of what it wrote to stderr an error has. They are the
/// last ones, where most programs say what went wrong.
const MOST_SAID: usize = 1000;

/// What `line` prints when `/bin/sh` runs it in `dir`, without surrounding
/// whitespace; else what went wrong, in a line that has what it wrote to
/// stderr, and never what it printed.
pub(super) fn output(line: &str, dir: &Path) -> Result<String, String> {
    output_within(LIMIT, line, dir)
}

fn output_within(limit: Duration, line: &str, dir: &Path) -> Result<String, String> {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", line])
        // The folder of a config named without one is "".
        .current_dir(dir.join("."))
        .env("PATH", PATH)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // For `ended` to stop all of it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut shell = command
        .spawn()
        .map_err(|e| format!("cannot run /bin/sh: {e}"))?;
    // At once, since a program waits when a pipe is full.
    let printed = read(shell.stdout.take());
    let said = read(shell.stderr.take());
    let Some(status) = ended(&mut shell, limit) else {
        return Err(format!("the command didn't end within {}", show(limit)));
    };
    let mut why = match (status.success(), text(&printed).trim()) {
        (true, "") => "the command printed nothing".to_owned(),
        (true, secret) => return Ok(secret.to_owned()),
        (false, _) => format!("the command failed ({status})"),
    };
    let said = text(&said);
    let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    if !said.is_empty() {
        let skipped = said.chars().count().saturating_sub(MOST_SAID);
        why.push_str(": ");
        why.extend(said.chars().skip(skipped));
    }
    // What a shell ends with when there is no such program.
    if status.code() == Some(127) {
        why.push_str(&format!(
            ". Wye looks for programs in {PATH}, so any other needs its whole path"
        ));
    }
    Err(why)
}

/// How the shell has ended. After `limit` it's stopped, with all that it has
/// started.
fn ended(shell: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let begun = Instant::now();
    while begun.elapsed() < limit {
        if let Ok(Some(status)) = shell.try_wait() {
            return Some(status);
        }
        thread::sleep(Duration::from_millis(5));
    }
    let group = format!("kill -s KILL -- -{}", shell.id());
    let _ = Command::new("/bin/sh").args(["-c", &group]).status();
    let _ = shell.kill();
    let _ = shell.wait();
    None
}

/// Reads `pipe` on a thread of its own, up to [`MOST_BYTES`].
fn read(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut pipe = BufReader::new(pipe?.take(MOST_BYTES));
        loop {
            let bytes = pipe.fill_buf().ok()?.to_vec();
            pipe.consume(bytes.len());
            if bytes.is_empty() || tx.send(bytes).is_err() {
                return Some(());
            }
        }
    });
    rx
}

/// All that has come through a pipe, for a command that has ended.
fn text(pipe: &mpsc::Receiver<Vec<u8>>) -> String {
    let mut bytes = Vec::new();
    while let Ok(more) = pipe.recv_timeout(REST) {
        bytes.extend(more);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use wye_testkit::TempDir;

    use super::*;

    /// Whether the process whose number `dir` has in the file `pid` runs.
    fn runs(dir: &Path) -> bool {
        let kill = Command::new("/bin/sh")
            .args(["-c", "kill -0 $(cat pid)"])
            .current_dir(dir)
            .stderr(Stdio::null())
            .status();
        kill.unwrap().success()
    }

    #[test]
    fn a_secret_is_what_the_command_prints() {
        let dir = TempDir::new("command");
        std::fs::write(dir.join("key"), "\nsk-1\n").unwrap();
        // In the config's folder, with the shell's own words.
        assert_eq!(output("cat key", &dir), Ok("sk-1".into()));
        assert_eq!(output("cat key | tr 1 2", &dir), Ok("sk-2".into()));
        // The test's folder, as for `-c wye.toml`.
        assert_eq!(output("echo $((1 + 1))", Path::new("")), Ok("2".into()));
        assert_eq!(output("echo $PATH", &dir), Ok(PATH.into()));
        // More than a pipe holds, on the one that isn't the key's.
        let noisy = "yes | head -c 300000 >&2; echo sk-3";
        assert_eq!(output(noisy, &dir), Ok("sk-3".into()));
    }

    #[test]
    fn a_command_that_prints_no_secret_says_why() {
        let dir = TempDir::new("command-fails");
        let why = |line: &str| output(line, &dir).unwrap_err();
        assert_eq!(
            why("echo sk-secret; echo 'not logged\n in' >&2; exit 3"),
            "the command failed (exit status: 3): not logged in"
        );
        assert_eq!(why("exit 1"), "the command failed (exit status: 1)");
        assert_eq!(why("echo"), "the command printed nothing");
        let long = why("yes traceback | head -c 5000 >&2; echo the reason >&2; exit 1");
        assert!(long.len() < 1100 && long.ends_with("the reason"), "{long}");
        // The pipe hides the exit status.
        let gone = why("no-such-program-of-wye | cat");
        assert!(gone.starts_with("the command printed nothing: "), "{gone}");
        assert!(gone.contains("no-such-program-of-wye"), "{gone}");
        let gone = why("no-such-program-of-wye");
        let hint = ". Wye looks for programs in /usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:\
                    /usr/sbin:/sbin, so any other needs its whole path";
        assert!(gone.contains("not found") && gone.ends_with(hint), "{gone}");
    }

    /// Else each try would leave a process and its pipes.
    #[test]
    fn a_command_that_does_not_end_is_stopped_with_all_it_started() {
        let dir = TempDir::new("command-hangs");
        let line = "echo sk-secret; sleep 600 & echo $! > pid; wait";
        assert_eq!(
            output_within(Duration::from_secs(1), line, &dir),
            Err("the command didn't end within 1s".into())
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while runs(&dir) {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// As ssh does, whose shared connection keeps the pipe.
    #[test]
    fn a_command_may_leave_a_program_running() {
        let dir = TempDir::new("command-leaves");
        let line = "sleep 20 & echo $! > pid; echo sk-4";
        assert_eq!(output(line, &dir), Ok("sk-4".into()));
        assert!(runs(&dir), "nobody waited for it");
        let stop = "kill $(cat pid); echo stopped";
        assert_eq!(output(stop, &dir), Ok("stopped".into()));
    }
}
