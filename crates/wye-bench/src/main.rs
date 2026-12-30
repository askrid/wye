//! Wye benchmark and regression gate.
//!
//! Runs the same scenarios directly against a mock Anthropic upstream and
//! through a real `wye` binary, or another gateway, and reports what the
//! gateway adds: its percentile minus the direct one. A request or stream
//! that errors, ends early, or takes over 30 seconds counts as failed.
//! `alternate` and `gate` run several builds in alternating rounds, each with
//! its own `wye-bench` ([`rounds`], [`gate`]). Without arguments it prints its
//! usage.
//!
//! # Metrics
//!
//! A name without a prefix is measured over plain HTTP/1.1, which is quiet
//! enough to show a small change, and one with `tls_` over TLS and HTTP/2,
//! which is what production looks like:
//!
//! - requests with a 512-byte answer, 32 at a time
//! - streams: time to the first byte, delay and CPU per event, CPU per MB
//! - 1,000 idle streams, for their memory
//! - uploads of 1 MiB, and uploads shaped like Claude Code's, with many small
//!   strings
//! - how fast the provider's connection is let go when a client leaves
//! - only with `tls_`: 2,000 streams with an event every 20 ms (`paced`),
//!   1,000 of them beside large uploads (`mixed`) and beside 200 clients that
//!   stopped reading (`stalled`), and the first 32 requests of a new process
//!   (`cold`)
//!
//! The other prefixes are Wye with a feature that costs something:
//!
//! - `auth_`: gateway tokens
//! - `models_`: model permissions
//! - `diag_`: cache diagnostics
//! - `otlp_`: OpenTelemetry export
//! - `openai_`: OpenAI as the provider
//! - `bedrock_`: Bedrock as the provider, which needs each request's model
//!   rewritten
//! - `failover_`: two upstreams
//! - `refused_`: two upstreams, the first of which rejects every fourth
//!   request
//! - `alloc_`: the build that counts heap allocations (`--wye-alloc`)
//!
//! # Variables
//!
//! - `WYE_BENCH_GATEWAY_CPUS`: the CPUs a gateway may use, such as
//!   `0-3,8-11` (Linux)
//! - `WYE_BENCH_GATEWAY_LOG`: keeps each gateway's output beside its config
//! - `WYE_BENCH_GATEWAY_THREADS`: the gateway's threads in `load --scenario
//!   capacity`, 1 if not set
//! - `WYE_BENCH_EVENT_BYTES`: the size of an event in `load --scenario
//!   events`, 64 if not set
//! - `WYE_BENCH_UPSTREAM`: extra lines for the provider's entry in Wye's
//!   config
//! - `WYE_BENCH_BIFROST_POOLS`: `default` keeps Bifrost's own pool sizes

// Development tool, not on the request path: panics abort a benchmark run.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod allocations;
mod capacity;
mod client;
mod compare;
mod gate;
mod gateway_process;
mod load;
mod measure;
mod mock;
mod rounds;
mod run;
mod scenarios;
mod stats;

use std::{path::Path, process::ExitCode};

use gateway_process::{Gateway, Variant};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["run", "--wye", binary, "--out", out, flags @ ..] => {
            let mut repeat = 3;
            let mut others = Vec::new();
            let mut wye_alloc = None;
            let mut rest: &[&str] = flags;
            while let [flag, value, tail @ ..] = rest {
                match *flag {
                    "--repeat" => match value.parse() {
                        Ok(n) if n > 0 => repeat = n,
                        _ => return usage(),
                    },
                    "--krakend" => others.push(Gateway::KrakenD(value)),
                    "--litellm" => others.push(Gateway::LiteLlm(value)),
                    "--bifrost" => others.push(Gateway::Bifrost(value)),
                    "--agentgateway" => others.push(Gateway::Agentgateway(value)),
                    "--wye-alloc" => wye_alloc = Some(*value),
                    _ => return usage(),
                }
                rest = tail;
            }
            if !rest.is_empty() {
                return usage();
            }
            block_on(run::run(binary, wye_alloc, &others, out, repeat))
        }
        ["compare", reference, current, flags @ ..] => {
            let Some(scope) = compare_scope(flags) else {
                return usage();
            };
            if compare::compare(reference, current, &scope) {
                ExitCode::SUCCESS
            } else {
                eprintln!("benchmark regression: do not commit this change");
                ExitCode::FAILURE
            }
        }
        [
            "load",
            kind,
            binary,
            "--scenario",
            scenario,
            "--seconds",
            seconds,
        ] => {
            let gateway = match *kind {
                "--wye" => Gateway::Wye(binary, Variant::Plain),
                "--wye-openai" => Gateway::Wye(binary, Variant::Openai),
                "--wye-refused" => Gateway::Wye(binary, Variant::Refused),
                "--krakend" => Gateway::KrakenD(binary),
                _ => return usage(),
            };
            let Ok(seconds) = seconds.parse() else {
                return usage();
            };
            block_on(load::load(gateway, scenario, seconds))
        }
        ["alternate", flags @ ..] => match rounds::Alternate::parse(flags) {
            Some(plan) => {
                plan.run();
                ExitCode::SUCCESS
            }
            None => usage(),
        },
        [
            "gate",
            "--reference",
            reference,
            "--current",
            current,
            "--out",
            out,
            flags @ ..,
        ] => {
            // Checked here, so a typo fails before the rounds run; the
            // flags go to each commit's own `compare` unchanged.
            if compare_scope(flags).is_none() {
                return usage();
            }
            gate::gate(
                Path::new(reference),
                Path::new(current),
                Path::new(out),
                flags,
            )
        }
        ["median", out, runs @ ..] if !runs.is_empty() => {
            compare::median(out, runs);
            ExitCode::SUCCESS
        }
        ["diff", a, b] => {
            compare::diff(a, b);
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

/// Runs `work` to its end, on the clock the mock and the client share.
fn block_on(work: impl Future<Output = ()>) -> ExitCode {
    mock::init_clock();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(work);
    ExitCode::SUCCESS
}

/// `[--only <pattern,...>] [--accept <pattern,...>] [--allow-new]` for `compare`.
fn compare_scope(flags: &[&str]) -> Option<compare::Scope> {
    let mut scope = compare::Scope::default();
    let mut rest = flags;
    loop {
        match rest {
            [] => return Some(scope),
            ["--only", patterns, tail @ ..] => {
                scope.only = patterns.split(',').map(str::to_owned).collect();
                rest = tail;
            }
            ["--accept", patterns, tail @ ..] => {
                scope.accept = patterns.split(',').map(str::to_owned).collect();
                rest = tail;
            }
            ["--allow-new", tail @ ..] => {
                scope.allow_new = true;
                rest = tail;
            }
            _ => return None,
        }
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  wye-bench run --wye <path> --out <results.json> [--repeat N] [--wye-alloc <path>] [--krakend <path>] [--litellm <path>] [--bifrost <path>] [--agentgateway <path>]\n  \
         wye-bench compare <reference.json> <results.json> [--only <pattern,...>] [--accept <pattern,...>] [--allow-new]\n  \
         wye-bench alternate --side <name>=<wye-bench>,<wye>[,<alloc-stats wye>]... [--rounds N] [--repeat R] --out <dir>\n  \
         wye-bench gate --reference <checkout> --current <checkout> --out <dir> [compare flags]\n  \
         wye-bench median <out.json> <results.json>...\n  \
         wye-bench diff <a.json> <b.json>\n  \
         wye-bench load (--wye | --wye-openai | --wye-refused | --krakend) <path> --scenario <upload|tls-upload|paced|capacity|events> --seconds N"
    );
    ExitCode::from(2)
}
