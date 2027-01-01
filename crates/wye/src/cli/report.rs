//! `wye report`: a summary of usage logs (the JSON lines `wye serve` writes
//! to stdout or its `--usage-log`), offline and with no telemetry backend,
//! optionally from a time on.
//!
//! It answers what the gateway cannot per request: totals per session and
//! prompt, spend by request class, model, caller and client, and why the
//! prompt cache missed. A request only knows that it read nothing. The log
//! has the conversation's earlier requests too: whether there were any, to
//! which model, and how long before.

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    io::BufRead,
    path::{Path, PathBuf},
};

use gateway_core::{
    agent::{CacheMiss, RequestClass},
    date::midnight,
    pricing::{CostStatus, PICO_PER_USD, parse_usd},
};
use serde::Deserialize;

use super::{
    Env, Error, Exit,
    args::Parsed,
    duration_secs, emit,
    files::{self, USAGE_LOG_FILE},
    paint::Paint,
};
use crate::{log_files, usage_log::NO_USAGE, utc};

mod render;

use render::render;

/// Rows shown in the session and prompt rankings.
const TOP: usize = 10;

/// The class of a request that names none: from an SDK, or from an agent
/// that doesn't say what its requests are for.
const UNCLASSIFIED: &str = "(unclassified)";
/// The client of a request without a usable `User-Agent`, and of every
/// record written before Wye 0.3.
const UNNAMED: &str = "(unnamed)";

/// The time after which a provider may have dropped a cache that nobody
/// read: the shortest that Anthropic offers.
const PAUSE_MS: u64 = 5 * 60 * 1000;

/// The usage-record fields the report reads; everything else is ignored, so
/// every format version reads alike: v2 renamed only `path`, which the
/// report does not read, and v3 split `upstream_error`'s values, which it
/// counts as written. Its strings borrow from the line.
#[derive(Deserialize)]
struct Record<'a> {
    #[serde(borrow)]
    event: Text<'a>,
    #[serde(default)]
    unix_ms: u64,
    #[serde(default)]
    duration_ms: f64,
    status: Option<u16>,
    #[serde(borrow)]
    outcome: Option<Text<'a>>,
    /// Why an upstream gave no usable response, or broke its response:
    /// a kind such as `connect_refused`, `timeout`, or `closed` (before
    /// format 3, `connect`, `timeout`, or `reset`, on `upstream_error`
    /// outcomes only).
    #[serde(borrow)]
    upstream_error: Option<Text<'a>>,
    #[serde(borrow)]
    upstream: Option<Text<'a>>,
    #[serde(borrow)]
    subject: Option<Text<'a>>,
    #[serde(borrow)]
    client: Option<Text<'a>>,
    #[serde(borrow)]
    model: Option<Text<'a>>,
    #[serde(borrow)]
    session_id: Option<Text<'a>>,
    #[serde(borrow)]
    agent_id: Option<Text<'a>>,
    #[serde(borrow)]
    request_class: Option<Text<'a>>,
    #[serde(borrow)]
    prompt_id: Option<Text<'a>>,
    #[serde(borrow)]
    compaction: Option<Text<'a>>,
    #[serde(borrow)]
    cache_miss: Option<Text<'a>>,
    #[serde(borrow)]
    usage_status: Option<Text<'a>>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    #[serde(borrow)]
    cost_usd: Option<Text<'a>>,
    #[serde(borrow)]
    cost_status: Option<Text<'a>>,
    #[serde(borrow)]
    pricing_version: Option<Text<'a>>,
    /// Target model to the rules it would break.
    #[serde(borrow, default)]
    upgrade_issues: HashMap<Text<'a>, Vec<Text<'a>>>,
    #[serde(borrow, default)]
    tool_durations: Vec<Tool<'a>>,
    #[serde(borrow, default)]
    tool_calls: HashMap<Text<'a>, u64>,
    #[serde(borrow, default)]
    failovers: Vec<FailoverRecord<'a>>,
    /// How many records a `usage_log_dropped` event stands for.
    #[serde(default)]
    records: u64,
}

impl<'a> Record<'a> {
    /// The tools that ran before this request. An agent that has to send a
    /// request again sends the same list with it, so a failed one counts none.
    fn tools(&self) -> &[Tool<'a>] {
        match self.status {
            Some(400..) => &[],
            _ => &self.tool_durations,
        }
    }

