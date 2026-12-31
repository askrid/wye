//! `wye service` on macOS, with a stand-in for `launchctl`. The commands run
//! with nothing else on their `PATH`, so they can't reach the service of the
//! person who runs the tests.

use std::{os::unix::fs::PermissionsExt, path::PathBuf, process::Output};

use super::{
    cli::{Setup, err},
    harness::*,
};
use wye::cli::service::{Manager, Service};

/// The service in launchd's words.
const TARGET: &str = "gui/501/dev.wye.gateway";

/// An installed service whose gateway answers.
struct Installed {
    setup: Setup,
    _gateway: Harness,
}

/// How a `wye service` command went.
struct Ran {
    output: Output,
    /// What it asked of `launchctl`, a command per line.
    asked: String,
    /// Whether the service's definition is still there.
    definition: bool,
}

impl Installed {
    /// Installed by the program `program`.
    async fn new(program: PathBuf) -> Self {
        let gateway = Harness::passthrough(ok()).await;
        let setup = Setup::new();
        let config = setup.home.join(".wye/wye.toml");
        std::fs::write(
            &config,
            format!(
                "[server]\nlisten = \"{}\"\ndrain_delay = \"1s\"\nshutdown_grace = \"4s\"\n\
                 [[upstreams]]\nprovider = \"anthropic\"\nforward_caller_credential = true\n",
                gateway.gateway
            ),
        )
        .unwrap();
        let service = Service {
            program,
            config,
            usage_log: setup.home.join(".wye/usage.jsonl"),
            messages: setup.home.join(".wye/wye.log"),
            stop_secs: 10,
        };
        let file = Manager::Launchd.file(&setup.home);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, service.definition(Manager::Launchd).unwrap()).unwrap();
        let bin = setup.home.join("bin");
        std::fs::create_dir(&bin).unwrap();
        for (name, script) in [
            ("id", "echo 501"),
            (
                "launchctl",
                "echo \"$@\" >> \"$HOME/asked\"\n\
                 case $1 in\nkickstart) exit $KICKSTART;;\n\
                 bootout) echo \"Boot-out failed: $BOOTOUT\" >&2; exit $BOOTOUT;;\nesac",
            ),
        ] {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self {
            setup,
            _gateway: gateway,
        }
    }

    /// Runs `wye service <args>`, with `launchctl` ending `kickstart` and
    /// `bootout` in these exit statuses.
    async fn run(&self, args: &[&str], kickstart: u8, bootout: u8) -> Ran {
        let mut command = self.setup.wye(&[&["service"], args].concat());
        let home = &self.setup.home;
        command
            .env("PATH", home.join("bin"))
            .env("KICKSTART", kickstart.to_string())
            .env("BOOTOUT", bootout.to_string());
        let _ = std::fs::remove_file(home.join("asked"));
        // Off the runtime, which also serves the gateway.
        let output = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        Ran {
            output,
            asked: std::fs::read_to_string(home.join("asked"))
                .unwrap_or_default()
                .replace(home.to_str().unwrap(), "~"),
            definition: Manager::Launchd.file(home).exists(),
        }
    }
}

/// This program, as `wye service` finds its own path.
fn wye() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_wye"))
        .canonicalize()
        .unwrap()
}

/// launchd can't restart a service that `launchctl bootout` stopped: it has
/// to load it again.
#[tokio::test]
async fn restart_starts_a_stopped_service() {
    let installed = Installed::new(wye()).await;
    let restart = format!("kickstart -k {TARGET}\n");
    let load = format!(
        "bootout {TARGET}\nbootstrap gui/501 ~/Library/LaunchAgents/dev.wye.gateway.plist\n"
    );
    let running = installed.run(&["restart"], 0, 0).await;
    assert_eq!(running.asked, restart);
    let said = err(&running.output);
    assert!(running.output.status.success(), "{said}");
    assert!(said.contains("The gateway answers at "), "{said}");
    assert!(!said.contains("not this wye"), "{said}");

    let stopped = installed.run(&["restart"], 113, 3).await;
    assert_eq!(stopped.asked, format!("{restart}{load}"));
    let said = err(&stopped.output);
    assert!(stopped.output.status.success(), "{said}");
    assert!(said.contains("The gateway answers at "), "{said}");
}

/// A `wye serve` in a terminal, or any other program, may have the port.
#[tokio::test]
async fn install_needs_the_port() {
    let installed = Installed::new(wye()).await;
    std::fs::remove_file(Manager::Launchd.file(&installed.setup.home)).unwrap();
    let ran = installed.run(&["install", "--yes"], 0, 0).await;
    let said = err(&ran.output);
    assert_eq!(ran.output.status.code(), Some(1), "{said}");
    assert!(said.contains(": the port is in use"), "{said}");
    assert!(ran.asked.is_empty() && !ran.definition, "{said}");
}

/// An update that lands at another path leaves the old program running.
#[tokio::test]
async fn restart_names_the_program_it_keeps() {
    let installed = Installed::new("/elsewhere/wye".into()).await;
    let ran = installed.run(&["restart"], 0, 0).await;
    let said = err(&ran.output);
    assert!(
        said.starts_with("The service runs /elsewhere/wye, not this wye, "),
        "{said}"
    );
}

/// Only a service that isn't running can be removed without being stopped.
#[tokio::test]
async fn uninstall_keeps_a_service_it_cannot_stop() {
    let installed = Installed::new(wye()).await;
    let busy = installed.run(&["uninstall", "--yes"], 0, 5).await;
    let said = err(&busy.output);
    assert_eq!(busy.output.status.code(), Some(1), "{said}");
    assert!(
        said.contains(&format!(
            "launchctl bootout {TARGET} failed: Boot-out failed: 5"
        )),
        "{said}"
    );
    assert!(busy.definition);

    let stopped = installed.run(&["uninstall", "--yes"], 0, 3).await;
    let said = err(&stopped.output);
    assert!(stopped.output.status.success(), "{said}");
    assert!(!stopped.definition, "{said}");
}
