//! Where a secret comes from: config names it, never holds it.

use super::*;

/// How often a key that a machine has of its own is read again. Google's
/// metadata servers give out the same token again and again, and those on GKE
/// do so until four minutes before its end. At AWS, the next credentials are
/// there five minutes before the old ones end.
pub(super) const NEXT_OWN_KEY: Duration = Duration::from_secs(3 * 60);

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
    /// An access token for the account that the gateway's machine has in
    /// Google Cloud. An entry for Google without a key gets it.
    GoogleAccount,
    /// A short-term key that Wye signs as the role that its machine has at
    /// AWS. An entry for AWS without a key gets it.
    AwsRole {
        /// The service that takes the key, as signatures name it.
        service: &'static str,
        /// The region whose servers take it.
        region: String,
    },
}

impl Secret {
    /// How often it's read again; `None` for one that is read once.
    pub fn every(&self) -> Option<Duration> {
        match self {
            Self::Command { every, .. } => *every,
            Self::GoogleAccount | Self::AwsRole { .. } => Some(NEXT_OWN_KEY),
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
            Self::GoogleAccount => f.write_str("Google's metadata server"),
            Self::AwsRole { .. } => f.write_str("this machine's role at AWS"),
        }
    }
}
