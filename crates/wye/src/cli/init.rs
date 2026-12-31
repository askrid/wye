//! `wye init`: writes a minimal working config and sample policy tests, so a
//! first run needs no example files and no reading.
//!
//! The config is validated before it is written, an existing file is never
//! overwritten, and the next commands are printed.

use std::path::{Path, PathBuf};

use gateway_core::config::Config;

use super::{
    AGENTS_PAGE, Env, Error, Exit, REPO_AT_RELEASE,
    args::Parsed,
    files::{self, POLICY_TESTS_DIR, SIGNING_KEY_FILE},
    text::plural,
    token, write_new,
};

/// A provider `wye init` writes an upstream for.
#[derive(Debug, PartialEq, Eq)]
pub struct Provider {
    /// Its name in the config, and after `--provider-key`.
    name: &'static str,
    /// Its name in a sentence.
    label: &'static str,
    /// The variable a shared gateway reads its API key from.
    key_variable: &'static str,
    /// The file a gateway on one machine reads its API key from, next to the
    /// config, so a background service finds it too.
    key_file: &'static str,
    /// An agent that calls it, for the next steps.
    agent: &'static str,
    /// A request for each of its APIs.
    requests: &'static [Request],
}

/// A request one of the policy tests sends.
#[derive(Debug, PartialEq, Eq)]
struct Request {
    /// The policy test's name.
    name: &'static str,
    /// The API it is for.
    api: &'static str,
    endpoint: &'static str,
    body: &'static str,
}

static PROVIDERS: [Provider; 2] = [
    Provider {
        name: "anthropic",
        label: "Anthropic",
        key_variable: "ANTHROPIC_API_KEY",
        key_file: "anthropic.key",
        agent: "claude",
        requests: &[Request {
            name: "messages",
            api: "Anthropic Messages",
            endpoint: "/v1/messages",
            body: "{\"model\":\"claude-sonnet-5-6\",\"max_tokens\":1024,\
                   \"messages\":[{\"role\":\"user\",\"content\":\"Hello\"}]}\n",
        }],
    },
    Provider {
        name: "openai",
        label: "OpenAI",
        key_variable: "OPENAI_API_KEY",
        key_file: "openai.key",
        agent: "codex",
        requests: &[
            Request {
                name: "responses",
                api: "OpenAI Responses",
                endpoint: "/v1/responses",
                body: "{\"model\":\"gpt-5.5\",\"max_output_tokens\":1024,\
                       \"input\":\"Hello\"}\n",
            },
            Request {
                name: "chat-completions",
                api: "OpenAI Chat Completions",
                endpoint: "/v1/chat/completions",
                body: "{\"model\":\"gpt-5.5\",\"max_completion_tokens\":1024,\
                       \"messages\":[{\"role\":\"user\",\"content\":\"Hello\"}]}\n",
            },
        ],
    },
];

/// What `wye init` writes, and where.
#[derive(Debug, PartialEq, Eq)]
pub struct InitOptions {
    /// Other machines can reach the gateway: it listens on all interfaces,
    /// asks for gateway tokens (`[auth]`), and reads the provider keys from
    /// its environment.
    pub shared: bool,
    /// The providers whose API keys the gateway holds, the only ones in the
    /// config. Without any, it has them all, and each caller's own login or
    /// API key goes through.
    pub keys: Vec<&'static Provider>,
    /// The config to create (`-c`).
    pub config: PathBuf,
    /// The config later commands read without `-c`
    /// ([`files::default_config`]).
    pub found: Option<PathBuf>,
    /// Wye's home directory, where `--shared` keeps the signing key.
    pub home: Option<PathBuf>,
}

/// A policy test `init` writes: a request body, and the decision it expects
/// from the config `init` writes beside it.
#[derive(Debug)]
pub struct Sample {
    /// The case's name: `<name>.json` and `<name>.expect.toml`.
    pub name: &'static str,
    /// The request body: `<name>.json`.
    pub request: &'static str,
    /// The decision it expects: `<name>.expect.toml`.
    pub expect: String,
}

