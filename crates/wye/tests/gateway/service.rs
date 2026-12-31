//! `wye start`, `wye status` and `wye stop`, with a stand-in for the service
//! manager of this system. It starts and stops a real gateway from the
//! definition that Wye writes, with no more variables than that names. The
//! commands run with nothing else on their `PATH`, so they can't reach the
//! service of the person who runs the tests.

use std::{io::Write, net::TcpListener, os::unix::fs::PermissionsExt, process::Output};

use super::{
    cli::{Running, Setup, err, out},
    harness::*,
};
use wye::cli::service::Manager;

/// launchd's part. It loads a service only when none is loaded, and says so
/// when there is none to stop.
const LAUNCHCTL: &str = r#"
stop() { read -r pid < "$HOME/pid"; kill "$pid"; /bin/rm "$HOME/pid"; }
case $1 in
bootout)
    [ "$REFUSE" ] && { echo "Boot-out failed: 5: Input/output error" >&2; exit 5; }
    [ -f "$HOME/pid" ] || { echo "Boot-out failed: 3: No such process" >&2; exit 3; }
    stop;;
bootstrap)
    [ -f "$HOME/pid" ] && { echo "Bootstrap failed: 5: Input/output error" >&2; exit 5; }
    program=$(/usr/bin/sed -n 's:^    <string>\(/.*\)</string>$:\1:p' "$3")
    set -- "$program" "$3" $(
        /usr/bin/sed -n 's:^    <key>\(.*\)</key><string>\(.*\)</string>$:\1=\2:p' "$3")
    log=$(/usr/bin/sed -n 's:.*<key>StandardErrorPath</key><string>\(.*\)</string>$:\1:p' "$2")
    shift 2
    /usr/bin/env -i HOME="$HOME" "$@" "$program" serve < /dev/null >> "$log" 2>&1 &
    echo $! > "$HOME/pid";;
esac
"#;

/// The same for systemd, which starts a service that runs already again.
const SYSTEMCTL: &str = r#"
stop() { read -r pid < "$HOME/pid"; kill "$pid"; /bin/rm "$HOME/pid"; }
unit="$HOME/.config/systemd/user/wye.service"
case $2 in
*)
    [ "$REFUSE" ] && { echo "Failed to connect to bus" >&2; exit 1; };;
esac
case $2 in
disable)
    [ -f "$HOME/pid" ] && stop
    exit 0;;
restart)
    [ -f "$HOME/pid" ] && stop
    program=$(/usr/bin/sed -n 's:^ExecStart=\(.*\) serve$:\1:p' "$unit")
    log=$(/usr/bin/sed -n 's:^StandardError=append\:::p' "$unit")
    set -- $(/usr/bin/sed -n 's:^Environment="\(.*\)"$:\1:p' "$unit")
    /usr/bin/env -i HOME="$HOME" "$@" "$program" serve < /dev/null >> "$log" 2>&1 &
    echo $! > "$HOME/pid";;
esac
"#;

/// Someone's machine, with a config whose address is free.
struct Machine {
    setup: Setup,
    url: String,
}

