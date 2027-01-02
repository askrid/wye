//! The binary: `wye run`, help and exit codes, the commands that need no
//! argument, and `serve`'s two output streams.

use std::{
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
};

use wye_testkit::TempDir;

use super::harness::*;

/// How long a `wye` process may stay silent when a test waits for its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(30);

/// What `wye serve` says after the first signal, with the default grace.
#[cfg(unix)]
const STOPPING: &str =
    "wye: stopping; open requests have 30s to finish (a second Ctrl-C ends them now)";

/// `wye`, without the caller's gateway, token, proxy and config of 0.2.
pub(super) fn wye() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wye"));
    for name in [
        "WYE_URL",
        "WYE_TOKEN",
        "WYE_CONFIG",
        "HTTPS_PROXY",
        "https_proxy",
    ] {
        command.env_remove(name);
    }
    command
}

/// A running `wye`, stopped however the test ends.
pub(super) struct Running(Child);

impl Running {
    /// Starts `command` with its output piped.
    pub(super) fn spawn(mut command: Command) -> Self {
        let child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self(child)
    }

    /// The first line on stderr; a process that writes none fails the test.
    pub(super) fn stderr_line(&mut self) -> String {
        self.stderr_lines().next().unwrap()
    }

    /// The gateway's messages on stderr, as they come. Each has the time in
    /// front, which is left out here.
    pub(super) fn stderr_lines(&mut self) -> impl Iterator<Item = String> + use<> {
        lines(self.0.stderr.take().unwrap()).map(|line| {
            let (time, message) = line.split_once(' ').unwrap();
            assert!(time.len() == 20 && time.ends_with('Z'), "{line}");
            message.to_owned()
        })
    }

    /// The first line on stdout; a process that writes none fails the test.
    fn stdout_line(&mut self) -> String {
        lines(self.0.stdout.take().unwrap()).next().unwrap()
    }

    /// Asks the process to stop, as a service manager does.
    #[cfg(unix)]
    fn terminate(&self) {
        let pid = self.0.id().to_string();
        assert!(Command::new("kill").arg(pid).status().unwrap().success());
    }

    /// The first line `wye serve` writes on stderr, and the address it says
    /// it listens on.
    pub(super) fn listening(&mut self) -> (String, SocketAddr) {
        let message = self.stderr_line();
        let addr = listens_on(&message);
        (message, addr)
    }
}

/// The address in the first line of a gateway's messages.
pub(super) fn listens_on(message: &str) -> SocketAddr {
    message
        .split_once("wye: listening on ")
        .and_then(|(_, rest)| rest.split_once("://"))
        .and_then(|(_, rest)| rest.split(' ').next())
        .unwrap_or_else(|| panic!("{message}"))
        .parse()
        .unwrap()
}

/// `wye serve` with `args`, from a passthrough config in `dir` for the
/// upstream at `upstream`.
fn serve(dir: &Path, upstream: SocketAddr, args: &[&str]) -> Running {
    serve_by(wye(), dir, upstream, "", args)
}

/// The same started by `command`, which is `wye` or runs it, with more
/// `sections` in the config. `dir` is its home, where the usage log goes.
pub(super) fn serve_by(
    mut command: Command,
    dir: &Path,
    upstream: SocketAddr,
    sections: &str,
    args: &[&str],
) -> Running {
    let config = dir.join("wye.toml");
    std::fs::write(
        &config,
        format!(
            "[server]\nlisten = \"127.0.0.1:0\"\n\
             [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://{upstream}\"\nprovider_key = \"caller\"\n\
             {sections}"
        ),
    )
    .unwrap();
    command.arg("serve").args(args).env("WYE_HOME", dir);
    Running::spawn(command)
}

/// A connection to the gateway at `addr` that has sent a small Messages
/// request and asked to close after the answer.
pub(super) fn post(addr: SocketAddr) -> std::net::TcpStream {
    let mut request = std::net::TcpStream::connect(addr).unwrap();
    std::io::Write::write_all(
        &mut request,
        b"POST /v1/messages HTTP/1.1\r\nhost: localhost\r\nx-api-key: k\r\n\
          content-length: 2\r\nconnection: close\r\n\r\n{}",
    )
    .unwrap();
    request
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The lines of `pipe`, each within [`OUTPUT_WAIT`]. A thread that ends with
/// the writer reads them all, so a write neither blocks nor fails, however
/// many lines the test asks for.
fn lines(pipe: impl Read + Send + 'static) -> impl Iterator<Item = String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    std::iter::from_fn(move || match rx.recv_timeout(OUTPUT_WAIT) {
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("the process wrote nothing"),
        line => line.ok(),
    })
}

/// A directory with a user's home and a repository in it.
pub(super) struct Setup {
    pub(super) home: TempDir,
    pub(super) repo: PathBuf,
}

impl Setup {
    pub(super) fn new() -> Self {
        let home = TempDir::new("home");
        let repo = home.join("repo");
        std::fs::create_dir_all(home.join(".wye")).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(
            repo.join("wye.toml"),
            "[server]\nlisten = \"127.0.0.1:0\"\n\
             [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nprovider_key = { env = \"WYE_TEST_UNSET\" }\n",
        )
        .unwrap();
        Self { home, repo }
    }

