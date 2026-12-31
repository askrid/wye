//! Gateway tokens, and the `[auth]` section that lists them.

/// Unix time in seconds, for the claims of an identity provider's token.
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// The token of `name`, which the gateway takes if its config has their
/// [`entry`].
pub(crate) fn token(name: &str) -> String {
    format!("wye_{name}")
}

/// The `[[auth.tokens]]` entry of `name`, with these `limits`, if any.
pub(crate) fn entry(name: &str, limits: &str) -> String {
    let hash = gateway_core::token::hash(&token(name));
    format!("[[auth.tokens]]\nname = \"{name}\"\nsha256 = \"{hash}\"\n{limits}\n")
}

/// An `[auth]` section with `lines`, which may be more entries, and one for
/// `alice` without limits of its own.
pub(crate) fn auth_section(lines: &str) -> String {
    format!("\n[auth]\n{lines}\n{}", entry("alice", ""))
}
