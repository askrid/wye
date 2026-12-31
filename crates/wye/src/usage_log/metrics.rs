//! What the gateway has counted since it started, for a collector
//! (`otlp_endpoint`) and for Prometheus (`prometheus_listen`).
//!
//! The writer task counts every usage record, whether or not anybody reads the
//! totals. They are the process's: the gateway that a changed config makes goes
//! on with them. They only grow, so a lost export loses nothing. Each metric
//! keeps at most [`MAX_SERIES`] attribute sets; records beyond that are counted
//! in `wye.records.dropped` instead of growing memory. Each process counts its
//! own requests, and the backend adds up the replicas.

use std::sync::{
    Mutex, MutexGuard, PoisonError,
    atomic::{AtomicU64, Ordering},
};

use gateway_core::{agent::CacheMiss, route::FailoverReason};
use ring::rand::{SecureRandom, SystemRandom};

use super::{Line, otlp::Hex, unix_nanos};
use crate::gauge::Gauge;

mod list;
mod otlp;
mod prometheus;

/// Attribute sets kept per metric.
const MAX_SERIES: usize = 256;
/// Upper bounds of the buckets for a request's times, in seconds. Requests run
/// from milliseconds (an error) to minutes (a long stream).
const DURATION_BOUNDS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0,
];

/// The metrics of this process, which its gateways share.
pub(crate) struct Metrics {
    /// `service.instance.id`. Without a name of its own, a backend takes the
    /// counters of several gateways for one that jumps back and forth.
    pub(super) instance: String,
    start_ns: u64,
    /// Requests whose answer hasn't ended.
    active: Gauge,
    counts: Mutex<Counts>,
    /// Records that the usage log doesn't have.
    pub(super) lost_to_log: AtomicU64,
    /// Log records and spans that the collector doesn't have.
    pub(super) lost_to_otlp: AtomicU64,
}

impl Metrics {
    /// `active` counts the requests whose answer hasn't ended.
    pub(crate) fn new(active: Gauge) -> Self {
        let mut instance = [0; 16];
        let _ = SystemRandom::new().fill(&mut instance);
        Self {
            instance: Hex(&instance).to_string(),
            start_ns: unix_nanos(),
            active,
            counts: Mutex::default(),
            lost_to_log: AtomicU64::new(0),
            lost_to_otlp: AtomicU64::new(0),
        }
    }

    /// Adds one usage record.
    pub(super) fn record(&self, line: &Line<'_>) {
        self.counts().record(line);
    }

    /// The metrics as an OTLP export of `resource`.
    pub(super) fn otlp(&self, resource: &[u8]) -> Vec<u8> {
        let mut otlp = otlp::Otlp::new(resource, self.start_ns, unix_nanos());
        self.write(&mut otlp);
        otlp.finish()
    }

    /// The metrics as Prometheus reads them.
    pub(crate) fn prometheus(&self) -> String {
        let mut text = prometheus::Text::default();
        self.write(&mut text);
        text.0
    }

    /// The writer task takes the lock for each record, and an export or
    /// Prometheus for as long as it takes to write them down.
    fn counts(&self) -> MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records that the log or the collector doesn't have.
    fn lost(&self) -> u64 {
        let [log, otlp] = [&self.lost_to_log, &self.lost_to_otlp];
        log.load(Ordering::Relaxed)
            .saturating_add(otlp.load(Ordering::Relaxed))
    }
}

/// One attribute set and its total.
struct Counted<K> {
    key: K,
    count: u64,
}

/// Outcomes are keyed by name: an `upstream_error`'s kind is not an attribute.
struct RequestKey {
    route: Box<str>,
    upstream: Option<Box<str>>,
    status: u16,
    outcome: &'static str,
}

struct DurationSeries {
    route: Box<str>,
    outcome: &'static str,
    times: Histogram,
}

/// How long something took, in seconds.
#[derive(Default)]
struct Histogram {
    /// How many are within each of [`DURATION_BOUNDS`] and over the one
    /// before; the last has those over all of them.
    buckets: [u64; DURATION_BOUNDS.len() + 1],
    sum: f64,
}

impl Histogram {
    fn add(&mut self, seconds: f64) {
        let over = DURATION_BOUNDS.iter().take_while(|&&bound| seconds > bound);
        if let Some(count) = self.buckets.get_mut(over.count()) {
            *count += 1;
        }
        self.sum += seconds;
    }

    fn is_empty(&self) -> bool {
        self.buckets.iter().all(|&count| count == 0)
    }
}

/// The kinds of token, as `gen_ai.token.type` names them.
const TOKEN_KINDS: [&str; 4] = ["input", "output", "cache_read", "cache_creation"];

/// How much a provider's model was used by one class of requests.
struct ModelSeries {
    model: Box<str>,
    upstream: Option<Box<str>>,
    /// The agent's request class: Claude Code's hint header, or Codex's
    /// subagent header.
    request_class: Option<&'static str>,
    /// Of each of [`TOKEN_KINDS`].
    tokens: [u64; TOKEN_KINDS.len()],
    /// In pico-USD, exported as USD.
    cost: u64,
    /// To the first token of each streamed answer.
    first_token: Histogram,
}

struct UpgradeKey {
    target: Box<str>,
    rule: &'static str,
}

