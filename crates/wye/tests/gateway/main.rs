//! End-to-end tests of the binary and a gateway, against local mock
//! upstreams. No network access.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod aliases;
mod cli;
mod config_lookup;
mod endpoints;
mod explain;
mod failover;
mod forwarding;
mod gateway_tokens;
mod harness;
mod headers;
mod https;
mod identity_providers;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod installer;
mod lifecycle;
mod live_config;
mod openai;
mod prometheus;
mod proxy;
mod routes;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod service;
mod sleep;
mod streaming;
mod telemetry;
mod tls;
mod upstream_errors;
mod usage_log;
mod web_pages;
