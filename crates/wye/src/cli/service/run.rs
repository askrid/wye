//! Running the service manager's commands, and waiting for what they do.

use std::{
    io::Write,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use super::definition::Commands;

/// How often launchd is asked to load the service while the old gateway
/// finishes its answers.
const RETRY_EVERY: Duration = Duration::from_millis(500);
/// `launchctl bootout`'s exit statuses when there is nothing to stop: the
/// service isn't loaded, or its user has no session (macOS 26).
const NOT_LOADED: [Option<i32>; 2] = [Some(3), Some(112)];

/// Runs the commands one after the other, up to the first that fails.
///
/// A `bootout` of a service that isn't loaded ([`NOT_LOADED`]) is no failure.
/// launchd reports `bootout` done while the old gateway still finishes its
/// answers, and refuses `bootstrap` until it has exited, so that one is
/// tried again for as long as the old gateway may take: `settle`.
pub(super) fn run_all(commands: &Commands, settle: Duration) -> Result<(), String> {
    for command in commands {
        let (program, args) = command.split_first().ok_or("an empty command")?;
        let verb = args.first().map(String::as_str);
        let run = || {
            let output = Command::new(program)
                .args(args)
                .output()
                .map_err(|e| e.to_string())?;
            let nothing_to_stop =
                verb == Some("bootout") && NOT_LOADED.contains(&output.status.code());
            if output.status.success() || nothing_to_stop {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
            }
        };
        let result = if verb == Some("bootstrap") {
            retry(run, settle, RETRY_EVERY)
        } else {
            run()
        };
        result.map_err(|why| format!("`{}` failed: {why}", command.join(" ")))?;
    }
    Ok(())
}

/// `attempt` until it succeeds or `settle` has passed; the last error then.
pub(super) fn retry(
    mut attempt: impl FnMut() -> Result<(), String>,
    settle: Duration,
    every: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + settle;
    loop {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(_) if Instant::now() < deadline => std::thread::sleep(every),
            Err(why) => return Err(why),
        }
    }
}

/// The user id, for launchd's `gui/<uid>` domain.
pub(super) fn uid() -> Result<String, String> {
    let output = Command::new("id")
        .arg("-u")
        .output()
        .map_err(|e| format!("cannot run id -u: {e}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Writes `text` to `path` through a temporary file, so a half-written
/// definition is never loaded. Only its owner can read it, since the address
/// of a proxy may have a password in it.
pub(super) fn write_atomically(path: &Path, text: &str) -> Result<(), String> {
    let temporary = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&temporary)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&temporary, path))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_the_service_waits_out_the_old_gateway_shutting_down() {
        let every = Duration::from_millis(1);
        let mut left = 3;
        let busy = || {
            left -= 1;
            if left > 0 {
                Err("Bootstrap failed: 5: Input/output error".to_owned())
            } else {
                Ok(())
            }
        };
        assert_eq!(retry(busy, Duration::from_secs(5), every), Ok(()));
        assert_eq!(left, 0, "kept trying until the old gateway had gone");
        let mut tries = 0;
        let never = || {
            tries += 1;
            Err("still busy".to_owned())
        };
        assert_eq!(
            retry(never, Duration::from_millis(5), every),
            Err("still busy".to_owned()),
            "a real failure still comes out"
        );
        assert!(tries > 1);
    }
}