struct FailoverKey {
    /// The upstream that rejected it.
    upstream: Option<Box<str>>,
    reason: FailoverReason,
}

/// The totals by their attributes.
#[derive(Default)]
struct Counts {
    requests: Vec<Counted<RequestKey>>,
    durations: Vec<DurationSeries>,
    models: Vec<ModelSeries>,
    /// Upgrade issues: one per target model and rule a checked request breaks.
    upgrades: Vec<Counted<UpgradeKey>>,
    /// Rejected attempts that moved a request to the route's next upstream.
    failovers: Vec<Counted<FailoverKey>>,
    /// Tool calls responses requested, by tool name.
    tool_calls: Vec<Counted<Box<str>>>,
    /// Requests that wrote the prompt cache without reading it, per reason in
    /// [`CacheMiss::ALL`] order.
    cache_misses: [u64; CacheMiss::ALL.len()],
    /// Records beyond [`MAX_SERIES`].
    overflow: u64,
}

impl Counts {
    /// Adds one usage record. Series are few (routes × statuses × outcomes,
    /// models × providers), so a linear search beats hashing here.
    fn record(&mut self, line: &Line<'_>) {
        let overflow = &mut self.overflow;
        let outcome = line.outcome.as_str();
        bump(
            &mut self.requests,
            overflow,
            1,
            |k| {
                &*k.route == line.endpoint
                    && k.upstream.as_deref() == line.upstream
                    && k.status == line.status
                    && k.outcome == outcome
            },
            || RequestKey {
                route: line.endpoint.into(),
                upstream: line.upstream.map(Into::into),
                status: line.status,
                outcome,
            },
        );
        let duration = series(
            &mut self.durations,
            overflow,
            |s| &*s.route == line.endpoint && s.outcome == outcome,
            || DurationSeries {
                route: line.endpoint.into(),
                outcome,
                times: Histogram::default(),
            },
        );
        if let Some(s) = duration {
            s.times.add(line.duration_ms / 1000.0);
        }
        if let Some(count) = line
            .cache_miss
            .and_then(|miss| CacheMiss::ALL.iter().position(|&r| r == miss))
            .and_then(|i| self.cache_misses.get_mut(i))
        {
            *count += 1;
        }
        for (name, count) in line.tool_calls.into_iter().flat_map(|t| t.iter()) {
            bump(
                &mut self.tool_calls,
                overflow,
                u64::from(count),
                |n| &**n == name,
                || name.into(),
            );
        }
        for (target, rule) in line.upgrade_issues.iter().flat_map(|i| i.iter()) {
            bump(
                &mut self.upgrades,
                overflow,
                1,
                |k| &*k.target == target && k.rule == rule,
                || UpgradeKey {
                    target: target.into(),
                    rule,
                },
            );
        }
        for failover in line.failovers {
            let upstream = Some(&*failover.upstream);
            bump(
                &mut self.failovers,
                overflow,
                1,
                |k| k.upstream.as_deref() == upstream && k.reason == failover.reason,
                || FailoverKey {
                    upstream: upstream.map(Into::into),
                    reason: failover.reason,
                },
            );
        }
        let Some(model) = line.model else { return };
        let used = series(
            &mut self.models,
            overflow,
            |s| {
                &*s.model == model
                    && s.request_class == line.request_class
                    && s.upstream.as_deref() == line.upstream
            },
            || ModelSeries {
                model: model.into(),
                upstream: line.upstream.map(Into::into),
                request_class: line.request_class,
                tokens: Default::default(),
                cost: 0,
                first_token: Histogram::default(),
            },
        );
        let Some(used) = used else { return };
        used.cost = used.cost.saturating_add(line.cost.unwrap_or(0));
        if let Some(ms) = line.first_token_ms {
            used.first_token.add(ms / 1000.0);
        }
        let counts = [
            line.input_tokens,
            line.output_tokens,
            line.cache_read_input_tokens,
            line.cache_creation_input_tokens,
        ];
        for (total, count) in used.tokens.iter_mut().zip(counts) {
            *total = total.saturating_add(count.unwrap_or(0));
        }
    }
}

/// Adds `by` to the total of the key that `matches`, or of a new one from
/// `new` (see [`series`]).
fn bump<K>(
    list: &mut Vec<Counted<K>>,
    overflow: &mut u64,
    by: u64,
    matches: impl Fn(&K) -> bool,
    new: impl FnOnce() -> K,
) {
    let counted = series(
        list,
        overflow,
        |s| matches(&s.key),
        || Counted {
            key: new(),
            count: 0,
        },
    );
    if let Some(s) = counted {
        s.count = s.count.saturating_add(by);
    }
}

/// The series in `list` that `matches`, or a new one from `new` while fewer
/// than [`MAX_SERIES`] exist; beyond that `None`, counted in `overflow`.
fn series<'s, S>(
    list: &'s mut Vec<S>,
    overflow: &mut u64,
    matches: impl Fn(&S) -> bool,
    new: impl FnOnce() -> S,
) -> Option<&'s mut S> {
    match list.iter().position(matches) {
        Some(i) => list.get_mut(i),
        None if list.len() < MAX_SERIES => {
            list.push(new());
            list.last_mut()
        }
        None => {
            *overflow += 1;
            None
        }
    }
}

#[cfg(test)]
mod tests;
