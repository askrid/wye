//! `wye run <program>`: start a program with the gateway's address.
//!
//! The program's own files don't change, so nothing needs cleaning up. Wye
//! checks that the gateway answers, gives the program the address in the way
//! it takes one, and becomes the program. Signals, the terminal and the exit
//! status are therefore the program's own. When no gateway runs on this
//! machine, Wye offers to start it.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::{BufRead, IsTerminal},
    path::Path,
    process::{Command, Stdio},
};

use gateway_core::{
    config::{is_cleartext_remote, is_loopback_host},
    route::RouteId,
};
use http::Uri;
use serde::Deserialize;
use serde_json::json;

use super::{
    AGENTS_PAGE, Env, Error, Exit,
    args::Parsed,
    client::{accepts, answers, gateway_url, has_keys, on_this_machine},
    files,
    service::Start,
};

/// What Claude Code does at another address than Anthropic's only when it is
/// told to: say what each request is for, and stream a tool's input.
const CLAUDE_SWITCHES: [&str; 2] = [
    "CLAUDE_CODE_GATEWAY_HINT_HEADERS",
    "CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING",
];

/// What sends Claude Code to a cloud provider, whatever address it has.
const CLOUD_SWITCHES: [&str; 6] = [
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_VERTEX",
];

/// What a program without a key sends to a gateway that has one: most don't
/// start without any.
const STAND_IN: &str = "wye-loopback";

/// The variable Codex reads its key from (its `wye` provider's `env_key`).
const CODEX_KEY: &str = "WYE_CODEX_TOKEN";

/// The variable OpenCode reads as one more config file.
const OPENCODE_CONFIG: &str = "OPENCODE_CONFIG_CONTENT";

/// How a program takes the address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Claude,
    Codex,
    Goose,
    Kilo,
    OpenCode,
    /// The variables that the SDKs of Anthropic and OpenAI read. Not every
    /// program does.
    Standard,
}

impl Way {
    /// The way of `program`, a name or a path.
    fn of(program: &str) -> Self {
        match Path::new(program).file_stem().and_then(OsStr::to_str) {
            Some("claude") => Self::Claude,
            Some("codex") => Self::Codex,
            Some("goose") => Self::Goose,
            Some("kilo" | "kilocode") => Self::Kilo,
            Some("opencode") => Self::OpenCode,
            _ => Self::Standard,
        }
    }
}

/// A program, and the gateway it goes through.
#[derive(Debug, Clone)]
struct Launch<'a> {
    program: &'a str,
    args: &'a [&'a str],
    way: Way,
    /// The gateway's base URL.
    gateway: String,
    /// A gateway token, which the program sends in place of its own login
    /// or key.
    token: Option<String>,
    /// Whether it gets the [`STAND_IN`] for a login or key.
    stands_in: bool,
}

impl<'a> Launch<'a> {
    /// The program on the command line, through the gateway that `$WYE_URL`
    /// names or this machine's, with the token in `$WYE_TOKEN`.
    fn new(parsed: &'a Parsed<'_>, env: &impl Env) -> Result<Self, String> {
        let (program, args) = parsed.positional.split_first().ok_or("no program")?;
        let gateway = gateway_url(env);
        // Plain http beyond this machine would carry the gateway token, or
        // the program's own key, in the clear.
        if let Ok(uri) = gateway.parse::<Uri>()
            && is_cleartext_remote(&uri)
        {
            return Err(format!(
                "{gateway} is a remote gateway over plain http; use https"
            ));
        }
        Ok(Self {
            program,
            args,
            way: Way::of(program),
            gateway,
            token: files::caller_token(env)?,
            stands_in: false,
        })
    }

    /// Whether the gateway needs no login or key of the program's for `route`:
    /// it takes a token, or has the provider's key.
    fn needs_no_key(&self, route: RouteId, env: &impl Env) -> bool {
        self.token.is_some() || has_keys(&self.gateway, route, env)
    }