    /// With the user's own config, which needs no key.
    pub(super) fn with_subscription() -> Self {
        let setup = Self::new();
        std::fs::write(
            setup.home.join(".wye/wye.toml"),
            "[server]\nlisten = \"127.0.0.1:0\"\n\
             [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nprovider_key = \"caller\"\n",
        )
        .unwrap();
        setup
    }

    /// `wye`, run from the repository.
    pub(super) fn wye(&self, args: &[&str]) -> Command {
        let mut command = wye();
        command
            .args(args)
            .current_dir(&self.repo)
            .env("HOME", &*self.home)
            .env_remove("WYE_HOME")
            .env_remove("WYE_TEST_UNSET");
        command
    }

    pub(super) fn run(&self, args: &[&str]) -> Output {
        self.wye(args).output().unwrap()
    }
}

pub(super) fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub(super) fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A program at `path` that stands in for another.
#[cfg(unix)]
fn stand_in(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn wye_run_becomes_the_program() {
    let h = Harness::keyed(ok(), &auth_section("")).await;
    let token = token("alice");
    let dir = TempDir::new("claude");
    // A stand-in for claude that records what it was given and exits 3.
    let fake = dir.join("claude");
    let seen = dir.join("seen");
    // Its first two arguments are the settings, which have a test of their own.
    stand_in(
        &fake,
        &format!(
            "shift 2\nprintf '%s|%s|%s|%s\\n' \"$ANTHROPIC_BASE_URL\" \"$ANTHROPIC_AUTH_TOKEN\" \"${{ANTHROPIC_API_KEY-unset}}\" \"$*\" > {}\nexit 3",
            seen.display()
        ),
    );

    let gateway = format!("http://{}", h.gateway);
    // Run the binary off the runtime, which also serves the gateway, in a
    // home of its own: what it advises depends on whether a config exists.
    let home = dir.join("home");
    let run = |args: &[&str], url: &str, token: Option<&str>| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let home = home.clone();
        let url = (!url.is_empty()).then(|| ("WYE_URL", url.to_owned()));
        let token = token.map(|token| ("WYE_TOKEN", token.to_owned()));
        tokio::task::spawn_blocking(move || {
            wye()
                .arg("run")
                .args(args)
                .current_dir(home.parent().unwrap())
                .env("HOME", &home)
                .env_remove("WYE_HOME")
                .env("ANTHROPIC_API_KEY", "sk-should-be-removed")
                .env_remove("CLAUDE_CODE_GATEWAY_HINT_HEADERS")
                .env_remove("CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING")
                .envs(url)
                .envs(token)
                .output()
                .unwrap()
        })
    };
    let fake = fake.to_str().unwrap();
    let output = run(&[fake, "-p", "fix tests"], &gateway, Some(&token))
        .await
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(3),
        "claude's exit code passes through"
    );
    assert_eq!(
        std::fs::read_to_string(&seen).unwrap(),
        format!("{gateway}|{token}|unset|-p fix tests\n")
    );

    // Any program can be started, and one that Wye doesn't know may go past
    // it, so a line on stderr says how it gets the address.
    let print = "echo $ANTHROPIC_BASE_URL $OPENAI_BASE_URL";
    let output = run(&["sh", "-c", print], &gateway, None).await.unwrap();
    assert_eq!(out(&output), format!("{gateway} {gateway}/v1\n"));
    let line = err(&output);
    assert!(
        line.starts_with("wye: sh gets the address in ANTHROPIC_BASE_URL and OPENAI_BASE_URL"),
        "{line}"
    );
    let output = run(&["no-such-agent"], &gateway, None).await.unwrap();
    assert_eq!(output.status.code(), Some(1));
    let line = err(&output);
    assert!(line.contains("wye: cannot run no-such-agent: "), "{line}");

    // Claude isn't started for a gateway that would refuse it, or that
    // doesn't answer.
    std::fs::remove_file(&seen).unwrap();
    let output = run(&[fake], &gateway, Some("wye_old")).await.unwrap();
    assert_eq!(output.status.code(), Some(1));
    let line = err(&output);
    assert!(
        line.contains("doesn't accept the token in $WYE_TOKEN"),
        "{line}"
    );
    let output = run(&[fake], "http://127.0.0.1:9", None).await.unwrap();
    assert_eq!(output.status.code(), Some(1));
    let line = err(&output);
    assert!(
        line.starts_with(
            "wye: the gateway that $WYE_URL names doesn't answer (http://127.0.0.1:9: "
        ),
        "{line}"
    );
    assert!(!seen.exists());

    // Without `[auth]` any token will do, and the provider isn't asked.
    let refuses = || full(StatusCode::UNAUTHORIZED, "");
    let open = Harness::keyed(answering(refuses), "provider = \"openai\"").await;
    let gateway = format!("http://{}", open.gateway);
    let output = run(&["true"], &gateway, Some("wye_old")).await.unwrap();
    assert!(output.status.success(), "{}", err(&output));
    assert_eq!(open.upstream_hits.load(Ordering::Relaxed), 0);
}