impl InitOptions {
    /// The providers the config gets an upstream for.
    fn providers(&self) -> impl Iterator<Item = &'static Provider> {
        PROVIDERS
            .iter()
            .filter(|p| self.keys.is_empty() || self.keys.contains(p))
    }

    /// The config text, validated; `public_key` is the signing key's public
    /// half, for `--shared`.
    pub fn config(&self, public_key: &str) -> Result<String, String> {
        let mut text = format!(
            "# Written by `wye init`. Every field, with its default and limits:\n\
             # {REPO_AT_RELEASE}/examples/wye.toml\n\n"
        );
        // A gateway on one machine listens where it does by default,
        // 127.0.0.1:8080, and each upstream is at its provider's own API by
        // default.
        text.push_str(if self.shared {
            "[server]\nlisten = \"0.0.0.0:8080\"\n"
        } else if self.keys.is_empty() {
            "# Each caller's own login or API key goes on to the provider. That works\n\
             # on one machine only, without [auth].\n"
        } else {
            "# Each API key is read at startup from a file next to this config.\n"
        });
        for provider in self.providers() {
            let credential = if self.shared {
                format!("provider_key = {{ env = \"{}\" }}", provider.key_variable)
            } else if self.keys.is_empty() {
                "forward_caller_credential = true".to_owned()
            } else {
                format!("provider_key = {{ file = \"{}\" }}", provider.key_file)
            };
            text.push_str(&format!(
                "\n[[upstreams]]\nprovider = \"{}\"\n{credential}\n",
                provider.name
            ));
        }
        if self.shared {
            text.push_str(&format!(
                "\n# Gateway tokens: `wye token issue <name>` signs one with the key whose\n\
                 # public half is below. Give each gateway its own audience.\n\
                 [auth]\naudience = \"wye\"\nsigning_keys = [\"{public_key}\"]\n"
            ));
        }
        Config::from_toml_str(&text).map_err(|e| e.to_string())?;
        Ok(text)
    }

    /// The policy tests written next to the config: each passes against
    /// [`config`](Self::config), and a config change that alters its
    /// decision fails `wye policy-test`.
    pub fn samples(&self) -> Vec<Sample> {
        let token = if self.shared {
            "\n# The claims of the caller's gateway token. A token itself would expire.\n\
             [token]\nsubject = \"alice\"\n"
        } else {
            ""
        };
        let requests: Vec<_> = self.providers().flat_map(|p| p.requests).collect();
        let mut samples: Vec<_> = requests
            .iter()
            .map(|request| Sample {
                name: request.name,
                request: request.body,
                expect: format!(
                    "# What the gateway should do with the {} request in\n\
                     # {}.json. `wye policy-test` checks it.\n\
                     decision = \"forward\"\nendpoint = \"{}\"\n{token}",
                    request.api, request.name, request.endpoint
                ),
            })
            .collect();
        if let Some(request) = requests.first().filter(|_| self.shared) {
            samples.push(Sample {
                name: "no-token",
                request: request.body,
                expect: format!(
                    "# Without a gateway token, nothing gets through.\n\
                     decision = \"refuse\"\nstatus = 401\nerror = \"authentication_error\"\n\
                     endpoint = \"{}\"\n",
                    request.endpoint
                ),
            });
        }
        samples
    }

    /// Where `--shared` keeps the signing key.
    fn key_path(&self) -> Result<PathBuf, String> {
        self.home
            .as_ref()
            .map(|home| home.join(SIGNING_KEY_FILE))
            .ok_or_else(|| "no home directory for the signing key: set WYE_HOME".to_owned())
    }

    /// ` -c <config>` when the default lookup would not find the config.
    fn config_flag(&self) -> String {
        if self.found.as_ref() == Some(&self.config) {
            String::new()
        } else {
            format!(" -c {}", self.config.display())
        }
    }

    /// Where the sample policy tests go: next to the config, where
    /// `wye policy-test` looks.
    fn tests_dir(&self) -> PathBuf {
        files::config_dir(&self.config).join(POLICY_TESTS_DIR)
    }

    /// What to run next: each step's words, and its command, if any.
    pub fn next_steps(&self, show: impl Fn(&Path) -> String) -> String {
        let c = self.config_flag();
        let dir = files::config_dir(&self.config);
        // One phrase for each key the gateway holds, in a sentence.
        let keys = |phrase: &dyn Fn(&Provider) -> String| {
            let phrases: Vec<_> = self.providers().map(phrase).collect();
            phrases.join(" and ")
        };
        let mut steps: Vec<(String, Option<String>)> = vec![];
        if self.shared {
            let keys = keys(&|p| p.key_variable.to_owned());
            steps.push((format!("Set {keys} where the gateway runs."), None));
            steps.push((
                "Check the config's secrets, files, and upstreams:".to_owned(),
                Some(format!("wye doctor{c}")),
            ));
            steps.push((
                "Issue a gateway token for each person or service:".to_owned(),
                Some(format!("wye token issue alice{c} --out alice.token")),
            ));
            // Whoever holds the key mints tokens, which cannot be revoked
            // one by one.
            let key = self.key_path().map_or_else(
                |_| "The signing key".to_owned(),
                |key| format!("The signing key, {},", show(&key)),
            );
            steps.push((
                format!(
                    "{key} issues gateway tokens, and `wye serve` never reads it: keep it \
                     off the hosts that serve (move it, if this is one), with whoever \
                     issues tokens."
                ),
                None,
            ));
            steps.push((
                "Deploy it:".to_owned(),
                Some("https://askrid.github.io/wye/docs/server/".to_owned()),
            ));
        } else {
            if !self.keys.is_empty() {
                let keys = keys(&|p| {
                    format!(
                        "your {} API key in {}",
                        p.label,
                        show(&dir.join(p.key_file))
                    )
                });
                steps.push((
                    format!("Put {keys}, readable only by you (chmod 600)."),
                    None,
                ));
            }
            // Install checks the config as the service will start it.
            steps.push((
                "Run the gateway in the background, now and at every login (it checks \
                 the config, shows what it sets up, and asks first; or run `wye serve` \
                 in a terminal):"
                    .to_owned(),
                Some(format!("wye service install{c}")),
            ));
            let start = if self.keys.is_empty() {
                "Start your agent through it. Its own login or API key goes through, but \
                 an exported ANTHROPIC_API_KEY takes over from a Claude login and bills \
                 the API, and Codex needs OPENAI_API_KEY in place of a ChatGPT login:"
            } else {
                "Start your agent through it:"
            };
            let agent = self
                .providers()
                .next()
                .map(|p| format!("wye run {}", p.agent));
            steps.push((start.to_owned(), agent));
            steps.push((
                "For other agents, or to send every session through it:".to_owned(),
                Some(AGENTS_PAGE.to_owned()),
            ));
            steps.push((
                "See what it recorded:".to_owned(),
                Some("wye report".to_owned()),
            ));
        }
        let mut out = "Next:\n".to_owned();
        for (i, (words, command)) in steps.iter().enumerate() {
            // Words wrap under themselves; a command stays on one line, so
            // it can be copied.
            let wrapped = super::text::wrap(words, 5);
            out.push_str(&format!("  {}. {}", i + 1, wrapped.trim_start()));
            if let Some(command) = command {
                out.push_str(&format!("     {command}\n"));
            }
        }
        out
    }
}