    /// Whether it asks for the summary that shortens a conversation. The
    /// header is missing on one that Claude Code writes ahead of time, and
    /// from every other agent.
    fn compacts(&self) -> bool {
        self.compaction.is_some()
            || self.request_class.as_deref() == Some(RequestClass::Compaction.as_str())
    }
}

/// A string in a record, borrowed from the line unless it holds an escape,
/// which serde unescapes into a string of its own. A `&str` would fail on
/// such a string, and drop its record into the skipped lines.
#[derive(Deserialize, PartialEq, Eq, Hash)]
#[serde(transparent)]
struct Text<'a>(#[serde(borrow)] Cow<'a, str>);

impl std::ops::Deref for Text<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// An upstream that rejected the request before another answered.
#[derive(Deserialize)]
struct FailoverRecord<'a> {
    #[serde(borrow)]
    upstream: Option<Text<'a>>,
    /// `429`, `529`, `connect`, or `refused_stream`.
    #[serde(borrow)]
    reason: Text<'a>,
}

#[derive(Deserialize)]
struct Tool<'a> {
    #[serde(borrow)]
    name: Text<'a>,
    ms: u64,
}

#[derive(Default, Clone, Copy)]
struct Tokens {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

impl Tokens {
    fn add(&mut self, r: &Record<'_>) {
        // Saturating: a corrupt line must not wrap the totals.
        let add = |sum: &mut u64, n: Option<u64>| *sum = sum.saturating_add(n.unwrap_or(0));
        add(&mut self.input, r.input_tokens);
        add(&mut self.output, r.output_tokens);
        add(&mut self.cache_read, r.cache_read_input_tokens);
        add(&mut self.cache_write, r.cache_creation_input_tokens);
    }

    fn total(self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    /// Share of prompt tokens read from the cache.
    fn hit_rate(self) -> String {
        let prompt = self.total().saturating_sub(self.output);
        if prompt == 0 {
            "-".into()
        } else {
            format!("{:.1}%", self.cache_read as f64 * 100.0 / prompt as f64)
        }
    }
}

/// Summed cost, exact in pico-USD.
#[derive(Default, Clone, Copy)]
struct Cost {
    pico: u64,
    /// Records with a cost.
    priced: u64,
    /// Records that should have one and don't.
    unpriced: u64,
    /// Some record has only part of its cost.
    partial: bool,
}

impl Cost {
    fn add(&mut self, r: &Record<'_>) {
        // An error, a token count, a refusal: nothing to pay for.
        if r.usage_status.as_deref() == Some(NO_USAGE) {
            return;
        }
        // Without a price for its model, or from Wye 0.2 without `[pricing]`.
        let Some(pico) = r.cost_usd.as_deref().and_then(parse_usd) else {
            self.unpriced += 1;
            return;
        };
        self.pico = self.pico.saturating_add(pico);
        self.priced += 1;
        self.partial |= r.cost_status.as_deref() != Some(CostStatus::Complete.as_str());
    }