/// Claude Code has a login, a key or a cloud provider's credentials from places
/// that Wye doesn't know, so it's asked. Without any, it wouldn't start.
#[cfg(unix)]
#[tokio::test]
async fn claude_code_says_how_it_would_sign_in() {
    let h = Harness::provider_key(ok()).await;
    let with = |key: &str| {
        let setup = Setup::new();
        let config = format!(
            "[server]\nlisten = \"{}\"\n[[upstreams]]\nprovider = \"anthropic\"\n\
             provider_key = {key}\n",
            h.gateway
        );
        std::fs::write(setup.home.join(".wye/wye.toml"), config).unwrap();
        let claude = "case \"$*\" in *' auth status') printf '%s' \"$STATUS\";; \
                      *) echo \"started: ${ANTHROPIC_AUTH_TOKEN-its own}\" \"$@\";; esac";
        stand_in(&setup.repo.join("claude"), claude);
        setup
    };
    let holds = with("{ env = \"KEY\" }");
    let passes_on = with("\"caller\"");
    let status = |method: &str| format!("{{\"loggedIn\":true,\"authMethod\":\"{method}\"}}");
    let past = "Claude Code is set up to use a cloud provider";
    for (setup, status, code, expected) in [
        (&holds, status("none"), 0, "started: wye-loopback"),
        (&holds, status("claude.ai"), 0, "started: its own"),
        // What a company decides for its machines can't be turned off.
        (&holds, status("third_party"), 1, past),
        // Another version may not know the question.
        (&holds, "Hello!".to_owned(), 0, "started: its own"),
        // Claude Code then asks for a login, which the gateway passes on.
        (&passes_on, status("none"), 0, "started: its own"),
        (&passes_on, status("third_party"), 1, past),
    ] {
        let mut command = setup.wye(&["run", "./claude", "-p", "hi"]);
        command
            .env("STATUS", &status)
            .env_remove("ANTHROPIC_AUTH_TOKEN");
        // Off the runtime, which also serves the gateway.
        let output = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        let said = format!("{}{}", out(&output), err(&output));
        assert_eq!(output.status.code(), Some(code), "{status}: {said}");
        assert!(said.contains(expected), "{status}: {said}");
        // Background sessions have only the settings.
        let in_settings = said.contains(r#""ANTHROPIC_AUTH_TOKEN":"wye-loopback""#);
        assert_eq!(in_settings, expected.contains("wye-loopback"), "{said}");
    }
}

/// For a pipe, or a container's log. Messages stay out of the data.
#[tokio::test]
async fn the_usage_log_can_be_stdout() {
    let (upstream, _) = spawn_counted(ok()).await;
    let dir = TempDir::new("streams");
    let mut running = serve(&dir, upstream, &["--usage-log", "-"]);
    // Off the runtime, which also serves the upstream.
    let (message, record) = tokio::task::spawn_blocking(move || {
        let (message, addr) = running.listening();
        let _request = post(addr);
        (message, running.stdout_line())
    })
    .await
    .unwrap();
    assert!(message.ends_with(", usage log stdout)"), "{message}");
    let record: serde_json::Value = serde_json::from_str(&record).unwrap();
    assert_eq!(record["event"], "request");
    assert_eq!(record["endpoint"], "/v1/messages");
    assert!(!dir.join("usage.jsonl").exists());
}

/// Where `wye report` looks for it, readable only by its owner.
#[tokio::test]
async fn serve_keeps_the_usage_log_in_the_home() {
    let (upstream, _) = spawn_counted(ok()).await;
    let dir = TempDir::new("usage-log");
    let log = dir.join("usage.jsonl");
    let mut running = serve(&dir, upstream, &[]);
    let file = log.clone();
    let (message, record, stdout) = tokio::task::spawn_blocking(move || {
        let (message, addr) = running.listening();
        let mut request = post(addr);
        let _ = std::io::copy(&mut request, &mut std::io::sink());
        // The writer task writes the record shortly after the response.
        let deadline = std::time::Instant::now() + OUTPUT_WAIT;
        let record = loop {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            if text.ends_with('\n') {
                break text;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no record in {file:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let _ = running.0.kill();
        let _ = running.0.wait();
        let mut stdout = String::new();
        running
            .0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        (message, record, stdout)
    })
    .await
    .unwrap();
    let about = format!(
        "(version {}, config {}, usage log {})",
        env!("CARGO_PKG_VERSION"),
        dir.join("wye.toml").display(),
        log.display()
    );
    assert!(message.ends_with(&about), "{message}");
    let record: serde_json::Value = serde_json::from_str(&record).unwrap();
    assert_eq!(record["event"], "request");
    assert_eq!(record["v"], 3);
    assert_eq!(stdout, "", "records go to the file only");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&log).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    }
}

/// A full disk costs the records of that time, and the gateway counts them. A
/// limit on the size of its files stands in for the disk. Its messages can't
/// be written either, which mustn't stop the log.
#[cfg(unix)]
#[tokio::test]
async fn a_full_disk_costs_the_records_of_that_time_only() {
    let (upstream, _) = spawn_counted(ok()).await;
    let dir = TempDir::new("full-disk");
    let log = dir.join("usage.jsonl");
    // One block, of 512 or 1,024 bytes, holds a record or three.
    let mut limited = Command::new("sh");
    limited.args([
        "-c",
        "trap '' XFSZ; ulimit -f 1; exec \"$0\" \"$@\"",
        env!("CARGO_BIN_EXE_wye"),
    ]);
    let mut running = serve_by(
        limited,
        &dir,
        upstream,
        "",
        &["--usage-log", log.to_str().unwrap()],
    );
    let last = tokio::task::spawn_blocking(move || {
        let mut stderr = BufReader::new(running.0.stderr.take().unwrap());
        let mut message = String::new();
        stderr.read_line(&mut message).unwrap();
        drop(stderr);
        let addr = listens_on(&message);
        let request = || std::io::copy(&mut post(addr), &mut std::io::sink()).unwrap();
        let deadline = std::time::Instant::now() + OUTPUT_WAIT;
        let wait = || {
            assert!(std::time::Instant::now() < deadline, "{message}");
            std::thread::sleep(Duration::from_millis(10));
            std::fs::read_to_string(&log).unwrap()
        };
        // The line that no longer fits is cut short.
        while wait().is_empty() || wait().ends_with('\n') {
            request();
        }
        std::fs::File::create(&log).unwrap();
        request();
        while !wait().ends_with('\n') {}
        running.terminate();
        assert!(running.0.wait().unwrap().success());
        wait()
    })
    .await
    .unwrap();
    let lines: Vec<serde_json::Value> = last
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let [record, lost] = lines.as_slice() else {
        panic!("{last}");
    };
    assert_eq!(record["event"], "request");
    assert_eq!(lost["event"], "usage_log_dropped");
    assert!(lost["records"].as_u64().unwrap() >= 1, "{lost}");
}

/// A collector that doesn't take the records is named with the reason, once
/// for each signal.
#[cfg(unix)]
#[tokio::test]
async fn a_failing_export_says_why_once() {
    let (upstream, _) = spawn_counted(ok()).await;
    let refuse =
        |_: http::Request<hyper::body::Incoming>| async { full(StatusCode::UNAUTHORIZED, "{}") };
    let collector = wye_testkit::spawn_upstream(refuse, None, None).await;
    let dir = TempDir::new("collector");
    let telemetry = format!("[telemetry]\notlp_endpoint = \"http://{collector}\"\n");
    let mut running = serve_by(wye(), &dir, upstream, &telemetry, &[]);
    let said = tokio::task::spawn_blocking(move || {
        let mut said = running.stderr_lines();
        let addr = listens_on(&said.next().unwrap());
        let request = || std::io::copy(&mut post(addr), &mut std::io::sink()).unwrap();
        request();
        let first: Vec<_> = said.by_ref().take(2).collect();
        // Refused too, when the gateway stops.
        request();
        running.terminate();
        [first, said.collect()].concat()
    });
    let refused = |signal| {
        format!(
            "wye: cannot export to http://{collector}/v1/{signal}: it answered 401 Unauthorized"
        )
    };
    assert_eq!(
        said.await.unwrap(),
        [
            refused("logs"),
            refused("traces"),
            STOPPING.into(),
            refused("metrics"),
            "wye: stopped".into()
        ]
    );
}

/// Records, exports and messages have no word of what was asked or answered,
/// and no key, with everything on that reads a request's body.
#[cfg(unix)]
#[tokio::test]
async fn prompts_answers_and_keys_are_written_nowhere() {
    const ANSWER: &str = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-x\",\"usage\":{\"input_tokens\":4321}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"tool_use\",\"name\":\"Bash\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"SECRET\"}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    const PROMPT: &str = r#"{"model":"claude-x","temperature":1,"system":"SECRET","tools":[{"name":"Bash","description":"SECRET"}],"messages":[{"role":"user","content":"SECRET"}]}"#;
    let provider: Handler = Arc::new(|seen| {
        Box::pin(async move {
            // The second request is refused with its own words.
            match seen.uri.query() {
                None => sse(full(StatusCode::OK, ANSWER)),
                Some(_) => full(StatusCode::BAD_REQUEST, r#"{"error":"SECRET"}"#),
            }
        })
    });
    let (upstream, _) = spawn_counted(provider).await;
    let (collect, mut exported) = recording(|seen| seen.body);
    let (collector, _) = spawn_counted(collect).await;
    let dir = TempDir::new("private");
    let sections = format!(
        "[telemetry]\notlp_endpoint = \"http://{collector}\"\n\
         [upgrade_check]\ntargets = [\"claude-sonnet-5-5\"]\n"
    );
    let mut running = serve_by(wye(), &dir, upstream, &sections, &[]);
    let written = tokio::task::spawn_blocking(move || {
        let mut said = running.stderr_lines();
        let first = said.next().unwrap();
        let addr = listens_on(&first);
        for path in ["/v1/messages", "/v1/messages?user=SECRET"] {
            let head = format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nx-api-key: SECRET\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n",
                PROMPT.len()
            );
            let mut stream = std::net::TcpStream::connect(addr).unwrap();
            std::io::Write::write_all(&mut stream, (head + PROMPT).as_bytes()).unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            assert!(answer.contains("SECRET"), "{answer}");
        }
        running.terminate();
        let records = lines(running.0.stdout.take().unwrap());
        [first].into_iter().chain(said).chain(records).collect()
    });
    let mut written: Vec<String> = written.await.unwrap();
    while let Ok(body) = exported.try_recv() {
        written.push(String::from_utf8(body.to_vec()).unwrap());
    }
    let named = |what: &str| written.iter().filter(|text| text.contains(what)).count();
    assert!(
        named("4321") >= 3,
        "a record, a log and a metric: {written:?}"
    );
    assert!(named("upgrade_issues") >= 2, "{written:?}");
    assert_eq!(named("SECRET"), 0, "{written:?}");
}

/// A collector that takes a connection and never answers costs two seconds at
/// the end. The records it didn't take are counted, and it is a clean stop.
#[cfg(unix)]
#[tokio::test]
async fn a_hanging_collector_doesnt_spoil_a_clean_stop() {
    let (upstream, _) = spawn_counted(ok()).await;
    let hang = |_: http::Request<hyper::body::Incoming>| async {
        std::future::pending::<()>().await;
        full(StatusCode::OK, "{}")
    };
    let collector = wye_testkit::spawn_upstream(hang, None, None).await;
    let dir = TempDir::new("hanging-collector");
    let telemetry = format!("[telemetry]\notlp_endpoint = \"http://{collector}\"\n");
    let to_stdout = ["--usage-log", "-"];
    let mut running = serve_by(wye(), &dir, upstream, &telemetry, &to_stdout);
    let (said, log) = tokio::task::spawn_blocking(move || {
        let mut said = running.stderr_lines();
        let addr = listens_on(&said.next().unwrap());
        std::io::copy(&mut post(addr), &mut std::io::sink()).unwrap();
        running.terminate();
        let log = lines(running.0.stdout.take().unwrap()).last().unwrap();
        (said.collect::<Vec<_>>(), log)
    })
    .await
    .unwrap();
    assert_eq!(said, [STOPPING, "wye: stopped"]);
    // Its log record and its span.
    assert_eq!(log, r#"{"event":"otlp_dropped","v":3,"records":2}"#);
}

/// The first signal lets an open request finish, for up to half a minute. The
/// second ends it.
#[cfg(unix)]
#[tokio::test]
async fn a_second_signal_stops_at_once() {
    let hang: Handler = Arc::new(|_| Box::pin(std::future::pending()));
    let (upstream, hits) = spawn_counted(hang).await;
    let dir = TempDir::new("second-signal");
    let mut running = serve(&dir, upstream, &[]);
    let said = tokio::task::spawn_blocking(move || {
        let mut said = running.stderr_lines();
        let _open = post(listens_on(&said.next().unwrap()));
        while hits.load(Ordering::Relaxed) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        running.terminate();
        assert_eq!(said.next().unwrap(), STOPPING);
        let asked = std::time::Instant::now();
        running.terminate();
        let rest: Vec<_> = said.collect();
        assert!(asked.elapsed() < OUTPUT_WAIT / 3, "{:?}", asked.elapsed());
        assert!(running.0.wait().unwrap().success());
        rest
    });
    assert_eq!(said.await.unwrap(), ["wye: stopped"]);
}

/// The policy tests of the team and app examples pass against their configs,
/// on a machine without their keys.
#[test]
fn example_policy_tests_pass() {
    for (example, tests) in [("team", 5), ("app", 7)] {
        let config = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(example)
            .join("wye.toml");
        let mut check = wye();
        check.args(["check", "--offline", "-c"]).arg(config);
        let checked = check.output().unwrap();
        let report = out(&checked);
        assert!(checked.status.success(), "{report}{}", err(&checked));
        assert_eq!(
            report.matches("ok    policy test ").count(),
            tests,
            "{report}"
        );
    }
}

#[test]
fn the_cli_answers_help_and_version_and_names_an_unknown_command() {
    let run = |args: &[&str]| wye().args(args).output().unwrap();
    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("\n  serve        Run the gateway"));
    let version = run(&["--version"]);
    assert_eq!(
        String::from_utf8_lossy(&version.stdout),
        format!("wye {}\n", env!("CARGO_PKG_VERSION"))
    );
    let typo = run(&["srve"]);
    assert_eq!(typo.status.code(), Some(2), "wrong usage");
    assert_eq!(
        String::from_utf8_lossy(&typo.stderr),
        "wye: unknown command `srve`; did you mean `serve`?\n"
    );
    // A known command with wrong arguments gets its own usage.
    let wrong = run(&["serve", "--confg", "x"]);
    assert_eq!(wrong.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&wrong.stderr),
        "wye: unknown option --confg\nusage: wye serve [options]\nmore: wye serve --help\n"
    );
}

/// Exit status: 1 for a check that found problems, 3 for a result a script
/// should act on, 2 for wrong usage. `check` says all that it finds.
#[test]
fn checks_exit_1_on_problems_and_3_on_what_to_act_on() {
    let dir = TempDir::new("exit");
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    };
    // Nothing listens on port 1: `check` stays on this machine.
    let loopback = write(
        "loopback.toml",
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nprovider_key = \"caller\"\n",
    );
    let keyed = write(
        "keyed.toml",
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nprovider_key = { env = \"WYE_TEST_UNSET\" }\n",
    );
    let request = write("request.json", r#"{"messages":[]}"#);
    let run = |args: &[&str]| {
        let output = wye().args(args).env_remove("WYE_TEST_UNSET").output();
        let output = output.unwrap();
        (output.status.code(), out(&output) + &err(&output))
    };
    let status = |args: &[&str]| run(args).0;
    // A provider key where callers brought their own widens access.
    let since = |old: &str, new: &str| run(&["check", "--offline", "-c", new, "--against", old]);
    let (code, report) = since(&loopback, &keyed);
    assert_eq!(code, Some(3), "{report}");
    assert!(
        report.contains(&format!(
            "1 check passed\n\nSince {loopback}:\nwidens: the Anthropic API: "
        )),
        "{report}"
    );
    assert_eq!(since(&keyed, &loopback).0, Some(0));
    let (code, report) = since("gone.toml", &keyed);
    assert_eq!(code, Some(1));
    assert!(report.contains("FAIL  cannot read gone.toml: "), "{report}");
    // explain: a path no route serves is a refusal; the key is not read.
    let explain =
        |path: &str| status(&["explain", "--config", &keyed, "--endpoint", path, &request]);
    assert_eq!(explain("/v1/messages"), Some(0));
    assert_eq!(explain("/v1/unknown"), Some(3));
    // Neither runs a command that would print the key.
    let command = write(
        "command.toml",
        "[[upstreams]]\nprovider = \"anthropic\"\n\
         provider_key = { command = \"touch ran; echo sk\" }\n",
    );
    assert_eq!(status(&["check", "--offline", "-c", &command]), Some(0));
    let (_, explained) = run(&["explain", "-c", &command, &request]);
    assert!(
        explained.contains("credential: the key from a command"),
        "{explained}"
    );
    assert!(!dir.join("ran").exists());
    // A key that isn't set, and nothing at the provider's address.
    let (code, report) = run(&["check", "-c", &keyed]);
    assert_eq!(code, Some(1));
    assert!(report.ends_with("2 of 3 checks failed\n"), "{report}");
    // In CI there is no key. What the gateway reads from files is checked
    // there too, and a policy test with a wrong expectation fails.
    let idp = write(
        "idp.toml",
        "[server]\nlisten = \"0.0.0.0:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nprovider_key = { env = \"WYE_TEST_UNSET\" }\n\
         [auth]\n[[auth.identity_providers]]\nissuer = \"https://idp.example\"\naudience = \"wye\"\n\
         algorithm = \"RS256\"\njwks_file = \"idp.jwks\"\n",
    );
    std::fs::create_dir(dir.join("policy-tests")).unwrap();
    write("policy-tests/a.json", r#"{"model":"m"}"#);
    write("policy-tests/a.expect.toml", "decision = \"forward\"\n");
    let offline = || run(&["check", "--offline", "-c", &idp]);
    let (code, report) = offline();
    assert_eq!(code, Some(1));
    for line in [
        "FAIL  auth.identity_providers.jwks_file ",
        "FAIL  policy test a: expected decision forward, got decision: refuse 401 ",
    ] {
        assert!(report.contains(line), "{line}: {report}");
    }
    let key = wye_testkit::jwt::IdpKey::rs256();
    write("idp.jwks", &wye_testkit::jwt::jwks(&[(&key, "k1")]));
    write(
        "policy-tests/a.expect.toml",
        "decision = \"refuse\"\nstatus = 401\n",
    );
    let (code, report) = offline();
    assert_eq!(code, Some(0), "{report}");
    assert_eq!(
        report,
        format!(
            "ok    config: {idp}\nok    auth: the keys of https://idp.example can be read\n\
             ok    policy test a\n3 checks passed\n"
        )
    );
    // A flag's value the command cannot read is wrong usage.
    assert_eq!(status(&["report", "--since", "1w", &request]), Some(2));
    assert_eq!(
        status(&["explain", "-c", &keyed, "-H", "no colon", &request]),
        Some(2)
    );
}

/// At AWS, a pod or a task has the credentials of its role at an address that
/// a variable names, here one on this machine.
#[test]
fn a_key_can_come_from_the_machine_s_role_at_aws() {
    let dir = TempDir::new("cli-aws-role");
    let config = dir.join("wye.toml");
    let entry = "[[upstreams]]\nprovider = \"bedrock\"\n\
                 base_url = \"https://bedrock-runtime.us-west-2.amazonaws.com/anthropic\"\n";
    std::fs::write(&config, entry).unwrap();
    let check = |credentials: &str| {
        let mut check = wye();
        check.args(["check", "-c"]).arg(&config);
        check.env("AWS_CONTAINER_CREDENTIALS_FULL_URI", credentials);
        // Nothing goes to the real Bedrock.
        check.env("HTTPS_PROXY", "http://127.0.0.1:1");
        String::from_utf8(check.output().unwrap().stdout).unwrap()
    };
    let credentials = r#"{"AccessKeyId":"ASIA1","SecretAccessKey":"s","Token":"t"}"#;
    let address = wye_testkit::serve(|_| (200, credentials.to_owned()));
    let report = check(&address);
    assert!(
        report.contains(
            "ok    upstream bedrock: provider key from this machine's role at AWS (sent as \
             x-api-key)\n"
        ),
        "{report}"
    );
    let report = check("http://127.0.0.1:1/role");
    assert!(
        report.contains(
            "FAIL  upstream bedrock: provider_key: not set, and no credentials came from AWS: \
             http://127.0.0.1:1/role: nothing listens there\n"
        ),
        "{report}"
    );
}

/// The commands that need no argument, on a fresh home.
#[test]
fn the_defaults_work_on_a_fresh_home() {
    let setup = Setup::new();
    std::fs::remove_dir_all(setup.home.join(".wye")).unwrap();
    // Everything the commands print or write, checked at the end.
    let printed = std::cell::RefCell::new(String::new());
    let run = |args: &[&str]| {
        let output = setup.run(args);
        printed.borrow_mut().push_str(&out(&output));
        printed.borrow_mut().push_str(&err(&output));
        output
    };
    // `init` is for you on this machine, and needs no key. What it says is a
    // message, since its result is the file.
    let init = run(&["init"]);
    assert!(init.status.success(), "{}", err(&init));
    assert!(
        err(&init).starts_with("Wrote ~/.wye/wye.toml\n"),
        "{}",
        err(&init)
    );
    assert!(err(&init).ends_with("\n     wye start\n"), "{}", err(&init));
    assert!(out(&init).is_empty(), "{}", out(&init));
    let home_config = setup.home.join(".wye/wye.toml");
    let config = std::fs::read_to_string(&home_config).unwrap();
    assert!(
        config.contains(&format!(
            "# {}/examples/wye.toml\n",
            wye::cli::REPO_AT_RELEASE
        )),
        "{config}"
    );
    printed.borrow_mut().push_str(&config);
    // A config stays as it is, whichever of the two would replace it.
    for args in [&["init"][..], &["init", "--shared"]] {
        let again = run(args);
        assert_eq!(again.status.code(), Some(1));
        assert_eq!(
            err(&again),
            "wye: ~/.wye/wye.toml: it exists already; -c names another\n"
        );
    }
    assert_eq!(std::fs::read_to_string(&home_config).unwrap(), config);
    // `wye report` has nothing yet.
    let report = err(&run(&["report"]));
    assert!(
        report.starts_with("wye: no usage log at ~/.wye/usage.jsonl yet"),
        "{report}"
    );
    // -c names another config, and the next step passes it on.
    let named = run(&["init", "-c", "other/wye.toml"]);
    assert!(named.status.success(), "{}", err(&named));
    assert!(
        err(&named).ends_with("\n     wye serve -c other/wye.toml\n"),
        "{}",
        err(&named)
    );
    // The home folder can hold keys, and is yours alone. A container has to
    // read the other as another user.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |dir: &Path| std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
        let ordinary = setup.repo.join("ordinary");
        std::fs::create_dir(&ordinary).unwrap();
        assert_eq!(mode(&setup.home.join(".wye")), 0o700);
        assert_eq!(mode(&setup.repo.join("other")), mode(&ordinary));
    }
    let printed = printed.into_inner();
    assert!(!printed.contains("/blob/main/"), "{printed}");
}

/// A gateway for others, from its first config to a request with a token.
#[test]
fn a_shared_gateway_starts_with_two_commands() {
    let setup = Setup::new();
    std::fs::remove_file(setup.repo.join("wye.toml")).unwrap();
    let run = |args: &[&str]| setup.run(args);
    let read = || std::fs::read_to_string(setup.repo.join("wye.toml")).unwrap();

    // Not before there is a config.
    let none = run(&["token", "alice", "-c", "wye.toml"]);
    assert_eq!(none.status.code(), Some(1));
    assert_eq!(
        err(&none),
        "wye: no config at wye.toml: `wye init --shared` writes one, and -c names another\n"
    );
    let init = run(&["init", "--shared", "-c", "wye.toml"]);
    assert!(init.status.success(), "{}", err(&init));
    let next = err(&init);
    assert!(
        next.contains("     wye token alice -c wye.toml\n"),
        "{next}"
    );
    assert!(next.ends_with("/docs/server/\n"), "{next}");
    let checked = err(&run(&["check", "--offline", "-c", "wye.toml"]));
    assert!(checked.contains("`wye token <name>`"), "{checked}");

    let before = read();
    let alice = run(&["token", "alice", "-c", "wye.toml"]);
    let token = out(&alice);
    assert!(
        token.starts_with("wye_") && token.len() == 45 && token.lines().count() == 1,
        "{token}"
    );
    assert_eq!(
        err(&alice),
        "Added alice to wye.toml. The token itself isn't in there, so copy it now:\n"
    );
    assert!(read().starts_with(&before) && !read().contains(token.trim()));
    let checked = run(&["check", "--offline", "-c", "wye.toml"]);
    assert_eq!(out(&checked), "ok    config: wye.toml\n1 check passed\n");

    // explain presents $WYE_TOKEN, as `wye run` does.
    std::fs::write(setup.repo.join("request.json"), r#"{"model":"m"}"#).unwrap();
    const EXPLAIN: [&str; 4] = ["explain", "-c", "wye.toml", "request.json"];
    let mut explain = setup.wye(&EXPLAIN);
    let explained = explain.env("WYE_TOKEN", token.trim()).output().unwrap();
    assert_eq!(explained.status.code(), Some(0), "{}", err(&explained));
    const WHOSE: &str = "\ngateway token: alice, from [[auth.tokens]]\n";
    assert!(out(&explained).contains(WHOSE), "{}", out(&explained));
    let without = run(&EXPLAIN);
    assert_eq!(without.status.code(), Some(3), "refused: {}", out(&without));
    assert!(err(&without).contains("$WYE_TOKEN"), "{}", err(&without));
    // Or the token in the headers of a request, copied as the client sent it.
    for header in ["Authorization: Bearer", "x-api-key:"] {
        let header = format!("{header} {}", token.trim());
        let explained = out(&setup.wye(&EXPLAIN).args(["-H", &header]).output().unwrap());
        assert!(explained.contains(WHOSE), "{explained}");
    }

    // A second token for the same name, and what stops the first.
    let second = run(&["token", "alice", "-c", "wye.toml"]);
    assert_ne!(out(&second), token);
    assert!(
        err(&second).contains(" alice has 2 tokens now. To revoke one, delete its entry."),
        "{}",
        err(&second)
    );
    // Nothing is written that the gateway wouldn't start with.
    let broken = format!("{}[server]\n", read());
    std::fs::write(setup.repo.join("wye.toml"), &broken).unwrap();
    let refused = run(&["token", "bob", "-c", "wye.toml"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        err(&refused).starts_with("wye: wye.toml: "),
        "{}",
        err(&refused)
    );
    assert!(out(&refused).is_empty(), "{}", out(&refused));
    assert_eq!(read(), broken);
}

/// On your own machine, the first token changes who may use the gateway.
#[test]
fn the_first_token_closes_a_gateway_that_was_open() {
    let setup = Setup::new();
    std::fs::write(
        setup.home.join(".wye/wye.toml"),
        "[[upstreams]]\nprovider = \"anthropic\"",
    )
    .unwrap();
    let first = setup.run(&["token", "alice"]);
    assert_eq!(
        err(&first),
        "Added alice to ~/.wye/wye.toml. From now on, the gateway refuses a request without a \
         token. The token itself isn't in there, so copy it now:\n"
    );
    let second = setup.run(&["token", "bob"]);
    assert_eq!(
        err(&second),
        "Added bob to ~/.wye/wye.toml. The token itself isn't in there, so copy it now:\n"
    );
}

/// Run with no argument, a command either does what its name says or fails
/// with one line that says what to run next.
#[test]
fn a_command_without_its_arguments_says_what_to_run() {
    let setup = Setup::new();
    // Wrong usage (a required argument missing) exits 2; a failure, 1.
    let exits = |code: i32, args: &[&str]| {
        let output = setup.run(args);
        assert_eq!(
            output.status.code(),
            Some(code),
            "{args:?}: {}",
            out(&output)
        );
        let message = err(&output);
        assert_eq!(message.lines().count(), 1, "{args:?}: {message}");
        message
    };
    let line = |args: &[&str]| exits(2, args);
    assert_eq!(
        line(&["token"]),
        "wye: missing <name>: who gets the token, as in `wye token alice`\n"
    );
    // explain names a sample next to the config, when there is one.
    assert_eq!(
        line(&["explain", "-c", "wye.toml"]),
        "wye: missing <request.json>: a request body to explain, in a file, or - for \
         standard input\n"
    );
    let target = [
        "--endpoint",
        "/v1/responses",
        "--target-model",
        "claude-opus-5-6",
    ];
    assert!(
        line(&[&["explain", "-c", "wye.toml"], &target[..]].concat())
            .starts_with("wye: --target-model is for requests to /v1/messages"),
    );
    std::fs::create_dir_all(setup.repo.join("policy-tests")).unwrap();
    std::fs::write(setup.repo.join("policy-tests/a.json"), "{}").unwrap();
    assert_eq!(
        line(&["explain", "-c", "wye.toml"]),
        "wye: missing <request.json>: a request body to explain, as in \
         `wye explain -c wye.toml policy-tests/a.json`; - reads standard input\n"
    );
    // Without a terminal to ask on, `wye run` names what starts a gateway. The
    // config's port is one that nothing listens on.
    std::fs::write(
        setup.home.join(".wye/wye.toml"),
        "[server]\nlisten = \"127.0.0.1:9\"\n",
    )
    .unwrap();
    let run = exits(1, &["run", "claude"]);
    assert!(
        run == "wye: Wye isn't running (http://127.0.0.1:9: nothing listens there). \
                `wye start` starts it in the background, and `wye serve` in a terminal\n",
        "{run}"
    );
}

#[test]
fn a_reader_going_away_is_not_a_failure() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let status = wye()
        .arg("--help")
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(status.status.code(), Some(0), "{}", err(&status));
}

#[test]
fn help_answers_the_usual_ways_of_asking() {
    let setup = Setup::new();
    for args in [
        &["help", "check"][..],
        &["--help", "check"][..],
        &["check", "--help"][..],
    ] {
        assert!(
            out(&setup.run(args)).starts_with("Check a config, its keys, and its policy tests"),
            "{args:?}"
        );
    }
    assert!(out(&setup.run(&["version"])).starts_with("wye "));
    // Color is for terminals: a pipe, as here, stays plain.
    assert!(!out(&setup.run(&["--help"])).contains('\x1b'));
    let leading = err(&setup.run(&["-c", "x", "check"]));
    assert!(
        leading.contains("options go after the command"),
        "{leading}"
    );
}

/// The documentation's commands name this version: a version bump without
/// them fails here instead of sending users to an old release.
#[test]
fn the_documented_commands_name_this_version() {
    let version = env!("CARGO_PKG_VERSION");
    // A release candidate tries the release itself. The site shows `main`,
    // and its readers keep installing the last release.
    if !env!("CARGO_PKG_VERSION_PRE").is_empty() {
        return;
    }
    let (minor, _) = version.rsplit_once('.').unwrap();
    let docs = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs");
    let mut named = 0;
    for page in std::fs::read_dir(docs).unwrap() {
        let page = page.unwrap().path();
        let text = std::fs::read_to_string(&page).unwrap();
        for before in ["--tag v", "refs/tags/v", "ghcr.io/askrid/wye:"] {
            for after in text.split(before).skip(1) {
                let tag = after.split(|c: char| c.is_whitespace()).next().unwrap();
                // The image also has a tag that moves with every fix.
                let moves = before.ends_with(':') && tag == minor;
                assert!(tag == version || moves, "{page:?}: {before}{tag}");
                named += 1;
            }
        }
    }
    assert!(named > 0, "no command names a version");
}
