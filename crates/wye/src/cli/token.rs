//! `wye token <name>`: makes a gateway token for a person or a service.
//!
//! The token is random and shown once. What stays is its SHA-256, as an
//! `[[auth.tokens]]` entry at the end of the config, so the config holds
//! nothing that lets anyone in.

use std::{fs::OpenOptions, io, io::Write, path::PathBuf};

use gateway_core::{
    config::Config,
    token::{self, PREFIX},
};
use ring::rand::{SecureRandom, SystemRandom};

use super::{
    Env, Error, Exit,
    args::Parsed,
    emit,
    files::{self, CONFIG_FILE},
    tell,
};

/// `wye token <name>`: adds the entry, then prints the token, which is all
/// that goes to stdout.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Result<Exit, Error> {
    let name = parsed.positional.first().copied().unwrap_or_default();
    let path = match parsed.value("config") {
        Some(path) => PathBuf::from(path),
        None => files::in_home(CONFIG_FILE, env)?,
    };
    let shown = files::tilde(&path, env);
    let text = std::fs::read_to_string(&path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => {
            if parsed.value("config").is_none() {
                files::mention_local_config();
            }
            format!("no config at {shown}: `wye init --shared` writes one, and -c names another")
        }
        _ => format!("cannot read {shown}: {e}"),
    })?;
    let token = new_token()?;
    let entry = entry(&text, name, &token);
    // The config is checked with the entry in it, since one that is open to
    // other machines isn't valid before its first token.
    let config = files::named(&path, Config::from_toml_str(&format!("{text}{entry}")))?;
    OpenOptions::new()
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(entry.as_bytes()))
        .map_err(|e| format!("cannot write {shown}: {e}"))?;
    tell(&format!(
        "Added {name} to {shown}.{}\n",
        notes(&config, name)
    ));
    emit(&format!("{token}\n"));
    Ok(Exit::Done)
}

/// What to know about the token that `config` just got for `name`.
fn notes(config: &Config, name: &str) -> String {
    let mut notes = String::new();
    let Some(auth) = &config.auth else {
        return notes;
    };
    if auth.tokens.len() == 1
        && auth.identity_providers.is_empty()
        && config.server.listen.ip().is_loopback()
    {
        notes.push_str(" From now on, the gateway refuses a request without a token.");
    }
    let has = auth
        .tokens
        .iter()
        .filter(|token| token.name == name)
        .count();
    if has > 1 {
        notes.push_str(&format!(
            " {name} has {has} tokens now, and each works until you delete its entry."
        ));
    }
    notes.push_str(" The token itself isn't in there, so copy it now:");
    notes
}

/// A new token: 160 random bits, which nobody can guess, not from the hash
/// either.
fn new_token() -> Result<String, &'static str> {
    let mut random = [0; 20];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| "this system gives no random numbers")?;
    Ok(format!("{PREFIX}{}", token::hex(&random)))
}

/// The entry for `name`'s `token`, as it continues the config `text`.
fn entry(text: &str, name: &str, token: &str) -> String {
    let gap = match text {
        "" => "",
        _ if text.ends_with('\n') => "\n",
        _ => "\n\n",
    };
    // A string is written the same way in JSON and in TOML.
    let name = serde_json::Value::from(name);
    let hash = token::hash(token);
    format!("{gap}[[auth.tokens]]\nname = {name}\nsha256 = \"{hash}\"\n")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_token_is_long_random_and_one_word() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), PREFIX.len() + 40);
        assert!(
            a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "{a}"
        );
    }

    /// Whatever the name is and the config ends with, the entry is one of the
    /// config's own.
    #[test]
    fn an_entry_continues_the_config() {
        let config = "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = { env = \"K\" }";
        for (text, name) in [
            (config.to_owned(), "alice"),
            (format!("{config}\n"), "\"Zoë\\ O'Neil\"\n"),
            (format!("{config}\n[auth]\nmodels = [\"claude-*\"]\n"), "a"),
            (
                format!("{config}\n[upgrade_check]\ntargets = [\"claude-opus-5-5\"] # the end"),
                "b",
            ),
        ] {
            let text = format!("{text}{}", entry(&text, name, "wye_1"));
            let auth = Config::from_toml_str(&text).unwrap().auth.unwrap();
            assert_eq!(auth.tokens[0].name, name);
            assert_eq!(auth.tokens[0].sha256, token::hash("wye_1"));
            assert!(text.contains("\n\n[[auth.tokens]]\n"), "{text}");
            // And another after it.
            let text = format!("{text}{}", entry(&text, name, "wye_2"));
            let auth = Config::from_toml_str(&text).unwrap().auth.unwrap();
            assert_eq!(auth.tokens.len(), 2);
        }
    }
}