    /// Dollars in at most nine characters (display only): `$0.0553`,
    /// `$354.12`, `$12354`. A `+` says that something is missing from them.
    fn show(self) -> String {
        if self.priced == 0 {
            return "-".into();
        }
        let usd = self.pico as f64 / PICO_PER_USD as f64;
        let decimals = match usd {
            ..99.999 => 4,
            ..9999.99 => 2,
            _ => 0,
        };
        let more = if self.partial || self.unpriced > 0 {
            "+"
        } else {
            ""
        };
        format!("${usd:.decimals$}{more}")
    }
}

#[derive(Default)]
struct Group {
    requests: u64,
    tokens: Tokens,
    cost: Cost,
    model_ms: f64,
    tool_ms: u64,
}

impl Group {
    fn add(&mut self, r: &Record<'_>) {
        self.requests += 1;
        self.tokens.add(r);
        self.cost.add(r);
        self.model_ms += r.duration_ms;
        for tool in r.tools() {
            self.tool_ms = self.tool_ms.saturating_add(tool.ms);
        }
    }
}

#[derive(Default)]
struct Session {
    group: Group,
    /// From the first record that has one: a refused request may not.
    subject: Option<String>,
    compactions: u64,
}

impl Session {
    /// Whether a record from `subject` with this session's id belongs to it.
    /// Two people's never do: some agents give out ids that are unique on one
    /// machine only, as Goose counts the sessions of a day (`20261230_1`).
    fn may_be_of(&self, subject: Option<&str>) -> bool {
        match (self.subject.as_deref(), subject) {
            (Some(own), Some(subject)) => own == subject,
            _ => true,
        }
    }
}

/// One conversation's request that read or wrote the prompt cache.
struct CacheUse {
    began: u64,
    ended: u64,
    model: String,
    /// The tokens it wrote.
    written: u64,
    /// If it read nothing, what the request itself says about that.
    miss: Option<CacheMiss>,
}

/// The cache misses for one reason.
#[derive(Default)]
struct Misses {
    requests: u64,
    /// The tokens they wrote.
    written: u64,
}

/// Applies `f` to `map`'s value for `key`, a default one if there is none:
/// an owned key is made only for a key not seen before.
fn at<V: Default>(map: &mut HashMap<String, V>, key: &str, f: impl FnOnce(&mut V)) {
    match map.get_mut(key) {
        Some(value) => f(value),
        None => f(map.entry(key.to_owned()).or_default()),
    }
}

/// The records a report covers, by `unix_ms`: from `since` on. An end is
/// a filter for a pipe (`jq 'select(.unix_ms < ...)'`), not a flag.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
struct Window {
    since: Option<u64>,
}

impl Window {
    /// The window `--since` names, `now` in Unix seconds.
    fn parse(since: Option<&str>, now: u64) -> Result<Self, String> {
        let since = since
            .map(|when| {
                midnight(when)
                    .or_else(|| duration_secs(when).map(|ago| now.saturating_sub(ago)))
                    .map(|secs| secs.saturating_mul(1000))
                    .ok_or_else(|| {
                        format!(
                            concat!(
                                "--since {}: write it as a time ago (",
                                gateway_core::duration_syntax!(),
                                ") or a UTC date (2026-11-01)"
                            ),
                            when
                        )
                    })
            })
            .transpose()?;
        Ok(Self { since })
    }

    fn contains(self, unix_ms: u64) -> bool {
        self.since.is_none_or(|since| unix_ms >= since)
    }

