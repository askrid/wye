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

/// `wye`, without the caller's gateway and token.
fn wye() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wye"));
    command.env_remove("WYE_URL").env_remove("WYE_TOKEN");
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

    /// The lines on stderr, as they come.
    fn stderr_lines(&mut self) -> impl Iterator<Item = String> + use<> {
        lines(self.0.stderr.take().unwrap())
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
    fn listening(&mut self) -> (String, SocketAddr) {
        let message = self.stderr_line();
        let addr = listens_on(&message);
        (message, addr)
    }
}

/// The address in the first line of a gateway's messages.
fn listens_on(message: &str) -> SocketAddr {
    message
        .strip_prefix("wye: listening on http://")
        .and_then(|rest| rest.split(' ').next())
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
/// `sections` in the config.
fn serve_by(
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
             [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://{upstream}\"\nforward_caller_credential = true\n\
             {sections}"
        ),
    )
    .unwrap();
    command
        .args(["serve", "-c", config.to_str().unwrap()])
        .args(args);
    Running::spawn(command)
}

/// A connection to the gateway at `addr` that has sent a small Messages
/// request and asked to close after the answer.
fn post(addr: SocketAddr) -> std::net::TcpStream {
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
             [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nforward_caller_credential = true\n",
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
            .env_remove("WYE_CONFIG")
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

#[tokio::test]
async fn probe_succeeds_only_for_a_2xx_answer() {
    let h = Harness::provider_key(ok()).await;
    let base = format!("http://{}", h.gateway);
    let health = format!("{base}/healthz");
    assert_eq!(wye::probe(&health).await.unwrap(), health);
    // Without a path, a URL names a gateway: its `/` serves nothing.
    assert_eq!(wye::probe(&base).await.unwrap(), health);
    assert_eq!(wye::probe(&format!("{base}/")).await.unwrap(), health);
    let ready = format!("{base}/readyz");
    assert_eq!(wye::probe(&ready).await.unwrap(), ready);
    let not_found = wye::probe(&format!("http://{}/nope", h.gateway))
        .await
        .unwrap_err();
    assert!(not_found.contains("404"), "{not_found}");
    // https is accepted (a remote gateway for `wye run`); other schemes are not.
    let ftp = wye::probe("ftp://127.0.0.1/healthz").await.unwrap_err();
    assert!(ftp.contains("http:// or https://"), "{ftp}");
    // Nothing listens on this port.
    let refused = wye::probe("http://127.0.0.1:9/healthz").await.unwrap_err();
    assert!(
        refused.starts_with("http://127.0.0.1:9/healthz:"),
        "{refused}"
    );
}

/// Port 8080 is a popular one, and many development servers have a page for
/// every path. An agent would send its login there.
#[tokio::test]
async fn another_program_at_the_address_is_no_gateway() {
    let page =
        |_: http::Request<hyper::body::Incoming>| async { full(StatusCode::OK, "<!doctype html>") };
    let url = format!(
        "http://{}",
        wye_testkit::spawn_upstream(page, None, None).await
    );
    let why = wye::probe(&url).await.unwrap_err();
    assert!(
        why.ends_with("/healthz: answered by a program other than Wye"),
        "{why}"
    );
    // Asked for an address with a path, it checks no more than the status.
    wye::probe(&format!("{url}/healthz")).await.unwrap();
    let run = tokio::task::spawn_blocking(move || {
        let mut run = Command::new(env!("CARGO_BIN_EXE_wye"));
        run.args(["run", "--url", &url, "true"]).output().unwrap()
    });
    let run = run.await.unwrap();
    assert_eq!(run.status.code(), Some(1), "{}", err(&run));
    assert!(err(&run).contains("other than Wye"), "{}", err(&run));
}

#[cfg(unix)]
#[tokio::test]
async fn wye_run_becomes_the_program() {
    let h = Harness::provider_key(ok()).await;
    let dir = TempDir::new("claude");
    // A stand-in for claude that records what it was given and exits 3.
    let fake = dir.join("claude");
    let seen = dir.join("seen");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nprintf '%s|%s|%s|%s\\n' \"$ANTHROPIC_BASE_URL\" \"$ANTHROPIC_AUTH_TOKEN\" \"${{ANTHROPIC_API_KEY-unset}}\" \"$*\" > {}\nexit 3\n",
            seen.display()
        ),
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&fake).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(&fake, permissions).unwrap();
    let credential = dir.join("credential");
    std::fs::write(&credential, "gateway-token\n").unwrap();

    let gateway = format!("http://{}", h.gateway);
    // Run the binary off the runtime, which also serves the gateway, in a
    // home of its own: what it advises depends on whether a config exists.
    let home = dir.join("home");
    let run = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let home = home.clone();
        tokio::task::spawn_blocking(move || {
            wye()
                .arg("run")
                .args(args)
                .current_dir(home.parent().unwrap())
                .env("HOME", &home)
                .env_remove("WYE_HOME")
                .env_remove("WYE_CONFIG")
                .env("ANTHROPIC_API_KEY", "sk-should-be-removed")
                .env_remove("CLAUDE_CODE_GATEWAY_HINT_HEADERS")
                .env_remove("CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING")
                .output()
                .unwrap()
        })
    };
    let credential = credential.to_str().unwrap();
    let fake = fake.to_str().unwrap();
    let output = run(&[
        "--url",
        &gateway,
        "--token-file",
        credential,
        fake,
        "-p",
        "fix tests",
    ])
    .await
    .unwrap();
    assert_eq!(
        output.status.code(),
        Some(3),
        "claude's exit code passes through"
    );
    assert_eq!(
        std::fs::read_to_string(&seen).unwrap(),
        // The URL and the switches also go in --settings, for background
        // sessions; the credential never goes on the command line.
        format!(
            "{gateway}|gateway-token|unset|--settings {{\"env\":{{\"ANTHROPIC_BASE_URL\":\"{gateway}\",\"CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING\":\"1\",\"CLAUDE_CODE_GATEWAY_HINT_HEADERS\":\"1\"}}}} -p fix tests\n"
        )
    );

    // Any program can be started, and one that Wye doesn't know may go past
    // it, so a line on stderr says how it gets the address.
    let print = "echo $ANTHROPIC_BASE_URL $OPENAI_BASE_URL";
    let output = run(&["--url", &gateway, "sh", "-c", print]).await.unwrap();
    assert_eq!(out(&output), format!("{gateway} {gateway}/v1\n"));
    let line = err(&output);
    assert!(
        line.starts_with("wye: sh gets the address in ANTHROPIC_BASE_URL and OPENAI_BASE_URL"),
        "{line}"
    );
    let output = run(&["--url", &gateway, "no-such-agent"]).await.unwrap();
    assert_eq!(output.status.code(), Some(1));
    let line = err(&output);
    assert!(line.contains("wye: cannot run no-such-agent: "), "{line}");

    // Without a reachable gateway, claude is not started, and the advice
    // fits the machine: set one up when there is no config, else start it.
    let output = run(&["--url", "http://127.0.0.1:9", fake]).await.unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("set one up with `wye init`"), "{stderr}");
    std::fs::create_dir_all(home.join(".wye")).unwrap();
    std::fs::write(home.join(".wye/wye.toml"), "").unwrap();
    let output = run(&["--url", "http://127.0.0.1:9", fake]).await.unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("`wye serve`"), "{stderr}");
}

