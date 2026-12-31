//! The report as text: totals, tables by request class, model, caller,
//! client, and upstream, cache misses, upgrade issues, failovers, tools, and
//! the top sessions and prompts.
//! Every line fits 80 columns: counts of tokens are compact (`635M`), times
//! read as `4h01m`, and a long name has a line of its own or is cut.

use std::{cmp::Reverse, collections::HashMap, fmt::Write as _};

use super::{Group, Summary, TOP, UNCLASSIFIED, UNNAMED};
use crate::cli::{
    paint::Paint,
    text::{plural, wrap},
};

/// Width of a table's first column.
const NAME: usize = 14;
/// Width of the two times at the end of a table.
const TIMES: usize = 12;
/// Width of a tool name.
const TOOL: usize = 36;

/// The report of `s`, colored by `paint`.
pub(super) fn render(s: &Summary, paint: Paint) -> String {
    let mut out = String::new();
    // The window, when one was given: ` since 2026-11-01 00:00:00 UTC`.
    let window = s.window.show().map(|w| format!(" {w}")).unwrap_or_default();
    let lost = match s.lost {
        0 => String::new(),
        n => format!("lost records: {n} could not be written, so the totals are too low\n"),
    };
    if s.total.requests == 0 {
        out.push_str(&wrap(
            &format!(
                "No request records{window}{}. The gateway writes one to its usage log \
                 for each request it gets.",
                skipped(s),
            ),
            0,
        ));
        out.push_str(&lost);
        return out;
    }
    let columns = Columns {
        // Where no model has a price, the column would read "-".
        cost: s.total.cost.priced > 0,
        times: true,
        paint,
    };
    out.push_str(&wrap(
        &format!(
            "{} in {}{window}{}; outcomes: {}",
            plural(s.total.requests, "request", "requests"),
            plural(
                s.sessions.values().flatten().count() as u64,
                "session",
                "sessions"
            ),
            skipped(s),
            pairs(&s.outcomes)
        ),
        0,
    ));
    // An upstream's error status (a 429, a 529, a client error) is an answer
    // like any other, so its outcome reads completed; Wye's own read refused,
    // upstream_error, or gateway_error.
    if !s.errors.is_empty() {
        out.push_str(&wrap(&format!("error statuses: {}", pairs(&s.errors)), 0));
    }
    if !s.upstream_errors.is_empty() {
        let errors = pairs(&s.upstream_errors);
        out.push_str(&wrap(&format!("upstream errors: {errors}"), 0));
    }
    out.push_str(&lost);
    if !s.price_lists.is_empty() {
        let lists: Vec<_> = s.price_lists.iter().map(String::as_str).collect();
        let without = match s.total.cost.unpriced {
            0 => String::new(),
            n => format!("; {} without a cost", plural(n, "request", "requests")),
        };
        let prices = format!("prices: {}{without}", lists.join(", "));
        out.push_str(&wrap(&prices, 0));
    }

    let classified = s.classes.keys().any(|class| class != UNCLASSIFIED);
    let (title, first) = if classified {
        ("By request class", "class")
    } else {
        ("Total", "")
    };
    columns.title(&mut out, title);
    columns.header(&mut out, first);
    columns.row(&mut out, "all", &s.total);
    if classified {
        columns.rows(&mut out, &s.classes);
    }

    // Models and callers have long names, which take the room of the times.
    let wide = Columns {
        times: false,
        ..columns
    };
    let clients = s.clients.keys().filter(|name| *name != UNNAMED).count();
    for (columns, title, first, groups, count) in [
        (wide, "By model", "model", &s.models, s.models.len()),
        (wide, "By caller", "caller", &s.callers, s.callers.len()),
        (columns, "By client", "client", &s.clients, clients),
        (
            columns,
            "By upstream",
            "upstream",
            &s.upstreams,
            s.upstreams.len(),
        ),
    ] {
        // A single one would repeat the "all" row.
        if count > 1 {
            columns.title(&mut out, title);
            columns.header(&mut out, first);
            columns.rows(&mut out, groups);
        }
    }
    if !s.failovers.is_empty() {
        columns.title(
            &mut out,
            "Failovers: rejections that moved a request to the next upstream",
        );
        let _ = writeln!(
            out,
            "  {:24} {:>14} {:>8}",
            "upstream", "reason", "requests"
        );
        let mut failovers: Vec<_> = s.failovers.iter().collect();
        failovers.sort();
        for ((upstream, reason), count) in failovers {
            let _ = writeln!(out, "  {:24} {reason:>14} {count:>8}", cut(upstream, 24));
        }
    }

    let mut misses: Vec<_> = s.misses().into_iter().collect();
    if !misses.is_empty() {
        columns.title(&mut out, "Cache misses: cache written, nothing read");
        let _ = writeln!(out, "  {:19} {:>8} {:>7}", "reason", "requests", "written");
        misses.sort_by_key(|&(reason, ref m)| (Reverse(m.written), reason));
        for (reason, m) in misses {
            let written = compact(m.written);
            let _ = writeln!(out, "  {reason:19} {:>8} {written:>7}", m.requests);
        }
    }

    if !s.upgrades.is_empty() {
        columns.title(
            &mut out,
            "Upgrade issues: requests a target model would reject",
        );
        let mut upgrades: Vec<_> = s.upgrades.iter().collect();
        upgrades.sort_by_key(|&(k, v)| (Reverse(v.0), k));
        for ((target, rule), (requests, clients)) in upgrades {
            let mut clients = clients.clone();
            clients.sort();
            let _ = writeln!(
                out,
                "  {:<24} {:<20} {requests:>7}",
                cut(target, 24),
                cut(rule, 20)
            );
            out.push_str(&wrap(&format!("from {}", clients.join(", ")), 4));
        }
    }

    if !s.tools.is_empty() {
        columns.title(
            &mut out,
            "Top tools: calls the model requested; calls the client timed, and their time",
        );
        let mut tools: Vec<_> = s.tools.iter().collect();
        tools.sort_by_key(|&(n, t)| (Reverse((t.1, t.2)), n));
        tools.truncate(TOP);
        // MCP tool names (`mcp__server__tool`) run long.
        let width = tools
            .iter()
            .map(|(name, _)| name.chars().count())
            .fold(20, usize::max)
            .min(TOOL);
        let _ = writeln!(
            out,
            "  {:<width$} {:>9} {:>7} {:>6}",
            "tool", "requested", "timed", "time"
        );
        for (name, (timed, ms, requested)) in tools {
            let _ = writeln!(
                out,
                "  {:<width$} {requested:>9} {timed:>7} {:>6}",
                cut(name, width),
                duration(*ms as f64)
            );
        }
    }

    // A session without tokens (a refused probe, a count) has no place in a
    // ranking by tokens.
    let mut sessions: Vec<_> = s
        .sessions
        .iter()
        .flat_map(|(id, sessions)| sessions.iter().map(move |session| (id, session)))
        .filter(|(_, session)| session.group.tokens.total() > 0)
        .collect();
    sessions.sort_by_key(|&(id, session)| {
        let tokens = session.group.tokens.total();
        (Reverse(tokens), id, &session.subject)
    });
    if !sessions.is_empty() {
        columns.title(&mut out, "Top sessions by tokens");
        columns.header(&mut out, "session");
    }
    for (id, session) in sessions.iter().take(TOP) {
        columns.row(&mut out, short(id, s.sessions.keys()), &session.group);
        // The subject and compactions on a line of their own: a subject
        // runs longer than the first column.
        let mut details: Vec<String> = session.subject.iter().cloned().collect();
        if session.compactions > 0 {
            details.push(plural(session.compactions, "compaction", "compactions"));
        }
        if !details.is_empty() {
            out.push_str(&wrap(&details.join(", "), 4));
        }
    }

    if !s.prompts.is_empty() {
        columns.title(&mut out, "Top prompts by tokens");
        columns.header(&mut out, "prompt");
        let mut prompts: Vec<_> = s.prompts.iter().collect();
        prompts.sort_by_key(|&(n, g)| (Reverse(g.tokens.total()), n));
        for (id, group) in prompts.iter().take(TOP) {
            columns.row(&mut out, short(id, s.prompts.keys()), group);
        }
    }
    out
}

