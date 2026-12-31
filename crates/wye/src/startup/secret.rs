//! Reads the secrets that the config names: from the environment, a file, or
//! a command, which can run again while the gateway does.

use std::{
    path::{Path, PathBuf},
    sync::{PoisonError, RwLock},
    time::{Duration, SystemTime},
};

use gateway_core::config::Secret;

use super::{StartupError, command, file_error};

/// How soon a command that failed runs again, unless its `every` is shorter.
const RETRY: Duration = Duration::from_secs(60);

/// Makes of a secret what requests carry, such as a header.
type Make<T> = fn(&str) -> Result<T, StartupError>;

/// A secret as requests carry it. One from a command with `every` is read
/// again each time that has passed, and requests have the old one until then.
#[derive(Debug)]
pub struct Renewable<T> {
    /// Each request takes this lock, so it's held only to copy a value, never
    /// while a command runs. Without it, a new key would need a new gateway,
    /// which has no open connections and counts from zero.
    last: RwLock<Last<T>>,
    again: Option<Again<T>>,
}

/// The value read last, and how the last try went.
#[derive(Debug)]
struct Last<T> {
    value: T,
    tried: SystemTime,
    failed: bool,
}

/// How to read it again, and how often.
#[derive(Debug)]
struct Again<T> {
    every: Duration,
    secret: Secret,
    config_dir: PathBuf,
    what: &'static str,
    make: Make<T>,
}

impl<T> From<T> for Renewable<T> {
    /// A value that stays.
    fn from(value: T) -> Self {
        Self::new(value, None)
    }
}

impl<T> Renewable<T> {
    fn new(value: T, again: Option<Again<T>>) -> Self {
        let last = RwLock::new(Last {
            value,
            tried: SystemTime::now(),
            failed: false,
        });
        Self { last, again }
    }

    /// What `make` makes of `secret`. `what` names the setting in an error.
    pub(super) fn read(
        secret: &Secret,
        config_dir: &Path,
        what: &'static str,
        make: Make<T>,
    ) -> Result<Self, StartupError> {
        let value = make(&read(secret, config_dir, what)?)?;
        let again = secret.every().map(|every| Again {
            every,
            secret: secret.clone(),
            config_dir: config_dir.to_owned(),
            what,
            make,
        });
        Ok(Self::new(value, again))
    }

    /// Reads it again if its `every` has passed by `now`. If that fails, the
    /// old value stays, and the next try comes sooner. The outcome goes to a
    /// log, so it's returned only when the last one was another.
    pub(crate) fn renew(&self, now: SystemTime) -> Option<Result<(), StartupError>> {
        let again = self.again.as_ref()?;
        let failed = {
            let last = self.last.read().unwrap_or_else(PoisonError::into_inner);
            let wait = if last.failed {
                again.every.min(RETRY)
            } else {
                again.every
            };
            // After the clock was set back, nobody knows how long it's been.
            if now.duration_since(last.tried).is_ok_and(|age| age < wait) {
                return None;
            }
            last.failed
        };
        let value = read(&again.secret, &again.config_dir, again.what);
        let value = value.and_then(|secret| (again.make)(&secret));
        let mut last = self.last.write().unwrap_or_else(PoisonError::into_inner);
        last.tried = now;
        last.failed = value.is_err();
        let outcome = value.map(|value| last.value = value);
        (outcome.is_err() != failed).then_some(outcome)
    }
}

impl<T: Clone> Renewable<T> {
    /// What the next request carries.
    pub(crate) fn get(&self) -> T {
        let last = self.last.read().unwrap_or_else(PoisonError::into_inner);
        last.value.clone()
    }
}

