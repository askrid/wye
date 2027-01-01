//! `wye start`, `wye stop` and `wye status`: the gateway in the background.
//! The operating system's own service manager runs it as the user: a
//! LaunchAgent (launchd) on macOS, a systemd user unit on Linux. It takes no
//! sudo, and nothing outside the home directory changes.
//!
//! The service is `wye serve` without a flag. Every file it needs or keeps is
//! in the home directory, where the other commands look too.

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use gateway_core::duration::show as show_duration;

use super::{
    Env, Error, Exit,
    client::{answers, gateway_url, local_url, own_url},
    files::{self, CONFIG_FILE, Found, MESSAGE_LOG_FILE, USAGE_LOG_FILE},
    say,
    text::{file_size, lasting},
};
use crate::{
    Gateway, Proxy, Resources, proxy,
    server::metrics_url,
    startup::{addresses, asks_others, cannot_listen, env_secrets},
    utc,
};

mod definition;
mod messages;
mod run;

pub use definition::{Definition, Manager};
use run::{run_all, uid, write_atomically};

/// How long the gateway may take to answer once started, and how often it is
/// asked until then.
const START_WAIT: Duration = Duration::from_secs(5);
const ASK_EVERY: Duration = Duration::from_millis(100);

/// How much longer than the config's drain delay and shutdown grace the
/// service manager waits before it kills the gateway, in seconds.
const STOP_MARGIN: u64 = 5;

/// The service of the person who runs the command.
struct Service<'a, E> {
    env: &'a E,
    manager: Manager,
    /// Its definition, whether there or not.
    file: PathBuf,
    /// The message log.
    messages: PathBuf,
}

impl<'a, E: Env> Service<'a, E> {
    fn new(env: &'a E) -> Result<Self, String> {
        let manager = Manager::here()?;
        let user_home = env.var("HOME").ok_or("no home directory: set HOME")?;
        let messages = files::in_home(MESSAGE_LOG_FILE, env)?;
        Ok(Self {
            env,
            manager,
            file: manager.file(Path::new(&user_home)),
            messages: std::path::absolute(messages).map_err(|e| e.to_string())?,
        })
    }

    fn show(&self, path: &Path) -> String {
        files::tilde(path, self.env)
    }

    /// The definition, if there is one, and how long the service it made may
    /// take to stop. One that Wye didn't write is an error, and stays.
    fn installed(&self) -> Result<Option<(String, Duration)>, String> {
        let file = self.show(&self.file);
        match std::fs::read_to_string(&self.file) {
            Ok(text) => match self.manager.stop_secs(&text) {
                Some(secs) => Ok(Some((text, Duration::from_secs(secs)))),
                None => Err(format!(
                    "Wye didn't write {file}, so it stays as it is. Remove it if `wye start` \
                     should run the gateway instead"
                )),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {file}: {e}")),
        }
    }
}

/// How long answers in progress have to finish when the service stops.
fn grace(stopping: Duration) -> String {
    show_duration(stopping.saturating_sub(Duration::from_secs(STOP_MARGIN)))
}

/// A start of the gateway in the background. It's checked, and nothing has
/// changed yet.
pub struct Start<'a, E> {
    service: Service<'a, E>,
    /// The definition to write.
    definition: String,
    /// Where the gateway will answer.
    pub url: String,
    /// Whether one answers there now.
    runs: bool,
    /// Whether that one was started just like this, so that nothing is left
    /// to do. It follows the config by itself.
    current: bool,
    /// How long the service that is there now may take to stop, if there is
    /// one.
    stopping: Option<Duration>,
    /// How long the new one may take to answer.
    wait: Duration,
}