/// The columns of a token table: 79 columns with a cost, 69 without.
#[derive(Clone, Copy)]
struct Columns {
    cost: bool,
    times: bool,
    paint: Paint,
}

impl Columns {
    /// Width of the first column, which has the room of the times too where
    /// there are none.
    fn name(self) -> usize {
        if self.times { NAME } else { NAME + TIMES }
    }

    /// A section title, after a blank line.
    fn title(&self, out: &mut String, title: &str) {
        let _ = writeln!(out, "\n{}", self.paint.bold(title));
    }

    /// Two header lines: "cache" over the prompt-cache columns and "time"
    /// over the time columns, then the column names.
    fn header(&self, out: &mut String, first: &str) {
        let name = self.name();
        let _ = write!(
            out,
            "  {:name$} {:5} {:6} {:6} {:>6} {:>6}",
            "", "", "", "", "cache", "cache"
        );
        if self.times {
            // Above "hit" and "cost".
            let gap = if self.cost { 17 } else { 7 };
            let _ = write!(out, "{:gap$} {:>5} {:>5}", "", "time", "time");
        }
        let _ = write!(
            out,
            "\n  {first:<name$} {:>5} {:>6} {:>6} {:>6} {:>6} {:>6}",
            "reqs", "input", "output", "read", "write", "hit"
        );
        if self.cost {
            let _ = write!(out, " {:>9}", "cost");
        }
        if self.times {
            let _ = write!(out, " {:>5} {:>5}", "model", "tools");
        }
        out.push('\n');
    }

