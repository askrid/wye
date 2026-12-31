//! The binary: startup, the server and the request path, the upstream
//! client, the usage log and OTLP, and the CLI.

#[cfg(feature = "alloc-stats")]
pub mod alloc_stats;
mod auth;
pub mod cli;
mod discovery;
mod failover;
mod fetch;
mod gateway;
mod gauge;
mod idle;
mod log_files;
mod proxy;
mod request_body;
mod scanned_body;
mod server;
mod startup;
#[cfg(test)]
mod test_body;
mod tls;
mod upstream;
mod usage_log;
mod utc;

/// What the gateway says when it listens, and last of all when it has
/// stopped. `wye start` and `wye status` look for both in the message log, to
/// learn since when the gateway runs, which version it is, where its metrics
/// are, and what proxy it goes through.
const LISTENING: &str = "listening on ";
const METRICS_AT: &str = ", metrics at ";
const THROUGH: &str = ", proxy ";
const STOPPED: &str = "stopped";

/// Writes a line to the message log, the gateway's standard error. It begins
/// with the time, unless it goes to a terminal. If it can't be written, it's
/// lost: `eprintln!` panics then, which on a full disk would end the task that
/// had something to say.
pub(crate) fn message(text: impl std::fmt::Display) {
    use std::io::{IsTerminal, Write};
    let mut log = std::io::stderr().lock();
    let _ = if log.is_terminal() {
        writeln!(log, "wye: {text}")
    } else {
        writeln!(log, "{} wye: {text}", utc::stamp(utc::now()))
    };
}

/// An error with its causes, which carry the useful part: a refused
/// connection, a certificate, a name that has no address.
pub(crate) fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

pub use cli::{CallerToken, explain, request_headers};
pub use gateway::Gateway;
pub use proxy::Proxy;
pub use server::serve;
pub(crate) use startup::StartupError;
pub use startup::{Resources, UpstreamAuth, UpstreamResources, verifier};
pub use usage_log::UsageOut;

/// An error from a request body or the connection under it.
pub(crate) type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A value one side sets once and the other reads after: a body's scan
/// result or a policy refusal, set by the request body in hyper's client
/// and read by the request's own task. An error or a dropped body leaves it
/// empty.
pub(crate) type Slot<T> = std::sync::Arc<std::sync::OnceLock<T>>;

/// Where the gateway answers that it is up, with no body. The commands that
/// need a gateway ask here.
pub(crate) const HEALTH_PATH: &str = "/healthz";

/// Anthropic's API-key header: a gateway token arrives in it, and
/// Wye's own key leaves in it.
pub(crate) const X_API_KEY: http::HeaderName = http::HeaderName::from_static("x-api-key");