/// A secret's value: an environment variable, set and not blank, or what a
/// file (relative to `config_dir`) holds or a command prints, without
/// surrounding whitespace, since both often end in a newline. A blank key
/// would start the server and fail every request upstream. `what` names
/// the setting in an error.
fn read(secret: &Secret, config_dir: &Path, what: &'static str) -> Result<String, StartupError> {
    match secret {
        Secret::Env(name) => {
            let value =
                std::env::var(name).map_err(|_| StartupError::MissingEnv(name.to_owned()))?;
            if value.trim().is_empty() {
                return Err(StartupError::EmptyEnv(name.clone()));
            }
            Ok(value)
        }
        Secret::File(path) => {
            let path = config_dir.join(path);
            let error = file_error(what, &path);
            let contents = std::fs::read_to_string(&path).map_err(|e| error(e.to_string()))?;
            let secret = contents.trim();
            if secret.is_empty() {
                return Err(error("file is empty".into()));
            }
            Ok(secret.to_owned())
        }
        Secret::Command { line, .. } => command::output(line, config_dir)
            .map_err(|reason| StartupError::Command { what, reason }),
    }
}

#[cfg(test)]
mod tests {
    use wye_testkit::TempDir;

    use super::*;

    /// The key that `dir`'s file has, from a command that also counts its
    /// runs there.
    fn key(dir: &Path, every: Option<Duration>) -> Renewable<String> {
        let line = "echo ran >> runs; cat key".to_owned();
        let secret = Secret::Command { line, every };
        Renewable::read(&secret, dir, "provider_key", |key| Ok(key.to_owned())).unwrap()
    }

    fn runs(dir: &TempDir) -> usize {
        let runs = std::fs::read_to_string(dir.join("runs")).unwrap();
        runs.lines().count()
    }

    #[test]
    fn a_command_runs_again_when_its_time_has_passed() {
        let dir = TempDir::new("renew");
        std::fs::write(dir.join("key"), "one").unwrap();
        let hour = Duration::from_secs(3600);
        let once = key(&dir, None);
        let hourly = key(&dir, Some(hour));
        let start = SystemTime::now();
        std::fs::write(dir.join("key"), "two").unwrap();

        assert!(once.renew(start + 1000 * hour).is_none());
        assert!(hourly.renew(start + hour / 2).is_none());
        assert_eq!((once.get(), hourly.get()), ("one".into(), "one".into()));
        assert_eq!(runs(&dir), 2, "both have run once");

        assert!(hourly.renew(start + hour).is_none(), "nothing to say");
        assert_eq!((hourly.get().as_str(), runs(&dir)), ("two", 3));
        assert!(hourly.renew(start + hour + hour / 2).is_none());
        assert_eq!(runs(&dir), 3, "an hour since the last time");

        // Somebody has set the clock back.
        std::fs::write(dir.join("key"), "three").unwrap();
        assert!(hourly.renew(start - hour).is_none());
        assert_eq!((hourly.get().as_str(), runs(&dir)), ("three", 4));
    }

    #[test]
    fn a_command_that_fails_leaves_the_old_key_and_soon_runs_again() {
        let dir = TempDir::new("renew-fails");
        std::fs::write(dir.join("key"), "one").unwrap();
        let hour = Duration::from_secs(3600);
        let minute = Duration::from_secs(60);
        let key = key(&dir, Some(hour));
        let start = SystemTime::now();
        std::fs::remove_file(dir.join("key")).unwrap();

        let why = key.renew(start + hour).unwrap().unwrap_err().to_string();
        assert!(
            why.starts_with("provider_key: the command failed (exit status: 1): cat: "),
            "{why}"
        );
        assert_eq!((key.get().as_str(), runs(&dir)), ("one", 2));
        assert!(key.renew(start + hour + minute / 2).is_none());
        assert_eq!(runs(&dir), 2, "less than a minute later");
        assert!(key.renew(start + hour + minute).is_none(), "said already");
        assert_eq!((key.get().as_str(), runs(&dir)), ("one", 3));

        std::fs::write(dir.join("key"), "two").unwrap();
        let works = key.renew(start + hour + 2 * minute);
        assert!(works.unwrap().is_ok(), "said too");
        assert_eq!((key.get().as_str(), runs(&dir)), ("two", 4));
        assert!(key.renew(start + hour + 4 * minute).is_none());
        assert_eq!(runs(&dir), 4, "every hour again");
    }
}