    /// A row for each group, the one with the most tokens first.
    fn rows(&self, out: &mut String, groups: &HashMap<String, Group>) {
        let mut groups: Vec<_> = groups.iter().collect();
        groups.sort_by_key(|&(name, group)| (Reverse(group.tokens.total()), name));
        for (name, group) in groups {
            self.row(out, name, group);
        }
    }

    fn row(&self, out: &mut String, name: &str, g: &Group) {
        let width = self.name();
        let mut name = cut(name, 78);
        // Two names may differ only at their ends.
        if name.chars().count() > width {
            let _ = writeln!(out, "  {name}");
            name.clear();
        }
        let t = g.tokens;
        let requests = match g.requests {
            n @ ..100_000 => n.to_string(),
            n => compact(n),
        };
        let _ = write!(
            out,
            "  {name:<width$} {requests:>5} {:>6} {:>6} {:>6} {:>6} {:>6}",
            compact(t.input),
            compact(t.output),
            compact(t.cache_read),
            compact(t.cache_write),
            t.hit_rate(),
        );
        if self.cost {
            let _ = write!(out, " {:>9}", g.cost.show());
        }
        if self.times {
            let model = duration(g.model_ms);
            let tools = duration(g.tool_ms as f64);
            let _ = write!(out, " {model:>5} {tools:>5}");
        }
        out.push('\n');
    }
}

/// What was left out, in parentheses after a space: records outside the
/// window, when one was given, and the lines that are not records (the
/// gateway's own notices, anything else) when there are any; empty when
/// there is nothing to say.
fn skipped(s: &Summary) -> String {
    let mut parts = Vec::new();
    if s.window.show().is_some() {
        parts.push(format!(
            "{} outside it",
            plural(s.outside, "record", "records")
        ));
    }
    let notices = plural(s.notices, "gateway notice", "gateway notices");
    let others = plural(s.skipped, "other line", "other lines");
    match (s.notices, s.skipped) {
        (0, 0) => {}
        (_, 0) => parts.push(format!("{notices} skipped")),
        (0, _) => parts.push(format!("{others} skipped")),
        _ => parts.push(format!("{notices} and {others} skipped")),
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

/// `name count` pairs, in name order, comma-separated. A no-break space
/// joins each name to its count, so wrapping never parts them.
fn pairs(counts: &HashMap<impl std::fmt::Display + Ord, u64>) -> String {
    let mut pairs: Vec<_> = counts.iter().collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}\u{a0}{v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A count in at most four characters: `950`, `9.5K`, `445K`, `1.2M`.
fn compact(n: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1_000_000_000, "G"), (1_000_000, "M"), (1_000, "K")];
    for (scale, unit) in UNITS {
        // 999,500 would print as 1000K: five characters.
        if n >= scale - scale / 2000 {
            let value = n as f64 / scale as f64;
            // 9.95 would print as 10.0: five characters.
            return if value < 9.95 {
                format!("{value:.1}{unit}")
            } else {
                format!("{value:.0}{unit}")
            };
        }
    }
    n.to_string()
}

/// A duration in at most five characters: `<0.1s`, `0.7s`, `14s`, `4m40s`,
/// `37m`, `4h01m`, `42h`; `-` for none.
fn duration(ms: f64) -> String {
    let secs = ms / 1000.0;
    match secs {
        s if s <= 0.0 => "-".to_owned(),
        s if s < 0.05 => "<0.1s".to_owned(),
        s if s < 9.95 => format!("{s:.1}s"),
        s if s < 59.5 => format!("{s:.0}s"),
        _ => {
            let s = secs.round() as u64;
            match s {
                s if s < 600 => format!("{}m{:02}s", s / 60, s % 60),
                s if s < 3600 => format!("{}m", s / 60),
                s if s < 36_000 => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
                s => format!("{}h", (s + 1800) / 3600),
            }
        }
    }
}

/// `text` in at most `width` characters, cut with `…`.
fn cut(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        text.to_owned()
    } else {
        let kept: String = text.chars().take(width.saturating_sub(1)).collect();
        format!("{kept}…")
    }
}

/// The first characters of `id`: as many as tell it from all the other
/// `ids`, and 8 at least. Agents differ in where that is: Goose counts the
/// sessions of a day at the end, `20261230_1`.
fn short<'i>(id: &'i str, ids: impl Iterator<Item = &'i String>) -> &'i str {
    let shared = |other: &String| {
        id.bytes()
            .zip(other.bytes())
            .take_while(|(a, b)| a == b)
            .count()
    };
    let most = ids.filter(|other| *other != id).map(shared).max();
    let length = most.map_or(8, |shared| (shared + 1).max(8));
    id.get(..length).unwrap_or(id)
}