impl<'a, E: Env> Start<'a, E> {
    /// Checks everything that would keep the gateway from starting, while the
    /// old one still runs. Only looking, it waits for nobody else.
    pub fn new(env: &'a E, only_look: bool) -> Result<Self, String> {
        let service = Service::new(env)?;
        let installed = service.installed()?;
        let found = Found::home(env)?;
        let begun = Instant::now();
        check(&found, Proxy::from_env(env)?, only_look)?;
        // Before the gateway listens, it does all of this too.
        let wait = START_WAIT + 2 * begun.elapsed();
        let server = &found.config.server;
        let program = std::env::current_exe()
            .and_then(|path| path.canonicalize())
            .map_err(|e| format!("cannot find this wye's path: {e}"))?;
        let wye_home = env.var("WYE_HOME").map(std::path::absolute).transpose();
        let definition = Definition {
            program: program.clone(),
            wye_home: wye_home.map_err(|e| e.to_string())?,
            proxy: proxy::variables(env),
            messages: service.messages.clone(),
            stop_secs: (server.drain_delay + server.shutdown_grace).as_secs() + STOP_MARGIN,
        }
        .text(service.manager)?;
        let url = local_url(server.listen);
        let runs = answers(&url, env).is_ok();
        let metrics = found.config.telemetry.prometheus_listen.map(metrics_url);
        let (current, stopping) = match installed {
            Some((old, stopping)) => {
                let running = messages::running(&messages::tail(&service.messages));
                let same = running.is_some_and(|gateway| {
                    changed(&program) <= gateway.since && gateway.metrics == metrics
                });
                (runs && same && old == definition, Some(stopping))
            }
            None if runs => {
                return Err(format!(
                    "a gateway runs at {url} already, but not in the background. Stop it first, \
                     where you started it"
                ));
            }
            // Another program may have a port.
            None => {
                for (address, setting) in addresses(&found.config) {
                    TcpListener::bind(address).map_err(|e| cannot_listen(address, setting, &e))?;
                }
                (false, None)
            }
        };
        Ok(Self {
            service,
            definition,
            url,
            runs,
            current,
            stopping,
            wait,
        })
    }

    /// Starts the gateway, in place of the one that runs, and waits until it
    /// answers.
    pub fn run(&self) -> Result<(), String> {
        let service = &self.service;
        if let Some(stopping) = self.stopping {
            eprintln!(
                "Restarting the gateway. It waits up to {} for answers in progress.",
                grace(stopping)
            );
        }
        if let Some(dir) = service.file.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("cannot create {}: {e}", service.show(dir)))?;
        }
        super::create_private_dir(files::config_dir(&service.messages))?;
        write_atomically(&service.file, &self.definition)?;
        let commands = service.manager.start(&uid()?, &service.file);
        run_all(&commands, self.stopping.unwrap_or_default()).map_err(|why| {
            // There may be no such manager, as in most containers.
            if self.stopping.is_none() {
                let _ = std::fs::remove_file(&service.file);
            }
            format!("{why}\n`wye serve` runs the gateway without a service, in a terminal")
        })?;
        let deadline = Instant::now() + self.wait;
        while answers(&self.url, service.env).is_err() {
            if Instant::now() > deadline {
                let log = messages::tail(&service.messages);
                let last = messages::last(&log).map_or(String::new(), |line| {
                    format!(
                        " The last line of {} is: {line}",
                        service.show(&service.messages)
                    )
                });
                return Err(format!(
                    "the gateway doesn't answer at {} yet.{last}",
                    self.url
                ));
            }
            std::thread::sleep(ASK_EVERY);
        }
        Ok(())
    }
}

/// Whether the gateway can start in the background with this config, as far
/// as that can be told before it listens: every file is usable, no secret
/// comes from the environment, and this machine has the addresses. With
/// `only_look`, the files and keys of a config that depends on more than its
/// files aren't tried ([`asks_others`]).
fn check(found: &Found, proxy: Option<Arc<Proxy>>, only_look: bool) -> Result<(), String> {
    let config = &found.config;
    let variables = env_secrets(config);
    if !variables.is_empty() {
        let names: Vec<_> = variables.iter().map(|name| format!("${name}")).collect();
        return found.named(Err(format!(
            "a gateway in the background doesn't get your shell's variables, and it needs {}. \
             Put the value in a file next to the config, readable only by you, and name the \
             file there instead, as in provider_key = {{ file = \"anthropic.key\" }}",
            names.join(" and ")
        )));
    }
    if !(only_look && asks_others(config)) {
        let resources = found.named(Resources::resolve(config, found.dir(), proxy, None))?;
        found.named(Gateway::new(config, resources))?;
    }
    // On any port, since a gateway that runs has the config's.
    for (address, setting) in addresses(config) {
        let ip = address.ip();
        found.named(TcpListener::bind((ip, 0)).map_err(|e| cannot_listen(ip, setting, &e)))?;
    }
    Ok(())
}

/// When the file at `path` was put there or changed, in Unix seconds. That is
/// the inode's own time: an unpacked program keeps the modification time that
/// it had in its archive.
fn changed(path: &Path) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).map_or(0, |file| u64::try_from(file.ctime()).unwrap_or(0))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        0
    }
}

/// `wye start`: the gateway in the background, now and at every login. It
/// asks nothing, because `wye stop` undoes all of it.
pub fn start(env: &impl Env) -> Result<Exit, Error> {
    let start = Start::new(env, false)?;
    if start.current {
        say!("Wye runs at {} already.", start.url);
        return Ok(Exit::Done);
    }
    start.run()?;
    say!(
        "Wye runs at {} now, and starts again whenever you log in.",
        start.url
    );
    if start.service.manager == Manager::Systemd {
        say!("It stops when you log out, unless you run `loginctl enable-linger` once.");
    }
    say!("\n{}", places(env));
    say!("`wye run <program>` starts a program through it, as in `wye run claude`.");
    say!("`wye stop` stops it and removes the service.");
    Ok(Exit::Done)
}