    /// The program's command, with the address and the token.
    fn command(&self, env: &impl Env) -> Result<Command, String> {
        let mut command = Command::new(self.program);
        // The program gets the token its own way below; every tool it runs
        // would inherit this one.
        command.env_remove("WYE_TOKEN");
        command.envs(self.no_proxy(env));
        match self.way {
            Way::Claude => self.claude(&mut command, env),
            Way::Codex => self.codex(&mut command, env),
            Way::OpenCode => self.opencode(&mut command, env)?,
            Way::Goose => self.variables(&mut command, "ANTHROPIC_HOST", env),
            Way::Kilo => {
                // Its daemon keeps the environment it was started with, and
                // would run this session if it's up.
                command.env("KILO_NO_DAEMON", "1");
                self.variables(&mut command, "ANTHROPIC_BASE_URL", env);
            }
            Way::Standard => self.variables(&mut command, "ANTHROPIC_BASE_URL", env),
        }
        command.args(self.args);
        Ok(command)
    }

    /// The address as OpenAI's clients want it.
    fn v1(&self) -> String {
        format!("{}/v1", self.gateway)
    }

    /// `NO_PROXY` with the gateway's host, if the environment names a proxy.
    /// Claude Code, Codex and most others would send the proxy even what is
    /// for this machine, with their login or key in it.
    fn no_proxy(&self, env: &impl Env) -> Vec<(&'static str, String)> {
        // Programs read these in capitals or not.
        const PROXIES: [&str; 6] = [
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "ALL_PROXY",
            "all_proxy",
        ];
        let gateway = self.gateway.parse::<Uri>().ok();
        let host = gateway.as_ref().and_then(Uri::host).unwrap_or_default();
        if !is_loopback_host(host) || PROXIES.iter().all(|name| env.var(name).is_none()) {
            return Vec::new();
        }
        let host = host.trim_matches(['[', ']']);
        [("NO_PROXY", "no_proxy"), ("no_proxy", "NO_PROXY")]
            .into_iter()
            .map(|(name, other)| {
                let own = env.var(name).or_else(|| env.var(other));
                let mut hosts: Vec<&str> = own
                    .iter()
                    .flat_map(|own| own.split([',', ' ']))
                    .filter(|host| !host.is_empty())
                    .collect();
                // `*` means every host, but not to all programs if another
                // name stands beside it.
                if !hosts.contains(&"*") && !hosts.contains(&host) {
                    hosts.push(host);
                }
                (name, hosts.join(","))
            })
            .collect()
    }

    /// Claude Code reads the address from its environment. Its daemon starts
    /// background sessions (`--bg`) without this environment but with
    /// `--settings`, so they have the address too. The token stays out of
    /// them, because other users of the machine can read a command line.
    fn claude(&self, command: &mut Command, env: &impl Env) {
        let mut settings = BTreeMap::from([("ANTHROPIC_BASE_URL", self.gateway.clone())]);
        for switch in CLAUDE_SWITCHES {
            settings.insert(switch, env(switch).unwrap_or_else(|| "1".to_owned()));
        }
        if self.needs_no_key(RouteId::Anthropic, env) {
            settings.extend(CLOUD_SWITCHES.map(|switch| (switch, String::new())));
        }
        if self.stands_in {
            settings.insert("ANTHROPIC_AUTH_TOKEN", STAND_IN.to_owned());
        }
        settings.extend(self.no_proxy(env));
        command
            .arg("--settings")
            .arg(json!({ "env": settings }).to_string())
            .envs(settings);
        if let Some(token) = &self.token {
            command.env("ANTHROPIC_AUTH_TOKEN", token);
            // An API key would be sent too, and take precedence in Claude
            // Code.
            command.env_remove("ANTHROPIC_API_KEY");
        }
    }