    /// The window in words, `since 2026-11-01 00:00:00 UTC`; `None` for all
    /// records.
    fn show(self) -> Option<String> {
        self.since
            .map(|since| format!("since {}", utc::readable(since / 1000)))
    }
}

#[derive(Default)]
struct Summary {
    window: Window,
    /// Records outside the window.
    outside: u64,
    total: Group,
    /// Lines `wye serve` writes about itself (`wye: listening on ...`, or
    /// what OpenTelemetry missed).
    notices: u64,
    skipped: u64,
    /// Records the gateway couldn't write.
    lost: u64,
    outcomes: HashMap<String, u64>,
    /// Requests answered with a 4xx or 5xx status, by status.
    errors: HashMap<u16, u64>,
    /// `upstream_error` and `truncated` outcomes by why.
    upstream_errors: HashMap<String, u64>,
    /// The versions of the price lists the costs were counted with.
    price_lists: BTreeSet<String>,
    classes: HashMap<String, Group>,
    /// Models that ran, as the providers name them.
    models: HashMap<String, Group>,
    /// Callers with a gateway token, by its subject.
    callers: HashMap<String, Group>,
    /// Programs, by their names without a version.
    clients: HashMap<String, Group>,
    /// Route upstreams, by the id records name them by.
    upstreams: HashMap<String, Group>,
    /// Rejections that moved requests on, by (upstream, reason).
    failovers: HashMap<(String, String), u64>,
    /// By id. More than one of an id are those of different people.
    sessions: HashMap<String, Vec<Session>>,
    prompts: HashMap<String, Group>,
    /// Per tool: calls with a reported duration, their total ms, and calls
    /// responses requested.
    tools: HashMap<String, (u64, u64, u64)>,
    /// By session, subject, and subagent (empty where there is none), in no
    /// order. Requests before the window are here too, since they tell why a
    /// later one missed.
    conversations: HashMap<[String; 3], Vec<CacheUse>>,
    /// Per (target, rule): requests and the subjects that sent them.
    upgrades: HashMap<(String, String), (u64, Vec<String>)>,
}

impl Summary {
    fn add(&mut self, r: &Record<'_>) {
        self.total.add(r);
        at(
            &mut self.outcomes,
            r.outcome.as_deref().unwrap_or_default(),
            |n| *n += 1,
        );
        if let Some(status) = r.status.filter(|s| *s >= 400) {
            *self.errors.entry(status).or_default() += 1;
        }
        if let Some(error) = r.upstream_error.as_deref() {
            at(&mut self.upstream_errors, error, |n| *n += 1);
        }
        let class = r.request_class.as_deref().unwrap_or(UNCLASSIFIED);
        at(&mut self.classes, class, |group| group.add(r));
        let client = r.client.as_deref().unwrap_or(UNNAMED);
        let name = client.split('/').next().unwrap_or(client);
        at(&mut self.clients, name, |group| group.add(r));
        for (groups, name) in [
            (&mut self.models, &r.model),
            (&mut self.callers, &r.subject),
            (&mut self.upstreams, &r.upstream),
        ] {
            if let Some(name) = name {
                at(groups, name, |group| group.add(r));
            }
        }
        if let Some(version) = r.pricing_version.as_deref()
            && r.cost_usd.is_some()
            && !self.price_lists.contains(version)
        {
            self.price_lists.insert(version.to_owned());
        }
        // Rare: a failover, an upgrade issue.
        for failover in &r.failovers {
            let upstream = failover.upstream.as_deref().unwrap_or_default();
            *self
                .failovers
                .entry((upstream.to_owned(), failover.reason.to_string()))
                .or_default() += 1;
        }
        for (target, rules) in &r.upgrade_issues {
            for rule in rules {
                let entry = self
                    .upgrades
                    .entry((target.to_string(), rule.to_string()))
                    .or_default();
                entry.0 += 1;
                let subject = r.subject.as_deref().unwrap_or("(no token)");
                if !entry.1.iter().any(|s| s == subject) {
                    entry.1.push(subject.to_owned());
                }
            }
        }
        for tool in r.tools() {
            at(&mut self.tools, &tool.name, |entry| {
                entry.0 += 1;
                entry.1 = entry.1.saturating_add(tool.ms);
            });
        }
        for (name, count) in &r.tool_calls {
            at(&mut self.tools, name, |entry| {
                entry.2 = entry.2.saturating_add(*count);
            });
        }
        if let Some(prompt) = r.prompt_id.as_deref() {
            at(&mut self.prompts, prompt, |group| group.add(r));
        }
        if let Some(id) = r.session_id.as_deref() {
            let subject = r.subject.as_deref();
            at(&mut self.sessions, id, |sessions: &mut Vec<Session>| {
                let session = match sessions.iter_mut().find(|s| s.may_be_of(subject)) {
                    Some(session) => session,
                    None => sessions.push_mut(Session::default()),
                };
                session.group.add(r);
                session.compactions += u64::from(r.compacts());
                if session.subject.is_none() {
                    session.subject = subject.map(str::to_owned);
                }
            });
        }
    }

    /// Notes that `r` used its conversation's prompt cache, if it did.
    fn add_cache_use(&mut self, r: &Record<'_>) {
        let written = r.cache_creation_input_tokens.unwrap_or(0);
        if written == 0 && r.cache_read_input_tokens.unwrap_or(0) == 0 {
            return;
        }
        let miss = r.cache_miss.as_deref().map(|label| {
            if r.compacts() {
                CacheMiss::Compaction
            } else if label == CacheMiss::AfterCompaction.as_str() {
                CacheMiss::AfterCompaction
            } else {
                CacheMiss::Unexplained
            }
        });
        let owned = |text: &Option<Text<'_>>| text.as_deref().unwrap_or_default().to_owned();
        self.conversations
            .entry([&r.session_id, &r.subject, &r.agent_id].map(owned))
            .or_default()
            .push(CacheUse {
                began: r.unix_ms.saturating_sub(r.duration_ms as u64),
                ended: r.unix_ms,
                model: owned(&r.model),
                written,
                miss,
            });
    }