/// `wye init`: what the options ask for, written; what it wrote, and what
/// to run next, are messages: its result is the files.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Result<Exit, Error> {
    let shared = parsed.flag("shared");
    let keys: Vec<_> = parsed
        .values("provider-key")
        .into_iter()
        .map(provider)
        .collect::<Result<_, _>>()
        .map_err(Error::Usage)?;
    if shared && keys.is_empty() {
        return Err(Error::Usage(
            "--shared needs --provider-key anthropic, --provider-key openai or both, since \
             a shared gateway sends an API key of its own to the provider"
                .to_owned(),
        ));
    }
    let found = files::default_config(env);
    let config = match (parsed.value("config"), &found) {
        (Some(config), _) => PathBuf::from(config),
        (None, Some(found)) => found.clone(),
        (None, None) => return Err("no home directory: pass -c <path>".into()),
    };
    super::tell(&init(
        &InitOptions {
            shared,
            keys,
            config,
            found,
            home: files::home(env),
        },
        env,
    )?);
    Ok(Exit::Done)
}

/// The provider `--provider-key` names.
fn provider(name: &str) -> Result<&'static Provider, String> {
    PROVIDERS.iter().find(|p| p.name == name).ok_or_else(|| {
        format!(
            "--provider-key takes anthropic or openai, not {name}; how to add another \
             provider to the config: https://askrid.github.io/wye/docs/providers/"
        )
    })
}