    /// Asks Claude Code how it would sign in, which its settings, its login and
    /// the environment decide. An error if it would go past the gateway; else
    /// whether it needs the [`STAND_IN`].
    fn ask_claude(&self, env: &impl Env) -> Result<bool, String> {
        #[derive(Deserialize)]
        struct Status {
            #[serde(rename = "authMethod")]
            method: String,
        }
        let question = Self {
            args: &["auth", "status"],
            ..self.clone()
        };
        let answer = question.command(env)?.stdin(Stdio::null()).output();
        let status = answer
            .ok()
            .and_then(|answer| serde_json::from_slice(&answer.stdout).ok());
        match status.map(|Status { method }| method).as_deref() {
            Some("third_party") => Err(format!(
                "Claude Code is set up to use a cloud provider, as with CLAUDE_CODE_USE_BEDROCK or \
                 CLAUDE_CODE_USE_VERTEX, and would go past Wye. Give the gateway that provider's \
                 key instead: {AGENTS_PAGE}#claude-code"
            )),
            Some("none") => Ok(self.needs_no_key(RouteId::Anthropic, env)),
            _ => Ok(false),
        }
    }

    /// Codex gets a provider of its own, to which it speaks Responses over
    /// HTTP and SSE (no WebSocket transport, no ChatGPT-only headers). A `-c`
    /// option also keeps the session out of Codex's shared background server,
    /// which doesn't know the provider.
    ///
    /// Without a gateway token it sends the caller's `OPENAI_API_KEY`, but
    /// only to a gateway on this machine, so the key never travels to
    /// another. A passthrough gateway forwards it, and one with a provider
    /// key replaces it. Codex wants some key, so without any it sends a
    /// placeholder.
    fn codex(&self, command: &mut Command, env: &impl Env) {
        for (key, value) in [
            ("model_provider", "wye"),
            ("model_providers.wye.name", "Wye"),
            ("model_providers.wye.base_url", &self.v1()),
            ("model_providers.wye.env_key", CODEX_KEY),
            ("model_providers.wye.wire_api", "responses"),
        ] {
            // A TOML basic string, as Codex parses `-c` values.
            command.arg("-c").arg(format!("{key}={}", json!(value)));
        }
        let own_key = || {
            env.var("OPENAI_API_KEY")
                .filter(|_| on_this_machine(&self.gateway))
        };
        let key = self.token.clone().or_else(own_key);
        command.env(CODEX_KEY, key.as_deref().unwrap_or(STAND_IN));
    }

    /// OpenCode merges a config in a variable with its files. Its background
    /// server keeps the environment of the session that started it, so this
    /// session gets a server of its own.
    fn opencode(&self, command: &mut Command, env: &impl Env) -> Result<(), String> {
        let mut settings = BTreeMap::from([("baseURL", self.v1())]);
        if let Some(token) = &self.token {
            settings.insert("apiKey", token.clone());
        }
        let provider = json!({ "settings": settings });
        let config = json!({ "providers": { "anthropic": provider, "openai": provider } });
        let config = config.to_string();
        if env.var(OPENCODE_CONFIG).is_some_and(|own| own != config) {
            return Err(format!(
                "{OPENCODE_CONFIG} is set already; put the gateway's address in it, as in \
                 {AGENTS_PAGE}#opencode, and start opencode without wye"
            ));
        }
        command.arg("--standalone").env(OPENCODE_CONFIG, config);
        Ok(())
    }

    /// Any other program gets the address in `anthropic` and
    /// `OPENAI_BASE_URL`, and a gateway token in the variables for the keys.
    /// Without a token, a missing key is the [`STAND_IN`] if the gateway has
    /// the provider's.
    fn variables(&self, command: &mut Command, anthropic: &str, env: &impl Env) {
        command.env(anthropic, &self.gateway);
        command.env("OPENAI_BASE_URL", self.v1());
        if let Some(token) = &self.token {
            command.env("ANTHROPIC_API_KEY", token);
            command.env("OPENAI_API_KEY", token);
            // It would be sent too, and the gateway reads it first.
            command.env_remove("ANTHROPIC_AUTH_TOKEN");
            return;
        }
        let has = |name| env.var(name).is_some();
        for (route, key, has_own) in [
            (
                RouteId::Anthropic,
                "ANTHROPIC_API_KEY",
                has("ANTHROPIC_API_KEY") || has("ANTHROPIC_AUTH_TOKEN"),
            ),
            (RouteId::OpenAi, "OPENAI_API_KEY", has("OPENAI_API_KEY")),
        ] {
            if !has_own && has_keys(&self.gateway, route, env) {
                command.env(key, STAND_IN);
            }
        }
    }
}

