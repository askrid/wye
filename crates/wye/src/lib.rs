//! The binary: startup, the server and the request path, the upstream
//! client, the usage log and OTLP, and the CLI.

#[cfg(feature = "alloc-stats")]
pub mod alloc_stats;
mod auth;
pub mod cli;
mod discovery;
mod failover;
mod gateway;
mod gauge;
mod idle;
mod log_files;
mod request_body;
mod scanned_body;
mod server;
mod startup;
#[cfg(test)]
mod test_body;
mod tls;
mod upstream;
mod usage_log;

/// The message log's last line from a gateway that stopped on a signal and
/// flushed its usage log; `wye service status` reads it to tell a clean
/// stop from a crash.
pub const STOPPED: &str = "stopped";

/// Writes a line to the message log, the gateway's standard error. If it
/// can't be written, it's lost: `eprintln!` panics then, which on a full disk
/// would end the task that had something to say.
pub fn message(text: impl std::fmt::Display) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "wye: {text}");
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

pub use cli::{CallerToken, doctor, explain, policy_diff, policy_test, probe, request_headers};
pub use gateway::Gateway;
pub use server::serve;
pub(crate) use startup::StartupError;
pub use startup::{
    Resources, UpstreamAuth, UpstreamResources, cannot_listen, key_file_warnings, verifier,
};
pub use usage_log::{UsageFile, UsageOut};

/// An error from a request body or the connection under it.
pub(crate) type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A value one side sets once and the other reads after: a body's scan
/// result or a policy refusal, set by the request body in hyper's client
/// and read by the request's own task. An error or a dropped body leaves it
/// empty.
pub(crate) type Slot<T> = std::sync::Arc<std::sync::OnceLock<T>>;

/// Where the gateway answers that it is up, with no body; `wye probe`,
/// `wye run`, and `wye service` ask here.
pub(crate) const HEALTH_PATH: &str = "/healthz";

/// Anthropic's API-key header: a gateway token arrives in it, and
/// Wye's own key leaves in it.
pub(crate) const X_API_KEY: http::HeaderName = http::HeaderName::from_static("x-api-key");
