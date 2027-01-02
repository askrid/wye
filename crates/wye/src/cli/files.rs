//! Where a user's files live, and how a command finds and reads its config.

use std::path::{Path, PathBuf};

use gateway_core::config::Config;

use super::{Env, args::Parsed};

/// The config, in the home directory.
pub const CONFIG_FILE: &str = "wye.toml";
/// The usage log: where `wye serve` keeps usage records and `wye report`
/// reads them.
pub const USAGE_LOG_FILE: &str = "usage.jsonl";
/// The message log: what the gateway in the background has to say.
pub const MESSAGE_LOG_FILE: &str = "wye.log";
/// The policy tests, next to the config.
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
        if let Some(path) = parsed.value("config") {
            return Self::at(path.into());
        }
        let found = Self::home(env)?;
        if !found.written {
            mention_local_config();
        }
        Ok(found)
    }

    /// The config in the file `path`.
    pub fn at(path: PathBuf) -> Result<Self, String> {
        Ok(Self {
            config: load(&path)?,
            path,
            written: true,
        })
    }

    /// The config in the home directory, else the defaults.
    pub fn home(env: &impl Env) -> Result<Self, String> {
        let path = home_config(env)?;
        // A link to a file that is gone is a config that can't be read.
        if path.symlink_metadata().is_ok() {
            return Self::at(path);
        }
        Ok(Self {
            config: named(&path, Config::from_toml_str(""))?,
            path,
            written: false,
        })
    }

    /// The directory its relative paths start from.
    pub fn dir(&self) -> &Path {
        config_dir(&self.path)
    }

    /// `result`, its error naming this config.
    pub fn named<T>(&self, result: Result<T, impl std::fmt::Display>) -> Result<T, String> {
        named(&self.path, result)
    }

    /// The line that names it in a report.
    pub(super) fn shown(&self, env: &impl Env) -> String {
        let path = tilde(&self.path, env);
        if self.written {
            format!("config: {path}")
        } else {
            format!("config: none at {path}, so the defaults")
        }
    }
}

/// The file of the config that `-c` names, else the one in the home
/// directory, whether it's there or not.
pub fn config_path(parsed: &Parsed<'_>, env: &impl Env) -> Result<PathBuf, String> {
    match parsed.value("config") {
        Some(path) => Ok(path.into()),
        None => home_config(env),
    }
}

/// The config's file in the home directory, whether it's there or not.
/// `WYE_CONFIG` named another one for Wye 0.2. Whoever still sets it means
/// that one, and not the defaults.
fn home_config(env: &impl Env) -> Result<PathBuf, String> {
    if env.var("WYE_CONFIG").is_some() {
        let error = "$WYE_CONFIG is gone: name the config with -c, or its folder with WYE_HOME";
        return Err(error.to_owned());
    }
    in_home(CONFIG_FILE, env)
}

/// Says that the config in the working directory has to be named, if there is
/// one.
pub fn mention_local_config() {
    if Path::new(CONFIG_FILE).exists() {
        super::tell("wye: ./wye.toml is read only when you name it: -c wye.toml\n");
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

/// The file `name` in the home directory.
pub fn in_home(name: &str, env: &impl Env) -> Result<PathBuf, String> {
    home(env)
        .map(|home| home.join(name))
        .ok_or_else(|| "no home directory: set WYE_HOME".to_owned())
}

/// Where the usage log is unless `--usage-log` says otherwise. Its directory
/// is made if it is missing.
pub fn usage_log(env: &impl Env) -> Result<PathBuf, String> {
    let log = in_home(USAGE_LOG_FILE, env)?;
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

/// The gateway token in `$WYE_TOKEN`. An empty one is an error rather than no
/// token: the command that should have printed it has failed.
pub fn caller_token(env: &impl Env) -> Result<Option<String>, String> {
    match env("WYE_TOKEN") {
        Some(token) if token.is_empty() => Err("$WYE_TOKEN is empty".into()),
        token => Ok(token),
    }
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
            none.shown(&user),
            "config: none at ~/.wye/wye.toml, so the defaults"
        );

        let listen = |port: u16| format!("[server]\nlisten = \"127.0.0.1:{port}\"\n");
        let home = dir.join(".wye");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("wye.toml"), listen(1)).unwrap();
        let own = find(&[], &user).unwrap();
        assert_eq!(own.config.server.listen.port(), 1);
        assert_eq!(own.shown(&user), "config: ~/.wye/wye.toml");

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
            "no home directory: set WYE_HOME"
        );

        let written = dir.join("mine.toml");
        std::fs::write(&written, "").unwrap();
        let of_0_2 = env(&[("WYE_HOME", &dir), ("WYE_CONFIG", &written)]);
        let error = find(&[], &of_0_2).err().unwrap();
        assert!(error.starts_with("$WYE_CONFIG is gone: "), "{error}");
        let (serve, _) = Command::find(&["serve"]).unwrap();
        let path = |line| config_path(&serve.parse(line).unwrap(), &of_0_2);
        assert_eq!(path(&[]), Err(error));
        let named = written.display().to_string();
        assert_eq!(path(&["-c", &named]), Ok(written.clone()));
        assert!(find(&["-c", &named], &of_0_2).is_ok());
    }
}