/// `wye run`: the program, started as the module docs describe. On Unix this
/// returns only if the program can't start; elsewhere the process exits with
/// the program's status.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Result<Exit, Error> {
    let mut launch = Launch::new(parsed, env)?;
    let mut command = launch.command(env)?;
    if let Err(why) = answers(&launch.gateway, env) {
        if env.var("WYE_URL").is_some() {
            return Err(format!("the gateway that $WYE_URL names doesn't answer ({why})").into());
        }
        offer_to_start(&why, env)?;
    }
    if let Some(token) = &launch.token
        && !accepts(&launch.gateway, token, env)?
    {
        return Err(format!(
            "the gateway at {} doesn't accept the token in $WYE_TOKEN. Whoever runs it can make \
             you a new one",
            launch.gateway
        )
        .into());
    }
    if launch.way == Way::Claude && launch.token.is_none() {
        launch.stands_in = launch.ask_claude(env)?;
        command = launch.command(env)?;
    }
    let program = launch.program;
    if launch.way == Way::Standard {
        eprintln!(
            "wye: {program} gets the address in ANTHROPIC_BASE_URL and OPENAI_BASE_URL. If it \
             reads neither, put the address in its own settings: {AGENTS_PAGE}"
        );
    }
    let cannot_run = |e: std::io::Error| format!("cannot run {program}: {e}");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Only returns on failure.
        Err(cannot_run(command.exec()).into())
    }
    #[cfg(not(unix))]
    {
        let status = command.status().map_err(cannot_run)?;
        std::process::exit(status.code().unwrap_or(1))
    }
}

/// Starts the gateway on this machine, where none answers, if the user agrees.
fn offer_to_start(why: &str, env: &impl Env) -> Result<(), Error> {
    let input = std::io::stdin();
    if !input.is_terminal() || !std::io::stderr().is_terminal() {
        return Err(format!(
            "Wye isn't running ({why}). `wye start` starts it in the background, and \
             `wye serve` in a terminal"
        )
        .into());
    }
    // What would keep it from starting comes before the question.
    let start = Start::new(env, false)?;
    let question = "Wye isn't running. Start it in the background, now and at every login?";
    if !ask(&mut input.lock(), question)? {
        return Err(
            "a program needs a gateway to go through. `wye serve` runs one in a terminal, \
             for as long as that is open"
                .into(),
        );
    }
    start.run()?;
    eprintln!(
        "Wye runs at {}. `wye status` shows where its files are, and `wye stop` stops it.",
        start.url
    );
    Ok(())
}

