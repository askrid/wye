//! Reads the secrets that the config names: from the environment, a file, a
//! command, or the cloud that Wye runs in. The last two can be read again
//! while the gateway runs.

use std::path::Path;

use gateway_core::config::Secret;

use super::{Renewable, StartupError, aws, command, file_error, google};

/// What `make` makes of `secret`, such as a header. It's read again if it has
/// an `every`. `what` names the setting in an error.
pub(super) fn renewable<T: 'static>(
    secret: &Secret,
    config_dir: &Path,
    what: &'static str,
    make: fn(&str) -> Result<T, StartupError>,
) -> Result<Renewable<T>, StartupError> {
    let every = secret.every();
    let (secret, config_dir) = (secret.clone(), config_dir.to_owned());
    Renewable::read(every, move || make(&read(&secret, &config_dir, what)?))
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
            .map_err(|reason| StartupError::NoSecret { what, reason }),
        Secret::GoogleAccount => {
            google::token().map_err(|reason| StartupError::NoSecret { what, reason })
        }
        Secret::AwsRole { service, region } => {
            aws::key(service, region).map_err(|reason| StartupError::NoSecret { what, reason })
        }
    }
}
