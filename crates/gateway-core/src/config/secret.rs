//! Where a secret comes from: config names it, never holds it.

use super::*;

/// A secret config names: `{ env = "NAME" }`, `{ file = "path" }` or
/// `{ command = "..." }`. The binary reads it, never this crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Secret {
    /// The value of this environment variable.
    Env(String),
    /// The contents of this file (a mounted secret), without surrounding
    /// whitespace; relative to the config file.
    File(PathBuf),
    /// What this command prints, without surrounding whitespace.
    Command {
        /// As `sh -c` takes it, run in the config file's folder.
        line: String,
        /// How often it runs again, for a key that ends.
        every: Option<Duration>,
    },
}

impl Secret {
    /// How often it's read again; `None` for one that is read once.
    pub fn every(&self) -> Option<Duration> {
        match self {
            Self::Command { every, .. } => *every,
            Self::Env(_) | Self::File(_) => None,
        }
    }
}

/// Where the secret comes from: `$NAME`, or the path as written. The command
/// isn't repeated, since a key may have been written into it.
impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Env(name) => write!(f, "${name}"),
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Command { .. } => f.write_str("a command"),
        }
    }
}