    /// The window's cache misses by reason.
    fn misses(&self) -> HashMap<&'static str, Misses> {
        let mut misses: HashMap<_, Misses> = HashMap::new();
        for ([session, _, agent], uses) in &self.conversations {
            let mut uses: Vec<_> = uses.iter().collect();
            uses.sort_by_key(|u| u.began);
            // When each model's cache was last used: every model has its own.
            let mut last: HashMap<&str, u64> = HashMap::new();
            for u in uses {
                let idle = last.get(&*u.model).map(|at| u.began.saturating_sub(*at));
                if let Some(miss) = u.miss
                    && self.window.contains(u.ended)
                {
                    let reason = match (miss, idle) {
                        (CacheMiss::Compaction, _) => "compaction",
                        (CacheMiss::AfterCompaction, _) => "after a compaction",
                        _ if session.is_empty() => "no session id",
                        (_, Some(PAUSE_MS..)) => "after a pause",
                        (_, Some(_)) => "unexplained",
                        (_, None) if !last.is_empty() => "another model",
                        (_, None) if agent.is_empty() => "start of a session",
                        (_, None) => "start of a subagent",
                    };
                    let sum = misses.entry(reason).or_default();
                    sum.requests += 1;
                    sum.written = sum.written.saturating_add(u.written);
                }
                let at = last.entry(&u.model).or_default();
                *at = u.ended.max(*at);
            }
        }
        misses
    }

    /// Adds a usage log's records in the window. Lines that are not request
    /// records (shutdown notices, other output) are skipped and counted.
    /// Records of every format version are read: those without `v` too.
    fn read(&mut self, mut input: impl BufRead) -> std::io::Result<()> {
        // One buffer for every line, which each record borrows from. A line
        // may hold any bytes: a crash can cut a character in half.
        let mut line = Vec::new();
        // An event has no time of its own, so it gets that of the last record.
        let mut in_window = self.window == Window::default();
        loop {
            line.clear();
            if input.read_until(b'\n', &mut line)? == 0 {
                return Ok(());
            }
            let Ok(r) = serde_json::from_slice::<Record<'_>>(&line) else {
                if line.starts_with(b"wye: ") {
                    self.notices += 1;
                } else {
                    self.skipped += 1;
                }
                continue;
            };
            match &*r.event {
                "request" => {
                    self.add_cache_use(&r);
                    in_window = self.window.contains(r.unix_ms);
                    if in_window {
                        self.add(&r);
                    } else {
                        self.outside += 1;
                    }
                }
                "usage_log_dropped" if in_window => {
                    self.lost = self.lost.saturating_add(r.records);
                }
                "usage_log_dropped" | "otlp_dropped" => self.notices += 1,
                _ => self.skipped += 1,
            }
        }
    }
}

/// `wye report`: the summary of the usage logs it was given, or of the one
/// in the home directory with its rotated files, printed.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Result<Exit, Error> {
    let mut summary = Summary {
        window: Window::parse(parsed.value("since"), utc::now()).map_err(Error::Usage)?,
        ..Summary::default()
    };
    let paths = match parsed.positional.as_slice() {
        [] => home_logs(env)?,
        given => given.iter().map(PathBuf::from).collect(),
    };
    for path in paths {
        let read = if path == Path::new("-") {
            summary.read(std::io::stdin().lock())
        } else {
            std::fs::File::open(&path).and_then(|file| summary.read(std::io::BufReader::new(file)))
        };
        read.map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    }
    emit(&render(&summary, Paint::stdout()));
    Ok(Exit::Done)
}

/// The usage log in the home directory and its rotated files, oldest first:
/// rotated ones by name (their UTC times), then the log itself.
fn home_logs(env: &impl Env) -> Result<Vec<PathBuf>, String> {
    let log = files::in_home(USAGE_LOG_FILE, env)?;
    let mut paths: Vec<PathBuf> = std::fs::read_dir(log.parent().unwrap_or(Path::new(".")))
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name();
            log_files::is_rotated(&log, name.to_str()?).then(|| entry.path())
        })
        .collect();
    paths.sort();
    if log.exists() {
        paths.push(log);
    } else if paths.is_empty() {
        let log = files::tilde(&log, env);
        return Err(format!(
            "no usage log at {log} yet. The gateway writes a line there for each request. \
             For another log, name its file, or - for standard input"
        ));
    }
    Ok(paths)
}

#[cfg(test)]
mod tests;