impl Machine {
    fn new() -> Self {
        let setup = Setup::new();
        let bin = setup.home.join("bin");
        std::fs::create_dir(&bin).unwrap();
        for (name, script) in [
            ("id", "echo 501"),
            ("launchctl", LAUNCHCTL),
            ("systemctl", SYSTEMCTL),
        ] {
            let path = bin.join(name);
            let asked = format!("echo {name} \"$@\" >> \"$HOME/asked\"");
            std::fs::write(&path, format!("#!/bin/sh\n{asked}\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let listen = free.local_addr().unwrap();
        let config = format!("[server]\nlisten = \"{listen}\"\n");
        std::fs::write(setup.home.join(".wye/wye.toml"), config).unwrap();
        Self {
            setup,
            url: format!("http://{listen}"),
        }
    }

    fn command(&self, args: &[&str]) -> std::process::Command {
        let mut command = self.setup.wye(args);
        command.env("PATH", self.setup.home.join("bin"));
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// What `wye <args>` says when it ends in the exit status `code`, with
    /// this machine's address as `<url>`. Messages come first.
    fn says(&self, args: &[&str], code: i32) -> String {
        let output = self.run(args);
        let (out, err) = (out(&output), err(&output));
        assert_eq!(output.status.code(), Some(code), "{args:?}: {err}{out}");
        format!("{err}{out}").replace(&self.url, "<url>")
    }

    /// The service's definition.
    fn definition(&self) -> std::path::PathBuf {
        Manager::here().unwrap().file(&self.setup.home)
    }

    /// What was asked of the service manager since the last time.
    fn asked(&self) -> Vec<String> {
        let asked = self.setup.home.join("asked");
        let lines = std::fs::read_to_string(&asked).unwrap_or_default();
        let _ = std::fs::remove_file(asked);
        lines
            .lines()
            .filter(|line| !line.starts_with("id "))
            .map(|line| line.replace(self.setup.home.to_str().unwrap(), "~"))
            .collect()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if let Ok(pid) = std::fs::read_to_string(self.setup.home.join("pid")) {
            // It may have ended by itself.
            let _ = std::process::Command::new("kill").arg(pid.trim()).output();
        }
    }
}

#[test]
fn a_gateway_is_started_shown_and_stopped() {
    let machine = Machine::new();
    let none = machine.says(&["status"], 3);
    assert!(
        none.starts_with(
            "Wye isn't running (<url>: nothing listens there). `wye start` starts it in the \
             background.\n"
        ),
        "{none}"
    );
    assert!(!none.contains("Service"), "{none}");

    let started = machine.says(&["start"], 0);
    assert!(
        started.starts_with("Wye runs at <url> now, and starts again whenever you log in.\n"),
        "{started}"
    );
    let service = machine
        .definition()
        .strip_prefix(&*machine.setup.home)
        .map(|file| format!("  Service    ~/{}\n", file.display()))
        .unwrap();
    let files = |text: &str| {
        for line in [
            "  Config     ~/.wye/wye.toml\n",
            "  Usage log  ~/.wye/usage.jsonl (0 bytes)\n",
            "  Messages   ~/.wye/wye.log (",
            &service,
        ] {
            assert!(text.contains(line), "{line}---\n{text}");
        }
    };
    files(&started);
    let first = machine.asked();
    assert_eq!(
        first,
        if cfg!(target_os = "macos") {
            vec![
                "launchctl bootout gui/501/dev.wye.gateway",
                "launchctl bootstrap gui/501 ~/Library/LaunchAgents/dev.wye.gateway.plist",
            ]
        } else {
            vec![
                "systemctl --user daemon-reload",
                "systemctl --user enable wye.service",
                "systemctl --user restart wye.service",
            ]
        }
    );

    let status = machine.says(&["status"], 0);
    let version = concat!("Wye ", env!("CARGO_PKG_VERSION"), " runs at <url>, for ");
    assert!(
        status.starts_with(version) && status.contains(" now.\n"),
        "{status}"
    );
    files(&status);
    assert!(!status.contains("has changed"), "{status}");

    // Nothing has changed, so nothing is done.
    assert_eq!(machine.says(&["start"], 0), "Wye runs at <url> already.\n");
    assert_eq!(machine.asked(), [""; 0]);

    // The gateway follows its config by itself. Only the service manager has
    // to know how long it may take to stop.
    let config = machine.setup.home.join(".wye/wye.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{text}max_concurrent_requests = 9\n")).unwrap();
    assert_eq!(machine.says(&["start"], 0), "Wye runs at <url> already.\n");
    std::fs::write(&config, format!("{text}shutdown_grace = \"1m\"\n")).unwrap();
    let status = machine.says(&["status"], 0);
    assert!(
        status.ends_with(
            "\nThe program has changed, or the address for Prometheus, or the proxy that your \
             shell names, or how long the gateway may take to stop. `wye start` restarts it.\n"
        ),
        "{status}"
    );
    let restarted = machine.says(&["start"], 0);
    assert!(
        restarted.starts_with(
            "Restarting the gateway. It waits up to 30s for answers in progress.\n\
             Wye runs at <url> now, "
        ),
        "{restarted}"
    );
    assert_eq!(machine.asked().len(), first.len());
    let definition = std::fs::read_to_string(machine.definition()).unwrap();
    assert!(definition.contains("65"), "1m and 5s: {definition}");
    // A config with a mistake is said now, while the gateway still runs.
    std::fs::write(&config, format!("{text}no_such_setting = 1\n")).unwrap();
    let status = machine.says(&["status"], 0);
    assert!(
        status.contains("\nThe gateway goes on with the config from before, since this one ")
            && status.contains("no_such_setting"),
        "{status}"
    );
    assert!(machine.says(&["start"], 1).contains("no_such_setting"));
    std::fs::write(&config, &text).unwrap();
    machine.asked();

    let stopped = machine.says(&["stop"], 0);
    assert_eq!(
        stopped,
        "Stopping the gateway. It waits up to 1m for answers in progress.\n\
         Wye is stopped, and won't start at login any more. Your config and logs are still in \
         ~/.wye.\n"
    );
    assert!(!machine.definition().exists());
    assert_eq!(
        machine.says(&["stop"], 0),
        "Wye doesn't run in the background, so there is nothing to stop.\n"
    );
    assert_eq!(machine.says(&["status"], 3), {
        let log = std::fs::metadata(machine.setup.home.join(".wye/wye.log")).unwrap();
        format!(
            "Wye isn't running (<url>: nothing listens there). `wye start` starts it in the \
             background.\n\n  \
             Config     ~/.wye/wye.toml\n  Usage log  ~/.wye/usage.jsonl (0 bytes)\n  \
             Messages   ~/.wye/wye.log ({} bytes)\n",
            log.len()
        )
    });
}

/// The gateway keeps the proxy of the shell that `wye start` ran in.
#[test]
fn a_gateway_in_the_background_goes_through_the_shells_proxy() {
    let machine = Machine::new();
    let behind = |command: &str| {
        let output = machine
            .command(&[command])
            .env("HTTPS_PROXY", "http://me:secret@127.0.0.1:9")
            .env("no_proxy", "a.example b.example")
            .output()
            .unwrap();
        out(&output)
    };
    let row = "  Proxy      http://127.0.0.1:9\n";
    let started = behind("start");
    assert!(started.contains(row), "{started}");
    let definition = std::fs::read_to_string(machine.definition()).unwrap();
    assert!(
        definition.contains("me:secret@") && definition.contains("a.example,b.example"),
        "{definition}"
    );
    let mode = std::fs::metadata(machine.definition()).unwrap();
    assert_eq!(mode.permissions().mode() & 0o777, 0o600);
    let status = behind("status");
    assert!(
        status.contains(row) && !status.contains("has changed"),
        "{status}"
    );

    let elsewhere = machine.says(&["status"], 0);
    assert!(
        elsewhere.contains(row) && elsewhere.contains("the proxy that your shell names"),
        "{elsewhere}"
    );
    let restarted = machine.says(&["start"], 0);
    assert!(!restarted.contains("Proxy"), "{restarted}");
}

/// A gateway that runs keeps its addresses, so another start is needed.
#[test]
fn prometheus_gets_its_address_with_the_next_start() {
    let machine = Machine::new();
    let config = machine.setup.home.join(".wye/wye.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = other.local_addr().unwrap();
    let telemetry = format!("{text}[telemetry]\nprometheus_listen = \"{address}\"\n");
    std::fs::write(&config, &telemetry).unwrap();
    let taken = machine.says(&["start"], 1);
    let why = format!("wye: cannot listen on {address}: the port is in use");
    assert!(taken.starts_with(&why), "{taken}");
    drop(other);

    let row = format!("  Metrics    http://{address}/metrics\n");
    std::fs::write(&config, &text).unwrap();
    machine.says(&["start"], 0);
    for (config_now, before, after) in [(&telemetry, false, true), (&text, true, false)] {
        std::fs::write(&config, config_now).unwrap();
        let status = machine.says(&["status"], 0);
        assert!(
            status.contains(&row) == before && status.contains("or the address for Prometheus"),
            "{status}"
        );
        assert_eq!(machine.says(&["start"], 0).contains(&row), after);
        let status = machine.says(&["status"], 0);
        assert!(
            status.contains(&row) == after && !status.contains("has changed"),
            "{status}"
        );
    }
}

/// A command that prints a key may ask its owner for a password.
#[test]
fn only_a_start_runs_the_command_that_prints_the_key() {
    let machine = Machine::new();
    let folder = machine.setup.home.join(".wye");
    let config = std::fs::read_to_string(folder.join("wye.toml")).unwrap();
    let save = |line: &str| {
        let entry = format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = {{ command = \"{line}\" }}\n"
        );
        std::fs::write(folder.join("wye.toml"), format!("{config}{entry}")).unwrap();
    };
    save("exit 7");
    let failed = machine.says(&["start"], 1);
    assert!(
        failed.contains("provider_key: the command failed (exit status: 7)"),
        "{failed}"
    );
    assert_eq!(machine.asked(), [""; 0]);

    save("echo ran >> runs; echo sk-test");
    let runs = || std::fs::read_to_string(folder.join("runs")).map(|runs| runs.lines().count());
    machine.says(&["start"], 0);
    assert_eq!(runs().unwrap(), 2, "before the start, and by the gateway");
    machine.says(&["status"], 0);
    assert_eq!(runs().unwrap(), 2);
}

/// A `wye serve` in a terminal, or any other program, may have the address.
#[test]
fn what_wye_did_not_start_is_left_alone() {
    let machine = Machine::new();
    let mut other = Running::spawn(machine.command(&["serve"]));
    other.stderr_line();
    assert_eq!(
        machine.says(&["start"], 1),
        "wye: a gateway runs at <url> already, but not in the background. Stop it first, where \
         you started it\n"
    );
    assert_eq!(
        machine.says(&["stop"], 1),
        "wye: `wye start` didn't start the gateway at <url>. Stop it where you started it\n"
    );
    assert!(
        machine
            .says(&["status"], 0)
            .starts_with("Wye runs at <url>.\n"),
        "since when isn't known"
    );
    drop(other);

    // A development server has the address.
    let other = TcpListener::bind(machine.url.trim_start_matches("http://")).unwrap();
    std::thread::spawn(move || {
        for stream in other.incoming() {
            let page = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nhi";
            let _ = stream.unwrap().write_all(page);
        }
    });
    let taken = machine.says(&["start"], 1);
    assert!(taken.contains(": the port is in use"), "{taken}");
    assert!(!machine.definition().exists());

    // Someone's own definition stays as it is.
    std::fs::create_dir_all(machine.definition().parent().unwrap()).unwrap();
    std::fs::write(machine.definition(), "ExecStart=/opt/wye serve\n").unwrap();
    for command in ["start", "stop"] {
        let refused = machine.says(&[command], 1);
        assert!(refused.starts_with("wye: Wye didn't write ~/"), "{refused}");
    }
    assert_eq!(machine.asked(), [""; 0]);
}

/// A refused start leaves nothing behind that would start at the next login.
/// A refused stop leaves the definition, which says what still runs.
#[test]
fn what_the_service_manager_refuses_is_not_half_done() {
    let machine = Machine::new();
    let refused = machine
        .command(&["start"])
        .env("REFUSE", "1")
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1), "{}", err(&refused));
    assert!(
        err(&refused).contains(" failed: ") && err(&refused).contains("\n`wye serve` runs "),
        "{}",
        err(&refused)
    );
    assert!(!machine.definition().exists());

    machine.says(&["start"], 0);
    let refused = machine
        .command(&["stop"])
        .env("REFUSE", "1")
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1), "{}", err(&refused));
    assert!(err(&refused).contains(" failed: "), "{}", err(&refused));
    assert!(machine.definition().exists());
}

/// The checks before a start can't see everything.
#[test]
fn a_gateway_that_does_not_come_up_says_why() {
    let machine = Machine::new();
    std::fs::create_dir(machine.setup.home.join(".wye/usage.jsonl")).unwrap();
    let why = machine.says(&["start"], 1);
    assert!(
        why.starts_with(
            "wye: the gateway doesn't answer at <url> yet. The last line of ~/.wye/wye.log is: 20"
        ) && why.contains("Z wye: cannot open the usage log ~/.wye/usage.jsonl: "),
        "{why}"
    );
    let status = machine.says(&["status"], 3);
    assert!(
        status.starts_with(
            "Wye was started, but doesn't answer (<url>: nothing listens there). `wye start` \
             starts it again.\n\
             Its last message:\n  20"
        ),
        "{status}"
    );
}

/// `wye status` asks the gateway that `$WYE_URL` names, if it's set. One that
/// answers with a page is another program, as many development servers have a
/// page for every path. An agent would send its login there.
#[tokio::test]
async fn a_gateway_is_one_that_answers_like_wye() {
    let h = Harness::provider_key(ok()).await;
    let page =
        |_: http::Request<hyper::body::Incoming>| async { full(StatusCode::OK, "<!doctype html>") };
    let site = wye_testkit::spawn_upstream(page, None, None).await;
    for (url, program, code, expected) in [
        (format!("http://{}", h.gateway), "status", 0, "answers."),
        (format!("http://{}/", h.gateway), "status", 0, "answers."),
        (format!("http://{}/no", h.gateway), "status", 3, "404"),
        (
            format!("http://{site}"),
            "status",
            3,
            "another program answers there",
        ),
        (
            format!("http://{site}"),
            "run",
            1,
            "another program answers there",
        ),
        // Nothing listens on this port.
        (
            "http://127.0.0.1:9".into(),
            "status",
            3,
            "http://127.0.0.1:9: nothing listens there",
        ),
        ("ftp://127.0.0.1".into(), "status", 3, "http:// or https://"),
    ] {
        let setup = Setup::new();
        let mut command = setup.wye(&[program]);
        if program == "run" {
            command.arg("true");
        }
        command.env("WYE_URL", &url);
        // Off the runtime, which also serves the gateway.
        let output = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        let said = format!("{}{}", out(&output), err(&output));
        assert_eq!(output.status.code(), Some(code), "{url}: {said}");
        assert!(said.contains(expected), "{url}: {said}");
    }
}