/// Asks `question` until `input` has an answer, where Enter is a yes. Another
/// line, such as a command pasted along with this one, is none. The end of
/// the input is a no.
fn ask(input: &mut impl BufRead, question: &str) -> Result<bool, String> {
    loop {
        eprint!("{question} [Y/n] ");
        let mut answer = String::new();
        if input.read_line(&mut answer).map_err(|e| e.to_string())? == 0 {
            eprintln!();
            return Ok(false);
        }
        match answer.trim().to_ascii_lowercase().as_str() {
            "" | "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::cli::args;

    /// What `wye run <line>` starts with `env`: the arguments, and the
    /// variables it sets, or removes where there is no value.
    #[derive(Debug)]
    struct Started {
        args: Vec<String>,
        vars: BTreeMap<String, Option<String>>,
    }

    fn start(line: &[&str], env: impl Env) -> Result<Started, String> {
        let (run, _) = args::Command::find(&["run"]).unwrap();
        let parsed = run.parse(line).unwrap();
        let command = Launch::new(&parsed, &env)?.command(&env)?;
        let text = |s: &OsStr| s.to_str().unwrap().to_owned();
        Ok(Started {
            args: command.get_args().map(text).collect(),
            vars: command
                .get_envs()
                .map(|(name, value)| (text(name), value.map(text)))
                .collect(),
        })
    }

    /// The variable `name` that the program gets.
    fn var(started: &Started, name: &str) -> Option<String> {
        started.vars.get(name).cloned().flatten()
    }

    /// The gateway of this machine's config is found, whatever else is wrong
    /// with the config: another version may have started it.
    #[test]
    fn the_address_is_the_one_in_the_config() {
        let dir = wye_testkit::TempDir::new("run-address");
        let home = dir.display().to_string();
        let env = |name: &str| (name == "WYE_HOME").then(|| home.clone());
        for (config, address) in [
            (
                "[server]\nlisten = \"0.0.0.0:8080\"",
                "http://127.0.0.1:8080",
            ),
            (
                "[server]\nlisten = \"127.0.0.1:81\"\n[old]\nx = 1",
                "http://127.0.0.1:81",
            ),
            ("[server]\ndrain_delay = \"1s\"", "http://127.0.0.1:9930"),
            ("not a config", "http://127.0.0.1:9930"),
        ] {
            std::fs::write(dir.join("wye.toml"), config).unwrap();
            let app = start(&["app"], env).unwrap();
            assert_eq!(var(&app, "ANTHROPIC_BASE_URL").unwrap(), address);
        }
    }

    /// An environment of these variables.
    fn env(vars: &[(&str, &str)]) -> impl Env {
        move |name: &str| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn another_gateway_is_named_by_the_environment_and_a_remote_one_is_https() {
        let set = env(&[
            ("WYE_URL", "http://localhost:9000/"),
            ("WYE_TOKEN", "from-env"),
        ]);
        let app = start(&["app"], &set).unwrap();
        assert_eq!(
            var(&app, "ANTHROPIC_BASE_URL").unwrap(),
            "http://localhost:9000"
        );
        assert_eq!(var(&app, "ANTHROPIC_API_KEY").unwrap(), "from-env");

        let remote = start(&["app"], env(&[("WYE_URL", "http://gw.example.com:8080")]));
        assert!(remote.unwrap_err().contains("plain http"));
        assert!(start(&["app"], env(&[("WYE_URL", "http://[::1]:8080")])).is_ok());
        let empty = start(&["app"], env(&[("WYE_TOKEN", "")]));
        assert!(empty.unwrap_err().contains("empty"));
        let app = start(&["app"], env(&[])).unwrap();
        assert_eq!(
            var(&app, "ANTHROPIC_BASE_URL").unwrap(),
            "http://127.0.0.1:9930"
        );
    }

    #[test]
    fn a_question_is_asked_until_it_is_answered() {
        for (lines, yes) in [
            ("\n", true),
            ("y\n", true),
            ("Yes\n", true),
            ("n\n", false),
            (" NO \n", false),
            // A pasted command is no answer.
            ("wye run claude\nn\n", false),
            // Ctrl-D.
            ("", false),
            ("wye run claude", false),
        ] {
            let mut input = lines.as_bytes();
            assert_eq!(ask(&mut input, "Start it?"), Ok(yes), "{lines:?}");
            assert!(input.is_empty(), "{lines:?}");
        }
        let mut two = "y\nn\n".as_bytes();
        assert_eq!(ask(&mut two, "Start it?"), Ok(true));
        assert_eq!(two, b"n\n", "what follows the answer is left alone");
    }

    /// The variables that Claude Code gets in its settings.
    fn settings(claude: &Started) -> BTreeMap<String, Option<String>> {
        #[derive(Deserialize)]
        struct Settings {
            env: BTreeMap<String, Option<String>>,
        }
        assert_eq!(claude.args[0], "--settings");
        serde_json::from_str::<Settings>(&claude.args[1])
            .unwrap()
            .env
    }

    #[test]
    fn claude_gets_the_address_in_its_settings_too() {
        let claude = start(
            &["/opt/bin/claude", "-p", "fix tests"],
            env(&[("WYE_URL", "https://gw"), ("WYE_TOKEN", "tok")]),
        )
        .unwrap();
        assert_eq!(claude.args[2..], ["-p", "fix tests"]);
        let named = |vars: &[(&str, Option<&str>)]| {
            let owned = |(name, value): &(&str, Option<&str>)| {
                ((*name).to_owned(), value.map(str::to_owned))
            };
            vars.iter().map(owned).collect::<BTreeMap<_, _>>()
        };
        let mut expected = named(&[
            ("ANTHROPIC_BASE_URL", Some("https://gw")),
            ("CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING", Some("1")),
            ("CLAUDE_CODE_GATEWAY_HINT_HEADERS", Some("1")),
        ]);
        expected.extend(named(&CLOUD_SWITCHES.map(|switch| (switch, Some("")))));
        assert_eq!(settings(&claude), expected);
        // The token isn't on the command line.
        expected.extend(named(&[
            ("ANTHROPIC_API_KEY", None),
            ("ANTHROPIC_AUTH_TOKEN", Some("tok")),
            ("WYE_TOKEN", None),
        ]));
        assert_eq!(claude.vars, expected);
        // The caller's own switch stays, and without a token their login.
        let own = start(
            &["claude"],
            env(&[("CLAUDE_CODE_GATEWAY_HINT_HEADERS", "0")]),
        )
        .unwrap();
        assert_eq!(var(&own, "CLAUDE_CODE_GATEWAY_HINT_HEADERS").unwrap(), "0");
        assert!(own.args[1].contains(r#""CLAUDE_CODE_GATEWAY_HINT_HEADERS":"0""#));
        assert!(!own.vars.contains_key("ANTHROPIC_API_KEY"));
    }

    /// Where the gateway has the key, its owner has decided who gets the
    /// requests. Claude Code's own way to a cloud provider would lead past it.
    #[test]
    fn claudes_cloud_provider_is_turned_off_for_a_gateway_with_a_key() {
        let dir = wye_testkit::TempDir::new("run-cloud");
        let home = dir.display().to_string();
        let entry = |provider: &str, key: &str| {
            format!("[[upstreams]]\nprovider = \"{provider}\"\nprovider_key = {key}\n")
        };
        let (own, callers) = ("{ env = \"KEY\" }", "\"caller\"");
        let haiku = |entry: String| format!("{entry}models = [\"claude-haiku-*\"]\n");
        let elsewhere = ("WYE_URL", "http://127.0.0.1:9000");
        for (config, vars, off) in [
            (entry("anthropic", own), vec![], true),
            // The gateway that answers has read the config all the same.
            (
                entry("anthropic", own),
                vec![("WYE_CONFIG", "of-0.2.toml")],
                true,
            ),
            (entry("anthropic", callers), vec![], false),
            // The caller's login still matters for some of the models.
            (
                entry("anthropic", own) + "id = \"b\"\n" + &haiku(entry("anthropic", callers)),
                vec![],
                false,
            ),
            (entry("openai", own), vec![], false),
            ("not a config".to_owned(), vec![], false),
            // That config says nothing about another gateway.
            (entry("anthropic", own), vec![elsewhere], false),
            (
                entry("anthropic", callers),
                vec![elsewhere, ("WYE_TOKEN", "tok")],
                true,
            ),
        ] {
            std::fs::write(dir.join("wye.toml"), &config).unwrap();
            let vars = [&vars[..], &[("WYE_HOME", &*home)]].concat();
            let claude = start(&["claude"], env(&vars)).unwrap();
            for switch in CLOUD_SWITCHES {
                let off = off.then(|| Some(String::new()));
                assert_eq!(settings(&claude).get(switch), off.as_ref(), "{config}");
                assert_eq!(claude.vars.get(switch), off.as_ref(), "{config}");
            }
        }
    }

    /// They would get what is for the gateway, with the caller's key in it.
    #[test]
    fn a_company_proxy_is_kept_out_of_the_way_to_the_gateway() {
        let proxy = ("HTTPS_PROXY", "http://proxy.example:3128");
        let lists = |vars: &[(&str, &str)]| {
            let app = start(&["app"], env(vars)).unwrap();
            (var(&app, "NO_PROXY"), var(&app, "no_proxy"))
        };
        let both = |upper: &str, lower: &str| (Some(upper.to_owned()), Some(lower.to_owned()));
        for (vars, expected) in [
            (vec![proxy], both("127.0.0.1", "127.0.0.1")),
            (
                vec![("http_proxy", "http://proxy.example:3128")],
                both("127.0.0.1", "127.0.0.1"),
            ),
            // One of the two may be all there is, and each may differ.
            (
                vec![proxy, ("no_proxy", ".corp.example, 10.0.0.0/8")],
                both(
                    ".corp.example,10.0.0.0/8,127.0.0.1",
                    ".corp.example,10.0.0.0/8,127.0.0.1",
                ),
            ),
            (
                vec![
                    proxy,
                    ("NO_PROXY", "*"),
                    ("no_proxy", "127.0.0.1,a.example"),
                ],
                both("*", "127.0.0.1,a.example"),
            ),
            (
                vec![proxy, ("WYE_URL", "http://[::1]:9930")],
                both("::1", "::1"),
            ),
            // Nothing changes without a proxy, or for a gateway that may be
            // behind one.
            (vec![("NO_PROXY", ".corp.example")], (None, None)),
            (vec![proxy, ("WYE_URL", "https://gw.example")], (None, None)),
        ] {
            assert_eq!(lists(&vars), expected, "{vars:?}");
        }
        // Claude Code's background sessions have only its settings.
        let claude = start(&["claude"], env(&[proxy])).unwrap();
        assert!(
            claude.args[1].contains(r#""NO_PROXY":"127.0.0.1","no_proxy":"127.0.0.1""#),
            "{}",
            claude.args[1]
        );
    }

    #[test]
    fn codex_gets_a_provider_of_its_own() {
        let codex = start(
            &["codex", "exec", "fix"],
            env(&[("WYE_URL", "http://localhost:9000")]),
        )
        .unwrap();
        assert_eq!(
            codex.args,
            [
                "-c",
                r#"model_provider="wye""#,
                "-c",
                r#"model_providers.wye.name="Wye""#,
                "-c",
                r#"model_providers.wye.base_url="http://localhost:9000/v1""#,
                "-c",
                r#"model_providers.wye.env_key="WYE_CODEX_TOKEN""#,
                "-c",
                r#"model_providers.wye.wire_api="responses""#,
                "exec",
                "fix",
            ]
        );
    }

    #[test]
    fn codex_sends_the_callers_openai_key_only_to_this_machine() {
        let key = |url: &str, vars: &[(&str, &str)]| {
            let vars = [&[("WYE_URL", url)], vars].concat();
            let codex = start(&["codex"], env(&vars)).unwrap();
            var(&codex, "WYE_CODEX_TOKEN").unwrap()
        };
        let own = ("OPENAI_API_KEY", "sk-mine");
        let here = "http://127.0.0.1:9930";
        assert_eq!(key(here, &[own]), "sk-mine");
        assert_eq!(key(here, &[own, ("WYE_TOKEN", "tok")]), "tok");
        assert_eq!(key(here, &[("OPENAI_API_KEY", "")]), "wye-loopback");
        assert_eq!(key("https://gw.example.com", &[own]), "wye-loopback");
    }

    #[test]
    fn opencode_gets_a_config_and_a_server_of_its_own() {
        let opencode = start(&["opencode", "run", "fix"], env(&[])).unwrap();
        assert_eq!(opencode.args, ["--standalone", "run", "fix"]);
        let config = var(&opencode, OPENCODE_CONFIG).unwrap();
        assert_eq!(
            config,
            r#"{"providers":{"anthropic":{"settings":{"baseURL":"http://127.0.0.1:9930/v1"}},"openai":{"settings":{"baseURL":"http://127.0.0.1:9930/v1"}}}}"#
        );
        let with_token = start(&["opencode"], env(&[("WYE_TOKEN", "tok")])).unwrap();
        let config_with_token = var(&with_token, OPENCODE_CONFIG).unwrap();
        assert!(config_with_token.contains(r#""apiKey":"tok""#));
        // The caller's own would be lost. A session inside a session has
        // this one already.
        let own = env(&[(OPENCODE_CONFIG, r#"{"permission":{"bash":"deny"}}"#)]);
        let refused = start(&["opencode"], own).unwrap_err();
        assert!(refused.contains("is set already"), "{refused}");
        assert!(start(&["opencode"], env(&[(OPENCODE_CONFIG, &config)])).is_ok());
    }

    #[test]
    fn other_programs_get_the_standard_variables() {
        let app = start(&["python3", "app.py"], env(&[])).unwrap();
        assert_eq!(app.args, ["app.py"]);
        assert_eq!(
            var(&app, "ANTHROPIC_BASE_URL").unwrap(),
            "http://127.0.0.1:9930"
        );
        assert_eq!(
            var(&app, "OPENAI_BASE_URL").unwrap(),
            "http://127.0.0.1:9930/v1"
        );
        // Without a gateway token the program's own keys stay.
        assert!(!app.vars.contains_key("OPENAI_API_KEY"));

        let goose = start(&["goose"], env(&[("WYE_TOKEN", "tok")])).unwrap();
        assert_eq!(
            var(&goose, "ANTHROPIC_HOST").unwrap(),
            "http://127.0.0.1:9930"
        );
        for key in ["ANTHROPIC_API_KEY", "OPENAI_API_KEY"] {
            assert_eq!(var(&goose, key).unwrap(), "tok");
        }
        assert_eq!(goose.vars.get("ANTHROPIC_AUTH_TOKEN"), Some(&None));

        // Kilo's daemon would run the session without the address.
        let kilo = start(&["kilo"], env(&[])).unwrap();
        assert_eq!(var(&kilo, "KILO_NO_DAEMON").unwrap(), "1");
        assert_eq!(
            var(&kilo, "ANTHROPIC_BASE_URL").unwrap(),
            "http://127.0.0.1:9930"
        );
    }

    #[test]
    fn a_program_without_a_key_gets_a_stand_in_for_a_gateway_with_one() {
        let dir = wye_testkit::TempDir::new("run-keyless");
        let home = dir.display().to_string();
        let keys = |holds: &str, vars: &[(&str, &str)]| {
            let entry = |provider: &str| {
                let own = if holds == provider {
                    "{ env = \"KEY\" }"
                } else {
                    "\"caller\""
                };
                format!("[[upstreams]]\nprovider = \"{provider}\"\nprovider_key = {own}\n")
            };
            std::fs::write(dir.join("wye.toml"), entry("anthropic") + &entry("openai")).unwrap();
            let app = start(&["aider"], env(&[vars, &[("WYE_HOME", &*home)]].concat())).unwrap();
            ["ANTHROPIC_API_KEY", "OPENAI_API_KEY"].map(|name| app.vars.get(name).cloned())
        };
        let gets = |key: &str| Some(Some(key.to_owned()));
        assert_eq!(keys("anthropic", &[]), [gets(STAND_IN), None]);
        assert_eq!(keys("openai", &[]), [None, gets(STAND_IN)]);
        let token = keys("anthropic", &[("WYE_TOKEN", "tok")]);
        assert_eq!(token, [gets("tok"), gets("tok")]);
        // One of its own stays, and so does what is for another gateway.
        for (holds, name) in [
            ("anthropic", "ANTHROPIC_API_KEY"),
            ("anthropic", "ANTHROPIC_AUTH_TOKEN"),
            ("openai", "OPENAI_API_KEY"),
            ("openai", "WYE_URL"),
        ] {
            assert_eq!(keys(holds, &[(name, "http://127.0.0.1:9")]), [None, None]);
        }
    }
}