/// Writes the starter config to `options.config`, never over an existing file
/// (or through a symlink); with `--shared`, also the signing key, unless one is
/// there to reuse; then the sample policy tests, keeping any that exist.
pub fn init(options: &InitOptions, env: &impl Env) -> Result<String, String> {
    let show = |path: &Path| files::tilde(path, env);
    let path = &options.config;
    // Checked first so a refused run creates no key; `create_new` below
    // still refuses a file that appears in between.
    if path.symlink_metadata().is_ok() {
        return Err(format!(
            "{} exists; choose another path with -c",
            show(path)
        ));
    }
    let mut wrote_key = None;
    let public_key = if options.shared {
        let path = options.key_path()?;
        let (key, created) = token::signing_key(&path)?;
        if created {
            wrote_key = Some(path);
        }
        token::public_key(&key)
    } else {
        String::new()
    };
    let text = options.config(&public_key)?;
    write_new(path, &text, false, "-c", &show)?;
    let mut done = format!("Wrote {}", show(path));
    if let Some(key) = wrote_key {
        done.push_str(&format!(
            ", and the signing key {} (keep it out of Git)",
            show(&key)
        ));
    }
    let dir = options.tests_dir();
    let (wrote, kept) = write_samples(&dir, &options.samples(), &show)?;
    if !wrote.is_empty() {
        done.push_str(&format!(
            "\nWrote {} in {}, for `wye policy-test{}`",
            plural(wrote.len() as u64, "policy test", "policy tests"),
            show(&dir),
            options.config_flag()
        ));
    }
    if !kept.is_empty() {
        done.push_str(&format!(
            "\nKept the policy tests in {} that exist: {}",
            show(&dir),
            kept.join(", ")
        ));
    }
    Ok(format!("{done}\n{}", options.next_steps(show)))
}