/// `wye stop`: the gateway in the background stopped, and its definition
/// removed. The user's files stay.
pub fn stop(env: &impl Env) -> Result<Exit, Error> {
    let service = Service::new(env)?;
    let Some((_, stopping)) = service.installed()? else {
        let url = own_url(env);
        if answers(&url, env).is_ok() {
            return Err(format!(
                "`wye start` didn't start the gateway at {url}. Stop it where you started it"
            )
            .into());
        }
        say!("Wye doesn't run in the background, so there is nothing to stop.");
        return Ok(Exit::Done);
    };
    eprintln!(
        "Stopping the gateway. It waits up to {} for answers in progress.",
        grace(stopping)
    );
    run_all(&service.manager.stop(&uid()?), Duration::ZERO)?;
    std::fs::remove_file(&service.file)
        .map_err(|e| format!("cannot remove {}: {e}", service.show(&service.file)))?;
    say!(
        "Wye is stopped, and won't start at login any more. Your config and logs are still in {}.",
        service.show(files::config_dir(&service.messages))
    );
    Ok(Exit::Done)
}

/// `wye status`: whether the gateway answers, since when, and where its files
/// are; [`Exit::ActOn`] when it doesn't.
pub fn status(env: &impl Env) -> Result<Exit, Error> {
    let url = gateway_url(env);
    let answer = answers(&url, env);
    let exit = if answer.is_ok() {
        Exit::Done
    } else {
        Exit::ActOn
    };
    if env.var("WYE_URL").is_some() {
        match answer {
            Ok(()) => say!("The gateway at {url} answers. $WYE_URL names it."),
            Err(why) => say!("The gateway that $WYE_URL names doesn't answer ({why})."),
        }
        return Ok(exit);
    }
    // In a container there is no service, and everywhere else there may be.
    let service = Service::new(env).ok();
    let installed = service
        .as_ref()
        .is_some_and(|service| matches!(service.installed(), Ok(Some(_))));
    let log = service.map_or(String::new(), |service| messages::tail(&service.messages));
    match (&answer, messages::running(&log)) {
        (Ok(()), Some(gateway)) => {
            let time = lasting(utc::now().saturating_sub(gateway.since));
            say!("Wye {} runs at {url}, for {time} now.", gateway.version);
        }
        (Ok(()), None) => say!("Wye runs at {url}."),
        (Err(why), _) if installed => {
            say!("Wye was started, but doesn't answer ({why}). `wye start` starts it again.");
            if let Some(line) = messages::last(&log) {
                say!("Its last message:\n  {line}");
            }
        }
        (Err(why), _) => {
            say!("Wye isn't running ({why}). `wye start` starts it in the background.");
        }
    }
    say!("\n{}", places(env).trim_end());
    if installed {
        match Start::new(env, true) {
            Ok(start) if start.runs && !start.current => {
                say!(
                    "\nThe program has changed, or the address for Prometheus, or the proxy that \
                     your shell names, or how long the gateway may take to stop. `wye start` \
                     restarts it."
                );
            }
            Ok(_) => {}
            Err(why) if answer.is_ok() => say!(
                "\nThe gateway goes on with the config from before, since this one can't be \
                 used:\n  {why}"
            ),
            Err(why) => say!("\nThe gateway couldn't start again as things are:\n  {why}"),
        }
    }
    Ok(exit)
}