/// The binary's two streams: records are data, for a pipe or a file; messages
/// are for whoever runs it, and stay out of the data.
#[tokio::test]
async fn serve_writes_records_to_stdout_and_messages_to_stderr() {
    let (upstream, _) = spawn_counted(ok()).await;
    let dir = TempDir::new("streams");
    let mut running = serve(&dir, upstream, &[]);
    // Off the runtime, which also serves the upstream.
    let record = tokio::task::spawn_blocking(move || {
        let (_, addr) = running.listening();
        let _request = post(addr);
        running.stdout_line()
    })
    .await
    .unwrap();
    let record: serde_json::Value = serde_json::from_str(&record).unwrap();
    assert_eq!(record["event"], "request");
    assert_eq!(record["endpoint"], "/v1/messages");
}

/// With `--usage-log`, records go to that file, created readable only by
/// its owner, and stdout stays empty.
#[tokio::test]
async fn serve_writes_records_to_the_usage_log_it_is_given() {
    let (upstream, _) = spawn_counted(ok()).await;
    let dir = TempDir::new("usage-log");
    let log = dir.join("usage.jsonl");
    let mut running = serve(&dir, upstream, &["--usage-log", log.to_str().unwrap()]);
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
    assert!(
        message.contains(&format!(", usage log {})", log.display())),
        "{message}"
    );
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
         [cache_diagnostics]\nhash_key = {{ env = \"HASH_KEY\" }}\n\
         [upgrade_check]\ntargets = [\"claude-sonnet-5-5\"]\n"
    );
    let mut command = wye();
    command.env("HASH_KEY", "SECRET".repeat(6));
    let mut running = serve_by(command, &dir, upstream, &sections, &[]);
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
    assert!(named("prompt_hashes") >= 2, "{written:?}");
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
    let mut running = serve_by(wye(), &dir, upstream, &telemetry, &[]);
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

/// The policy tests of the team and app examples pass against their configs.
#[test]
fn example_policy_tests_pass() {
    for (example, tests) in [("team", 5), ("app", 7)] {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(example);
        let config = std::fs::read_to_string(dir.join("wye.toml")).unwrap();
        let config = Config::from_toml_str(&config).unwrap();
        let (report, passed) = wye::policy_test(&config, &dir.join("policy-tests"), 0).unwrap();
        assert!(passed, "{example}: {report}");
        let all = format!("{tests} passed, 0 failed\n");
        assert!(report.ends_with(&all), "{example}: {report}");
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
/// should act on, 2 for wrong usage.
#[test]
fn checks_exit_1_on_problems_and_3_on_what_to_act_on() {
    let dir = TempDir::new("exit");
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    };
    // Nothing listens on port 1: `doctor` stays on this machine.
    let loopback = write(
        "loopback.toml",
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nforward_caller_credential = true\n",
    );
    let keyed = write(
        "keyed.toml",
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nprovider_key = { env = \"WYE_TEST_UNSET\" }\n",
    );
    let request = write("request.json", r#"{"messages":[]}"#);
    let status = |args: &[&str]| {
        wye()
            .args(args)
            .env_remove("WYE_TEST_UNSET")
            .output()
            .unwrap()
            .status
            .code()
    };
    // A provider key where callers brought their own widens access.
    assert_eq!(status(&["policy-diff", &loopback, &keyed]), Some(3));
    assert_eq!(status(&["policy-diff", &keyed, &loopback]), Some(0));
    // explain: a path no route serves is a refusal; the key is not read.
    let explain =
        |path: &str| status(&["explain", "--config", &keyed, "--endpoint", path, &request]);
    assert_eq!(explain("/v1/messages"), Some(0));
    assert_eq!(explain("/v1/unknown"), Some(3));
    // policy-test: a case whose expectation is wrong fails.
    let cases = dir.join("cases");
    std::fs::create_dir_all(&cases).unwrap();
    std::fs::write(cases.join("wrong.json"), r#"{"model":"m"}"#).unwrap();
    std::fs::write(cases.join("wrong.expect.toml"), "decision = \"refuse\"\n").unwrap();
    let cases = cases.display().to_string();
    assert_eq!(
        status(&["policy-test", "--config", &keyed, &cases]),
        Some(1)
    );
    // policy-test reads what the gateway reads at startup but secrets: an
    // identity provider's key set missing fails it, with no key set.
    let idp = write(
        "idp.toml",
        "[server]\nlisten = \"0.0.0.0:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nprovider_key = { env = \"WYE_TEST_UNSET\" }\n\
         [auth]\n[[auth.identity_providers]]\nissuer = \"https://idp.example\"\naudience = \"wye\"\n\
         algorithm = \"RS256\"\njwks_file = \"idp.jwks\"\n",
    );
    std::fs::write(
        dir.join("cases/wrong.expect.toml"),
        "decision = \"refuse\"\nstatus = 401\n",
    )
    .unwrap();
    let missing = wye()
        .args(["policy-test", "--config", &idp, &cases])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        err(&missing).contains("idp.toml: auth.identity_providers.jwks_file "),
        "{}",
        err(&missing)
    );
    let key = wye_testkit::jwt::IdpKey::rs256();
    write("idp.jwks", &wye_testkit::jwt::jwks(&[(&key, "k1")]));
    assert_eq!(status(&["policy-test", "--config", &idp, &cases]), Some(0));
    // The provider key is not set.
    assert_eq!(status(&["doctor", "--config", &keyed]), Some(1));
    // A flag's value the command cannot read is wrong usage.
    assert_eq!(status(&["report", "--since", "1w", &request]), Some(2));
    assert_eq!(
        status(&["explain", "-c", &keyed, "-H", "no colon", &request]),
        Some(2)
    );
    assert_eq!(
        status(&["token", "issue", "a", "-c", &keyed, "--ttl", "1w"]),
        Some(2)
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
    // keygen's default path is in a home nothing has made yet.
    let keygen = run(&["token", "keygen"]);
    assert!(keygen.status.success(), "{}", err(&keygen));
    assert!(
        err(&keygen).starts_with("Wrote ~/.wye/signing.key "),
        "{}",
        err(&keygen)
    );
    // The result is the line to add to the config, and only that.
    let line = out(&keygen);
    assert!(
        line.starts_with("signing_keys = [\"") && line.ends_with("\"]\n") && line.len() == 63,
        "{line}"
    );
    // A second would replace the key `token issue` signs with.
    let again = err(&run(&["token", "keygen"]));
    assert_eq!(
        again,
        "wye: ~/.wye/signing.key exists, and `wye token issue` signs with it; for another \
         key, as when rotating, pass --out <path>\n"
    );
    std::fs::remove_file(setup.home.join(".wye/signing.key")).unwrap();

    // `init` is for you on this machine, and needs no key. What it wrote,
    // and the next steps, are messages: its result is the files.
    let init = run(&["init"]);
    assert!(init.status.success(), "{}", err(&init));
    assert!(
        err(&init).starts_with(
            "Wrote ~/.wye/wye.toml\n\
             Wrote 3 policy tests in ~/.wye/policy-tests, for `wye policy-test`\n"
        ),
        "{}",
        err(&init)
    );
    assert!(out(&init).is_empty(), "{}", out(&init));
    let config = std::fs::read_to_string(setup.home.join(".wye/wye.toml")).unwrap();
    assert!(
        config.contains("forward_caller_credential = true"),
        "{config}"
    );
    assert!(
        config.contains(&format!(
            "# {}/examples/wye.toml\n",
            wye::cli::REPO_AT_RELEASE
        )),
        "{config}"
    );
    printed.borrow_mut().push_str(&config);
    // Its policy tests pass with no argument.
    let tested = run(&["policy-test"]);
    assert!(tested.status.success(), "{}{}", out(&tested), err(&tested));
    assert!(
        out(&tested).ends_with("3 passed, 0 failed\n"),
        "{}",
        out(&tested)
    );
    // `service status` when not installed is a state a script can test.
    assert_eq!(run(&["service", "status"]).status.code(), Some(3));
    // The next steps' `wye report` has nothing yet, and says how to get it.
    let report = err(&run(&["report"]));
    assert!(report.contains("wye service install"), "{report}");
    // A config without [auth] takes no tokens, whatever the key.
    let issue = err(&run(&["token", "issue", "alice"]));
    assert!(issue.contains("it has no [auth]"), "{issue}");
    assert!(issue.contains("`wye init --shared "), "{issue}");

    // A shared gateway holds a key, and only a provider `init` knows.
    for (args, why) in [
        (&["--shared"][..], "--shared needs --provider-key anthropic"),
        (&["--provider-key", "bedrock"], "not bedrock; "),
    ] {
        let refused = run(&[&["init"], args].concat());
        assert_eq!(refused.status.code(), Some(2), "{args:?}");
        assert!(err(&refused).contains(why), "{}", err(&refused));
    }
    // `init --shared` takes -c as every command does: here, a config
    // repository's wye.toml, where its reviewers see it; the key stays out.
    const SHARED: [&str; 4] = ["init", "--shared", "--provider-key", "anthropic"];
    let home_taken = run(&SHARED);
    assert_eq!(home_taken.status.code(), Some(1));
    assert!(
        err(&home_taken).starts_with("wye: ~/.wye/wye.toml exists"),
        "{}",
        err(&home_taken)
    );
    std::fs::remove_file(setup.repo.join("wye.toml")).unwrap();
    let shared = run(&[&SHARED[..], &["-c", "wye.toml"]].concat());
    assert!(shared.status.success(), "{}", err(&shared));
    assert!(
        err(&shared).contains(
            "\nWrote 2 policy tests in policy-tests, for `wye policy-test -c wye.toml`\n"
        ),
        "{}",
        err(&shared)
    );
    assert!(setup.repo.join("wye.toml").exists());
    assert!(setup.home.join(".wye/signing.key").exists());
    let tested = run(&["policy-test", "-c", "wye.toml"]);
    assert!(tested.status.success(), "{}{}", out(&tested), err(&tested));
    assert!(
        out(&tested).ends_with("2 passed, 0 failed\n"),
        "{}",
        out(&tested)
    );
    let issued = run(&["token", "issue", "alice", "-c", "wye.toml"]);
    assert!(out(&issued).starts_with("eyJ"), "{}", err(&issued));
    // explain presents $WYE_TOKEN, as the agent wrappers do.
    let mut explain = setup.wye(&["explain", "-c", "wye.toml", "policy-tests/messages.json"]);
    explain.env("WYE_TOKEN", out(&issued).trim());
    let explained = explain.output().unwrap();
    assert_eq!(explained.status.code(), Some(0), "{}", err(&explained));
    assert!(
        out(&explained).contains(" UTC; subject alice, "),
        "{}",
        out(&explained)
    );
    let without = run(&["explain", "-c", "wye.toml", "policy-tests/messages.json"]);
    assert_eq!(without.status.code(), Some(3), "refused: {}", out(&without));
    assert!(err(&without).contains("--token-file"), "{}", err(&without));
    // Or the token in the headers of a request, copied as the client sent it.
    for header in ["Authorization: Bearer", "x-api-key:"] {
        let header = format!("{header} {}", out(&issued).trim());
        let mut explain = setup.wye(&["explain", "-c", "wye.toml", "-H", &header]);
        explain.arg("policy-tests/messages.json");
        let explained = out(&explain.output().unwrap());
        assert!(explained.contains(" UTC; subject alice, "), "{explained}");
    }
    // init -c names the config, and the next steps pass it on.
    let named = run(&["init", "-c", "other/wye.toml"]);
    assert!(named.status.success(), "{}", err(&named));
    assert!(
        err(&named).contains("\n     wye service install -c other/wye.toml\n"),
        "{}",
        err(&named)
    );
    assert!(setup.repo.join("other/policy-tests/messages.json").exists());
    let written = run(&[
        "token",
        "issue",
        "bob",
        "-c",
        "wye.toml",
        "--out",
        "bob.token",
    ]);
    assert!(written.status.success(), "{}", err(&written));
    assert!(
        out(&written).is_empty(),
        "a token file, not a token on screen"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(setup.repo.join("bob.token"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
    // A bad signing key is not the config's fault.
    let no_key = err(&run(&[
        "token",
        "issue",
        "a",
        "-c",
        "wye.toml",
        "--signing-key",
        "nokey",
    ]));
    assert!(no_key.starts_with("wye: cannot read nokey"), "{no_key}");
    // Without the default key, how to get one.
    std::fs::remove_file(setup.home.join(".wye/signing.key")).unwrap();
    let no_key = err(&run(&["token", "issue", "a", "-c", "wye.toml"]));
    assert_eq!(
        no_key,
        "wye: no signing key at ~/.wye/signing.key: pass --signing-key <path>, or make one \
         with `wye token keygen` and add its public half to [auth] signing_keys\n"
    );
    let printed = printed.into_inner();
    assert!(!printed.contains("/blob/main/"), "{printed}");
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
        line(&["token", "issue"]),
        "wye: missing <subject>: who the token is for, as in \
         `wye token issue alice --out alice.token`\n"
    );
    assert!(
        line(&["policy-diff"]).contains("`wye policy-diff ../base/wye.toml wye.toml`"),
        "policy-diff"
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
    assert_eq!(
        exits(1, &["policy-test", "-c", "wye.toml"]),
        "wye: no policy tests in policy-tests: write <name>.json and <name>.expect.toml \
         there, as on https://askrid.github.io/wye/docs/commands/#wye-policy-test\n"
    );
    std::fs::create_dir_all(setup.repo.join("policy-tests")).unwrap();
    std::fs::write(setup.repo.join("policy-tests/a.json"), "{}").unwrap();
    assert_eq!(
        line(&["explain", "-c", "wye.toml"]),
        "wye: missing <request.json>: a request body to explain, as in \
         `wye explain -c wye.toml policy-tests/a.json`; - reads standard input\n"
    );
    // Nothing listens on port 9; with no config either, `wye init` comes first.
    std::fs::remove_file(setup.repo.join("wye.toml")).unwrap();
    let mut probe = setup.wye(&["probe"]);
    probe.env("WYE_URL", "http://127.0.0.1:9");
    let probe = err(&probe.output().unwrap());
    assert!(
        probe.starts_with("wye: no gateway at http://127.0.0.1:9 (")
            && probe.ends_with(
                "); set one up with `wye init`, then `wye service install`; or name \
                 another with `wye probe <url>`\n"
            ),
        "{probe}"
    );
    let claude = err(&setup.run(&["run", "--url", "http://127.0.0.1:9", "claude"]));
    assert!(claude.contains("set one up with `wye init`"), "{claude}");
    // With a config, the gateway is to be started.
    let subscribed = Setup::with_subscription();
    let claude = err(&subscribed.run(&["run", "--url", "http://127.0.0.1:9", "claude"]));
    assert!(
        claude.ends_with(
            "start one with `wye service install` or `wye serve`, or name another with --url\n"
        ),
        "{claude}"
    );
    // A URL given is probed as given.
    let given = err(&setup.run(&["probe", "http://127.0.0.1:9/readyz"]));
    assert!(
        given.starts_with("wye: http://127.0.0.1:9/readyz: "),
        "{given}"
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
        &["help", "doctor"][..],
        &["--help", "doctor"][..],
        &["doctor", "--help"][..],
    ] {
        assert!(
            out(&setup.run(args)).starts_with("Check a config's secrets, files, and upstreams"),
            "{args:?}"
        );
    }
    for args in [
        &["token", "help", "issue"][..],
        &["help", "token", "issue"][..],
    ] {
        assert!(
            out(&setup.run(args)).starts_with("Issue a gateway token"),
            "{args:?}"
        );
    }
    assert!(out(&setup.run(&["version"])).starts_with("wye "));
    // Color is for terminals: a pipe, as here, stays plain.
    assert!(!out(&setup.run(&["--help"])).contains('\x1b'));
    let leading = err(&setup.run(&["-c", "x", "doctor"]));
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