/// Writes the samples to `dir`, keeping every case of which a file exists;
/// the names written, and those kept.
fn write_samples(
    dir: &Path,
    samples: &[Sample],
    show: &impl Fn(&Path) -> String,
) -> Result<(Vec<&'static str>, Vec<&'static str>), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", show(dir)))?;
    let (mut wrote, mut kept) = (Vec::new(), Vec::new());
    for sample in samples {
        let request = dir.join(format!("{}.json", sample.name));
        let expect = dir.join(format!("{}.expect.toml", sample.name));
        // A request beside another's expectation would test something else.
        if request.symlink_metadata().is_ok() || expect.symlink_metadata().is_ok() {
            kept.push(sample.name);
            continue;
        }
        write_new(&request, sample.request, false, "-c", show)?;
        write_new(&expect, &sample.expect, false, "-c", show)?;
        wrote.push(sample.name);
    }
    Ok((wrote, kept))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use gateway_core::config::{ProviderKey, Secret};

    use super::*;
    use crate::cli::files::CONFIG_FILE;

    /// The public key of RFC 8037, appendix A.
    const KEY: &str = "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo";

    fn options(shared: bool, keys: &[&str], config: &Path) -> InitOptions {
        InitOptions {
            shared,
            keys: keys.iter().map(|name| provider(name).unwrap()).collect(),
            config: config.to_owned(),
            found: Some(config.parent().unwrap().join(CONFIG_FILE)),
            home: Some(config.parent().unwrap().to_owned()),
        }
    }

    /// Everything the options can ask for: `--shared`, and `--provider-key`.
    const CHOICES: [(bool, &[&str]); 7] = [
        (false, &[]),
        (false, &["anthropic"]),
        (false, &["openai"]),
        (false, &["openai", "anthropic"]),
        (true, &["anthropic"]),
        (true, &["openai"]),
        (true, &["openai", "anthropic"]),
    ];

    /// The next steps, on one line.
    fn steps(options: &InitOptions) -> String {
        let steps = options.next_steps(|p| p.display().to_string());
        steps.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn every_config_holds_the_keys_asked_for_and_nothing_a_default_gives() {
        for (shared, keys) in CHOICES {
            let text = options(shared, keys, Path::new("/h/wye.toml"))
                .config(KEY)
                .unwrap();
            let config = Config::from_toml_str(&text).unwrap();
            for (name, route) in [
                ("anthropic", &config.routes.anthropic),
                ("openai", &config.routes.openai),
            ] {
                let key = route
                    .as_ref()
                    .map(|r| r.upstreams()[0].provider_key.clone());
                let expected = if keys.is_empty() {
                    Some(ProviderKey::ForwardCaller)
                } else if !keys.contains(&name) {
                    None
                } else if shared {
                    let variable = format!("{}_API_KEY", name.to_uppercase());
                    Some(ProviderKey::Secret(Secret::Env(variable)))
                } else {
                    let file = format!("{name}.key");
                    Some(ProviderKey::Secret(Secret::File(file.into())))
                };
                assert_eq!(key, expected, "{text}");
                assert_eq!(
                    text.contains(&format!("[[upstreams]]\nprovider = \"{name}\"\n")),
                    route.is_some(),
                    "{text}"
                );
            }
            // The providers' own URLs, the upstreams' ids, and a listen
            // address on this machine only.
            for line in ["base_url", "id =", "[routes", "standby"] {
                assert!(!text.contains(line), "{text}");
            }
            assert_eq!(
                text.contains("[server]\nlisten = \"0.0.0.0:8080\"\n"),
                shared,
                "{text}"
            );
            assert_eq!(config.server.listen.ip().is_loopback(), !shared, "{text}");
            // Wye's own tokens: an audience and the key, nothing else.
            let auth = format!("\n[auth]\naudience = \"wye\"\nsigning_keys = [\"{KEY}\"]\n");
            assert_eq!(text.contains(&auth), shared, "{text}");
            assert_eq!(config.auth.is_some(), shared, "{text}");
            assert!(
                text.contains(&format!("\n# {REPO_AT_RELEASE}/examples/wye.toml\n")),
                "{text}"
            );
        }
        assert_eq!(
            REPO_AT_RELEASE,
            format!(
                "https://github.com/askrid/wye/blob/v{}",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn a_second_shared_config_reuses_the_key_and_keeps_the_policy_tests() {
        let dir = wye_testkit::TempDir::new("init");
        let env = |_: &str| None;
        let shared = options(true, &["anthropic"], &dir.join("home/wye.toml"));
        let printed = init(&shared, &env).unwrap();
        assert!(printed.contains("signing key"), "{printed}");
        assert!(
            printed.contains("\n     wye token issue alice --out alice.token\n"),
            "{printed}"
        );
        // Never overwritten.
        assert!(init(&shared, &env).unwrap_err().contains("exists"));
        let again = options(true, &["anthropic"], &dir.join("home/other.toml"));
        let printed = init(&again, &env).unwrap();
        assert!(!printed.contains(", and the signing key"), "{printed}");
        assert!(printed.contains("\n     wye doctor -c "), "{printed}");
        assert!(
            printed.contains("Kept the policy tests in ")
                && printed.contains(" that exist: messages, no-token\n"),
            "{printed}"
        );
    }

    #[test]
    fn the_sample_policy_tests_pass_against_the_config() {
        for (shared, keys) in CHOICES {
            let dir = wye_testkit::TempDir::new("init-tests");
            let options = options(shared, keys, &dir.join("wye.toml"));
            let printed = init(&options, &|_: &str| None).unwrap();
            let config = std::fs::read_to_string(dir.join("wye.toml")).unwrap();
            let config = Config::from_toml_str(&config).unwrap();
            let (report, passed) =
                super::super::policy_test(&config, &dir.join("policy-tests"), 0).unwrap();
            assert!(passed, "{shared} {keys:?}: {report}");
            let mut cases = Vec::new();
            if keys.is_empty() || keys.contains(&"anthropic") {
                cases.push("messages");
            }
            if keys.is_empty() || keys.contains(&"openai") {
                cases.extend(["responses", "chat-completions"]);
            }
            if shared {
                cases.push("no-token");
            }
            let samples = options.samples();
            assert_eq!(samples.iter().map(|s| s.name).collect::<Vec<_>>(), cases);
            assert!(
                report.ends_with(&format!("{} passed, 0 failed\n", cases.len())),
                "{report}"
            );
            // The config is where the lookup finds it: no -c.
            assert!(
                printed.contains(&format!(
                    "\nWrote {} in {}, for `wye policy-test`\n",
                    plural(cases.len() as u64, "policy test", "policy tests"),
                    dir.join("policy-tests").display(),
                )),
                "{printed}"
            );
        }
    }

    #[test]
    fn a_policy_test_that_exists_is_kept() {
        let dir = wye_testkit::TempDir::new("init-kept");
        let cases = dir.join("policy-tests");
        std::fs::create_dir_all(&cases).unwrap();
        // Half a case: its other half is not written beside it either.
        std::fs::write(
            cases.join("messages.expect.toml"),
            "decision = \"refuse\"\n",
        )
        .unwrap();
        let options = options(false, &[], &dir.join("wye.toml"));
        let printed = init(&options, &|_: &str| None).unwrap();
        assert!(printed.contains(" that exist: messages\n"), "{printed}");
        assert!(printed.contains("\nWrote 2 policy tests in "), "{printed}");
        assert!(!cases.join("messages.json").exists());
        assert_eq!(
            std::fs::read_to_string(cases.join("messages.expect.toml")).unwrap(),
            "decision = \"refuse\"\n"
        );
        assert!(cases.join("responses.json").exists());
    }

    #[test]
    fn the_next_steps_name_a_config_the_lookup_would_not_find() {
        let steps = |shared: bool, found: &str, config: &str| {
            InitOptions {
                found: Some(found.into()),
                home: Some("/h".into()),
                ..options(shared, &["anthropic"], Path::new(config))
            }
            .next_steps(|p| p.display().to_string())
        };
        assert!(steps(true, "/h/wye.toml", "/h/wye.toml").contains("\n     wye doctor\n"));
        // $WYE_CONFIG names another: the home's needs -c.
        let elsewhere = steps(false, "/etc/wye.toml", "/h/wye.toml");
        assert!(elsewhere.contains("\n     wye service install -c /h/wye.toml\n"));
        let repo = steps(true, "/h/wye.toml", "wye.toml");
        assert!(repo.contains("\n     wye doctor -c wye.toml\n"), "{repo}");
        assert!(
            repo.contains("\n     wye token issue alice -c wye.toml --out alice.token\n"),
            "{repo}"
        );
        let flat = repo.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(
                "The signing key, /h/signing.key, issues gateway tokens, and `wye serve` \
                 never reads it: keep it off the hosts that serve"
            ),
            "{repo}"
        );
    }

    #[test]
    fn the_next_steps_say_where_each_key_goes_and_what_to_start() {
        let config = Path::new("/h/wye.toml");
        let own = steps(&options(false, &[], config));
        assert!(!own.contains(".key"), "{own}");
        // `service install` checks the config itself: no `doctor` first.
        assert!(
            own.contains("1. Run the gateway in the background"),
            "{own}"
        );
        assert!(!own.contains("wye doctor"), "{own}");
        assert!(
            own.contains("an exported ANTHROPIC_API_KEY takes over"),
            "{own}"
        );
        assert!(own.contains("Codex needs OPENAI_API_KEY"), "{own}");
        assert!(own.contains("ChatGPT login: wye run claude 3."), "{own}");

        let both = steps(&options(false, &["anthropic", "openai"], config));
        assert!(
            both.contains(
                "1. Put your Anthropic API key in /h/anthropic.key and your OpenAI API key \
                 in /h/openai.key, readable only by you (chmod 600). 2. Run the gateway"
            ),
            "{both}"
        );
        assert!(
            !both.contains("wye doctor") && !both.contains(" -c "),
            "{both}"
        );
        // An agent that has a provider in this config.
        let openai = steps(&options(false, &["openai"], config));
        assert!(openai.contains("through it: wye run codex"), "{openai}");
        assert!(!openai.contains("anthropic"), "{openai}");

        let shared = steps(&options(true, &["anthropic", "openai"], config));
        assert!(
            shared.contains("1. Set ANTHROPIC_API_KEY and OPENAI_API_KEY where the gateway runs."),
            "{shared}"
        );
    }
}
