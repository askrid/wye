//! Where a user's files live, and how a command finds and reads its config.

use std::path::{Path, PathBuf};

use gateway_core::config::Config;

use super::{Env, args::Parsed};

/// The config, in the home directory.
pub const CONFIG_FILE: &str = "wye.toml";
/// The key `wye token issue` signs with, in the home directory.
pub const SIGNING_KEY_FILE: &str = "signing.key";
/// The usage log: where `wye serve` keeps usage records and `wye report`
/// reads them.
pub const USAGE_LOG_FILE: &str = "usage.jsonl";
/// The message log: where `wye service` keeps the gateway's own messages.
pub const MESSAGE_LOG_FILE: &str = "wye.log";
/// Where `wye policy-test` looks for cases, next to the config.
pub const POLICY_TESTS_DIR: &str = "policy-tests";

/// Where a user's files live: `$WYE_HOME`, else `~/.wye`.
pub fn home(env: &impl Env) -> Option<PathBuf> {
    env.var("WYE_HOME")
        .map(PathBuf::from)
        .or_else(|| env.var("HOME").map(|home| Path::new(&home).join(".wye")))
}

/// The config a command works on, and where it is.
pub struct Found {
    /// The config, or the defaults where none is written.
    pub config: Config,
    /// Its file, or where one would be read: `wye.toml` in the home directory.
    pub path: PathBuf,
    /// Whether that file is there.
    pub written: bool,
}

impl Found {
    /// The config `-c` names, else the one in the home directory, else the
    /// defaults.
    ///
    /// Never one found in the working directory: a config decides where the
    /// caller's credentials go, so the one in a repository just cloned must
    /// not apply unless it is named. A message then says so.
    pub fn new(parsed: &Parsed<'_>, env: &impl Env) -> Result<Self, String> {
        let path = match parsed.value("config") {
            Some(path) => path.into(),
            None => in_home(CONFIG_FILE, "pass -c <path>", env)?,
        };
        // A link to a file that is gone is a config that can't be read.
        let written = parsed.value("config").is_some() || path.symlink_metadata().is_ok();
        if !written && Path::new(CONFIG_FILE).exists() {
            super::tell("wye: ./wye.toml is read only when you name it: -c wye.toml\n");
        }
        let config = if written {
            load(&path)?
        } else {
            named(&path, Config::from_toml_str(""))?
        };
        Ok(Self {
            config,
            path,
            written,
        })
    }

    /// The config, if it is written: some commands have no use for the
    /// defaults.
    pub fn only_written(self, env: &impl Env) -> Result<Self, String> {
        if self.written {
            return Ok(self);
        }
        Err(format!(
            "no config at {}: write one with `wye init`, or pass -c <path>",
            tilde(&self.path, env)
        ))
    }

    /// The directory its relative paths start from.
    pub fn dir(&self) -> &Path {
        config_dir(&self.path)
    }

    /// `result`, its error naming this config.
    pub fn named<T>(&self, result: Result<T, impl std::fmt::Display>) -> Result<T, String> {
        named(&self.path, result)
    }

    /// `report`, headed by the config it is about.
    pub(super) fn about(&self, env: &impl Env, report: &str) -> String {
        let path = tilde(&self.path, env);
        if self.written {
            format!("config: {path}\n{report}")
        } else {
            format!("config: none at {path}, so the defaults\n{report}")
        }
    }
}

/// `path` with the home directory shown as `~`.
pub fn tilde(path: &Path, env: &impl Env) -> String {
    match env.var("HOME") {
        Some(home) => match path.strip_prefix(&home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        },
        None => path.display().to_string(),
    }
}

/// The file `name` in the home directory; `flag` is how to do without one.
pub fn in_home(name: &str, flag: &str, env: &impl Env) -> Result<PathBuf, String> {
    home(env)
        .map(|home| home.join(name))
        .ok_or_else(|| format!("no home directory: {flag}"))
}

/// Where the usage log is unless `--usage-log` says otherwise. Its directory
/// is made if it is missing.
pub fn usage_log(env: &impl Env) -> Result<PathBuf, String> {
    let log = in_home(
        USAGE_LOG_FILE,
        "pass --usage-log <path>, or - for stdout",
        env,
    )?;
    super::create_private_dir(config_dir(&log))?;
    Ok(log)
}

