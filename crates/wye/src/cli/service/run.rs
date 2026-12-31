//! Running the service manager's commands and waiting on their effects.

use std::{path::Path, time::Duration};

use super::{Commands, shell};
use crate::cli::{current_thread, probe::Checker};

/// How often `install` asks launchd to load the service while the old gateway
/// finishes its requests.
const RETRY_EVERY: Duration = Duration::from_millis(500);
/// `launchctl bootout`'s exit statuses when there is nothing to stop: the
/// service isn't loaded, or its user has no session (macOS 26).
const NOT_LOADED: [Option<i32>; 2] = [Some(3), Some(112)];

/// Runs each command, printing it first, to stderr with the other messages.
/// A `bootout` of a service that is not loaded ([`NOT_LOADED`]) is not an
/// error. launchd reports `bootout` done while the old gateway still finishes
/// its requests, and refuses `bootstrap` until it has exited, so that one is
/// retried for as long as the old gateway may take: `settle`.
pub(super) fn run_all(
    commands: &Commands,
    show: &dyn Fn(&Path) -> String,
    settle: Duration,
) -> Result<(), String> {
    for command in commands {
        eprintln!("  $ {}", shell(command, show));
        let (program, args) = command.split_first().ok_or("an empty command")?;
        let verb = args.first().map(String::as_str);
        let run = || {
            let output = std::process::Command::new(program)
                .args(args)
                .output()
                .map_err(|e| format!("cannot run {program}: {e}"))?;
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
        result.map_err(|why| format!("{} failed: {why}", shell(command, show)))?;
    }
    Ok(())
}

/// `attempt` until it succeeds or `settle` has passed; the last error then.
pub(super) fn retry(
    mut attempt: impl FnMut() -> Result<(), String>,
    settle: Duration,
    every: Duration,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + settle;
    loop {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(every),
            Err(why) => return Err(why),
        }
    }
}

/// Waits up to `wait` for the gateway to answer, and says so; when it does
/// not, the end of the message log `messages` may say why.
pub(super) fn wait_for(
    url: &str,
    messages: &Path,
    show: &dyn Fn(&Path) -> String,
    wait: Duration,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + wait;
    let answered = current_thread()
        .map_err(|e| e.to_string())?
        .block_on(async {
            let checker = Checker::new(&[])?;
            while std::time::Instant::now() < deadline {
                if checker.probe(url).await.is_ok() {
                    return Ok(true);
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Ok::<_, String>(false)
        })?;
    if !answered {
        return Err(format!(
            "nothing answers at {url} yet; the end of {} may say why",
            show(messages)
        ));
    }
    eprintln!("The gateway answers at {url}.");
    Ok(())
}

/// The user id, for launchd's `gui/<uid>` domain.
pub(super) fn uid() -> Result<String, String> {
    let output = std::process::Command::new("id")
        .arg("-u")
        .output()
        .map_err(|e| format!("cannot run id -u: {e}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Writes `text` to `path` through a temporary file, so a half-written
/// definition is never loaded.
pub(super) fn write_atomically(path: &Path, text: &str) -> Result<(), String> {
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, text)
        .and_then(|()| std::fs::rename(&temporary, path))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}