/// The files of the gateway on this machine, a line for each, where its
/// metrics are, and the proxy that it goes through.
fn places(env: &impl Env) -> String {
    let mut out = String::new();
    let mut row = |label: &str, text: String| out.push_str(&format!("  {label:<11}{text}\n"));
    if let Ok(config) = files::in_home(CONFIG_FILE, env) {
        let shown = files::tilde(&config, env);
        row(
            "Config",
            if config.exists() {
                shown
            } else {
                format!("none, so the defaults apply ({shown} would be read)")
            },
        );
    }
    let service = Service::new(env).ok();
    let messages = service.as_ref().map(|service| service.messages.clone());
    for (label, file) in [
        ("Usage log", files::in_home(USAGE_LOG_FILE, env).ok()),
        ("Messages", messages),
    ] {
        let Some(file) = file else { continue };
        if let Ok(found) = std::fs::metadata(&file) {
            let size = file_size(found.len());
            row(label, format!("{} ({size})", files::tilde(&file, env)));
        }
    }
    if let Some(service) = service.filter(|service| service.file.exists()) {
        row("Service", service.show(&service.file));
        if let Some(gateway) = messages::running(&messages::tail(&service.messages)) {
            for (label, text) in [("Metrics", gateway.metrics), ("Proxy", gateway.proxy)] {
                if let Some(text) = text {
                    row(label, text);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What would stop the new gateway is found while the old one still runs.
    #[test]
    fn a_config_the_gateway_would_not_start_with_is_refused() {
        let dir = wye_testkit::TempDir::new("service-check");
        std::fs::write(dir.join("anthropic.key"), "sk-test\n").unwrap();
        std::fs::write(dir.join("otlp.headers"), "api-key=secret\n").unwrap();
        // Whole as PEM, and no certificate inside.
        let ca = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        std::fs::write(dir.join("ca.pem"), ca).unwrap();
        let checked = |server: &str, upstream: &str, telemetry: &str| {
            let text = format!(
                "[server]\n{server}\n[[upstreams]]\nprovider = \"anthropic\"\n{upstream}\n\
                 [telemetry]\notlp_endpoint = \"http://127.0.0.1:4318\"\n{telemetry}\n\
                 [[auth.tokens]]\nname = \"alice\"\nsha256 = \"{:01$}\"\n",
                0, 64
            );
            std::fs::write(dir.join("wye.toml"), text).unwrap();
            let home = dir.display().to_string();
            let found = Found::home(&|name: &str| (name == "WYE_HOME").then(|| home.clone()))?;
            check(&found, None, false)
        };
        let key = "provider_key = { file = \"anthropic.key\" }";
        let headers = "otlp_headers = { file = \"otlp.headers\" }";
        assert_eq!(checked("", key, headers), Ok(()));
        for (server, upstream, telemetry, expected) in [
            // The shell's variables stay in the shell.
            (
                "",
                "provider_key = { env = \"KEY\" }\nheaders = { x-team = { env = \"TEAM\" } }",
                "otlp_headers = { env = \"HEADERS\" }",
                "it needs $HEADERS and $KEY and $TEAM. ",
            ),
            (
                "",
                "provider_key = { file = \"anthropic.key\" }\nca_file = \"ca.pem\"",
                headers,
                "invalid CA certificate",
            ),
            // RFC 5737 keeps this address for examples, so no machine has it.
            (
                "listen = \"192.0.2.1:8080\"",
                key,
                headers,
                "cannot listen on 192.0.2.1: ",
            ),
        ] {
            let why = checked(server, upstream, telemetry).unwrap_err();
            assert!(why.contains(expected), "{why}");
        }
    }

    /// A command may ask for a password, and an identity provider or the
    /// cloud that Wye runs in be out of reach.
    #[test]
    fn others_are_asked_before_a_start_and_not_for_a_look() {
        let dir = wye_testkit::TempDir::new("service-asks");
        let with_config = |text: &str, only_look| {
            let path = dir.join("wye.toml");
            std::fs::write(&path, text).unwrap();
            check(&Found::at(path)?, None, only_look)
        };
        let checked = |command: &str, only_look| {
            let text = format!(
                "[[upstreams]]\nprovider = \"anthropic\"\n\
                 provider_key = {{ command = \"{command}\" }}\n"
            );
            with_config(&text, only_look)
        };
        assert_eq!(checked("touch ran; echo sk-test", true), Ok(()));
        assert!(!dir.join("ran").exists());
        assert_eq!(checked("touch ran; echo sk-test", false), Ok(()));
        assert!(dir.join("ran").exists());
        let why = checked("exit 4", false).unwrap_err();
        let expected = "wye.toml: upstreams \"anthropic\": provider_key: the command failed \
                        (exit status: 4)";
        assert!(why.ends_with(expected), "{why}");

        std::fs::write(dir.join("key"), "sk-test").unwrap();
        let publisher = wye_testkit::jwt::Publisher::of("no keys".to_owned());
        let text = format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = {{ file = \"key\" }}\n\
             [[auth.identity_providers]]\nissuer = \"{}\"\naudience = \"wye\"\n",
            publisher.issuer
        );
        assert_eq!(with_config(&text, true), Ok(()));
        assert_eq!(publisher.reads(), 0);
        let why = with_config(&text, false).unwrap_err();
        assert!(why.contains("/keys: not a JSON Web Key Set: "), "{why}");

        let text = "[[upstreams]]\nprovider = \"vertex\"\n\
                    base_url = \"https://aiplatform.googleapis.com/v1/projects/p/locations/eu\"\n";
        assert_eq!(with_config(text, true), Ok(()));
    }
}