/// The config in the file `path`; errors name the file, which may not be the
/// one the user had in mind.
pub fn load(path: &Path) -> Result<Config, String> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    named(path, Config::from_toml_str(&source))
}

/// `result`, its error naming the config it came from.
pub fn named<T>(path: &Path, result: Result<T, impl std::fmt::Display>) -> Result<T, String> {
    result.map_err(|e| format!("{}: {e}", path.display()))
}

/// The directory a config's relative paths start from.
pub fn config_dir(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

/// The gateway token a client presents: the one in the file `token_file`
/// (`--token-file`), else the one in `$WYE_TOKEN`, where an empty one is an
/// error rather than no token.
pub fn caller_token(token_file: Option<&str>, env: &impl Env) -> Result<Option<String>, String> {
    match token_file {
        Some(path) => read_token(path).map(Some),
        None => match env("WYE_TOKEN") {
            Some(token) if token.is_empty() => Err("the gateway token is empty".into()),
            token => Ok(token),
        },
    }
}

/// The gateway token in the file `path`.
fn read_token(path: &str) -> Result<String, String> {
    let token = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {path}: {e}"))?
        .trim()
        .to_owned();
    if token.is_empty() {
        return Err(format!("{path}: the gateway token is empty"));
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use wye_testkit::TempDir;

    use super::*;
    use crate::cli::args::Command;

    /// What `wye serve <line>` finds with `env`.
    fn find(line: &[&str], env: &impl Env) -> Result<Found, String> {
        let (serve, _) = Command::find(&["serve"]).unwrap();
        Found::new(&serve.parse(line).unwrap(), env)
    }

    /// An environment of these variables.
    fn env(vars: &[(&'static str, &Path)]) -> impl Env + use<> {
        let vars: Vec<_> = vars
            .iter()
            .map(|(name, path)| (*name, path.display().to_string()))
            .collect();
        move |name: &str| {
            let (_, value) = vars.iter().find(|(n, _)| *n == name)?;
            Some(value.clone())
        }
    }

    #[test]
    fn a_config_is_the_named_one_or_the_homes_and_without_one_the_defaults_apply() {
        let dir = TempDir::new("found");
        let user = env(&[("HOME", &dir)]);
        let none = find(&[], &user).unwrap();
        assert!(!none.written);
        assert_eq!(none.config.routes.upstreams().count(), 2);
        assert_eq!(
            none.about(&user, "a line\n"),
            "config: none at ~/.wye/wye.toml, so the defaults\na line\n"
        );
        let required = none.only_written(&user).err().unwrap();
        assert_eq!(
            required,
            "no config at ~/.wye/wye.toml: write one with `wye init`, or pass -c <path>"
        );

        let listen = |port: u16| format!("[server]\nlisten = \"127.0.0.1:{port}\"\n");
        let home = dir.join(".wye");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("wye.toml"), listen(1)).unwrap();
        let own = find(&[], &user).unwrap();
        assert_eq!(own.config.server.listen.port(), 1);
        assert_eq!(own.about(&user, ""), "config: ~/.wye/wye.toml\n");

        let other = dir.join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("wye.toml"), listen(2)).unwrap();
        let moved = env(&[("HOME", &dir), ("WYE_HOME", &other)]);
        assert_eq!(find(&[], &moved).unwrap().config.server.listen.port(), 2);
        let named = other.join("wye.toml").display().to_string();
        let named = find(&["-c", &named], &user).unwrap();
        assert_eq!(named.config.server.listen.port(), 2);
        assert_eq!(named.dir(), other);
        assert_eq!(tilde(&other, &user), "~/other");
        assert_eq!(tilde(Path::new("/elsewhere"), &user), "/elsewhere");
    }

    /// The defaults would send logins where the config that is meant may not.
    #[test]
    fn a_config_that_is_named_or_linked_but_gone_is_not_the_defaults() {
        let dir = TempDir::new("gone");
        let user = env(&[("WYE_HOME", &dir)]);
        let gone = dir.join("gone.toml").display().to_string();
        let error = find(&["-c", &gone], &user).err().unwrap();
        assert!(error.starts_with("cannot read "), "{error}");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&gone, dir.join("wye.toml")).unwrap();
            let error = find(&[], &user).err().unwrap();
            assert!(error.starts_with("cannot read "), "{error}");
        }
        assert_eq!(
            find(&[], &|_: &str| None).err().unwrap(),
            "no home directory: pass -c <path>"
        );
    }
}
