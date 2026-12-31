//! `wye init`: writes a config to start from.
//!
//! On your own machine Wye needs none, and the file shows what there is to
//! change. With `--shared` it's the config of a gateway that others use, which
//! [`super::token`] then adds to.

use std::{io::Write, path::Path};

use super::{
    Env, Error, Exit,
    args::Parsed,
    files::{self, CONFIG_FILE},
    text::wrap,
};

/// The first lines of either config.
macro_rules! head {
    () => {
        concat!(
            "# Every setting, with its default:\n# ",
            env!("CARGO_PKG_REPOSITORY"),
            "/blob/v",
            env!("CARGO_PKG_VERSION"),
            "/examples/wye.toml\n\n"
        )
    };
}

/// What `wye init` writes: the defaults.
const OWN: &str = concat!(
    head!(),
    r#"#[server]
#listen = "127.0.0.1:9930"

# The login or API key of your agent goes on to the provider. If the gateway
# should send a key of its own instead, put it into a file next to this one.
[[upstreams]]
provider = "anthropic"
#provider_key = { file = "anthropic.key" }

[[upstreams]]
provider = "openai"
#provider_key = { file = "openai.key" }
"#
);

/// What `wye init --shared` writes. It lacks the tokens, without which no
/// gateway opens to other machines.
const SHARED: &str = concat!(
    head!(),
    r#"[server]
listen = "0.0.0.0:8080"

# The API keys come from the environment of the gateway. Delete the provider
# that you don't use.
[[upstreams]]
provider = "anthropic"
provider_key = { env = "ANTHROPIC_API_KEY" }

[[upstreams]]
provider = "openai"
provider_key = { env = "OPENAI_API_KEY" }

# Who may use the gateway. `wye token <name>` adds an entry here.
"#
);

/// `wye init`: the config, written where there is none. What to do next is a
/// message, since the result is the file.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Result<Exit, Error> {
    let path = match parsed.value("config") {
        Some(path) => path.into(),
        None => files::in_home(CONFIG_FILE, env)?,
    };
    let shared = parsed.flag("shared");
    let shown = files::tilde(&path, env);
    write_new(&path, if shared { SHARED } else { OWN }).map_err(|why| format!("{shown}: {why}"))?;
    // Commands find the config in the home directory by themselves.
    let flag = match parsed.value("config") {
        Some(path) => format!(" -c {path}"),
        None => String::new(),
    };
    super::tell(&format!("Wrote {shown}\n{}", next(shared, &flag)));
    Ok(Exit::Done)
}

/// What to do with the config; `flag` names it to a command.
fn next(shared: bool, flag: &str) -> String {
    if !shared {
        let start = match flag {
            "" => "`wye start` starts the gateway with it, or restarts it".to_owned(),
            _ => format!("`wye serve{flag}` runs the gateway with it"),
        };
        return wrap(
            &format!(
                "It says what Wye does without a config, so nothing is different yet. When \
                 you have changed it, {start}."
            ),
            0,
        );
    }
    let mut out = "Next:\n".to_owned();
    for (i, (words, command)) in [
        (
            "Make a token for each person or service that may use the gateway:",
            format!("wye token alice{flag}"),
        ),
        (
            "Set ANTHROPIC_API_KEY and OPENAI_API_KEY where the gateway runs, or delete the \
             provider you don't use from the config. Then see whether it works:",
            format!("wye check{flag}"),
        ),
        (
            "Run it on a server:",
            "https://askrid.github.io/wye/docs/server/".to_owned(),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        // Words wrap under themselves. A command stays on one line, so that
        // it can be copied.
        let words = wrap(words, 5);
        out.push_str(&format!(
            "  {}. {}     {command}\n",
            i + 1,
            words.trim_start()
        ));
    }
    out
}

/// Writes `text` to the new file `path`, and makes its directory if that is
/// missing. A file that exists, or a link, stays as it is.
fn write_new(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        super::create_private_dir(dir)?;
    }
    let mut file = std::fs::File::create_new(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => "it exists already; -c names another".to_owned(),
        _ => e.to_string(),
    })?;
    file.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use gateway_core::config::Config;

    use super::*;

    /// The file for one machine changes nothing. With all that it offers
    /// turned on, it's a config with the gateway's own keys.
    #[test]
    fn the_config_for_one_machine_is_the_defaults() {
        let parsed = |text: &str| format!("{:?}", Config::from_toml_str(text).unwrap());
        assert_eq!(parsed(OWN), parsed(""));
        let on = OWN.replace("\n#[", "\n[").replace("\n#listen", "\nlisten");
        assert_eq!(parsed(&on), parsed(""));
        let on = on.replace("\n#provider_key", "\nprovider_key");
        let config = Config::from_toml_str(&on).unwrap();
        let keys = config
            .routes
            .upstreams()
            .map(|u| u.provider_key.to_string());
        assert_eq!(keys.collect::<Vec<_>>(), ["anthropic.key", "openai.key"]);
    }

    #[test]
    fn a_shared_config_needs_only_its_tokens() {
        let error = Config::from_toml_str(SHARED).unwrap_err().to_string();
        assert!(error.contains("`wye token <name>`"), "{error}");
        let hash = gateway_core::token::hash("wye_1");
        let config = Config::from_toml_str(&format!(
            "{SHARED}\n[[auth.tokens]]\nname = \"alice\"\nsha256 = \"{hash}\"\n"
        ))
        .unwrap();
        let keys = config
            .routes
            .upstreams()
            .map(|u| u.provider_key.to_string());
        assert_eq!(
            keys.collect::<Vec<_>>(),
            ["$ANTHROPIC_API_KEY", "$OPENAI_API_KEY"]
        );
        // What it links to is this version's, not the newest.
        assert!(SHARED.contains(&format!(
            "{}/examples/wye.toml\n",
            super::super::REPO_AT_RELEASE
        )));
    }
}
