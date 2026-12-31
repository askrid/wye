//! Choosing the upstream for a request.
//!
//! The choice is a pure function of the request's model, its affinity key,
//! and the config, so every replica and `wye explain` make the same one with
//! no shared state. The model decides which upstreams serve the request.
//! Prompt caches are per provider account, so a session stays on one of
//! them: weighted rendezvous hashing keyed by the session id (or the gateway
//! token's subject) sends a key to the upstream with the highest score, and a
//! key moves only when its upstream leaves the route. Standby upstreams take
//! no keys. With several upstreams, the rest of the ranking is the order of
//! failover's next attempts, the same on every replica too: the others that
//! are not standby by falling score, then the standbys in config order.

use xxhash_rust::xxh3::{xxh3_64, xxh3_64_with_seed};

use crate::config::{Provider, Upstream};

/// Most upstreams in a route.
pub(crate) const MAX_UPSTREAMS: usize = 16;
/// Largest `weight`.
pub(crate) const MAX_WEIGHT: u32 = 1000;

/// Largest request body a route with several upstreams keeps for
/// resending: larger ones go without failover. A Claude Code turn is 1-8 MB.
pub const FAILOVER_MAX_BODY_BYTES: u64 = 8 * 1024 * 1024;

/// A rejection that proves a request was not processed, so it goes to the
/// next upstream: an ambiguous `5xx` may already be billed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailoverReason {
    /// `429`: rate limited.
    RateLimited,
    /// `529`: Anthropic overloaded.
    Overloaded,
    /// The connection failed, or was cut before the request body was
    /// delivered whole.
    Connect,
    /// The upstream refused the request's HTTP/2 stream, whatever of the
    /// body it received: a `GOAWAY` whose last stream id is below the
    /// request's, or `RST_STREAM` with `REFUSED_STREAM` (RFC 9113, section
    /// 8.7).
    RefusedStream,
}

impl FailoverReason {
    /// Every reason.
    pub const ALL: [Self; 4] = [
        Self::RateLimited,
        Self::Overloaded,
        Self::Connect,
        Self::RefusedStream,
    ];

    /// Its name in usage records and metrics.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RateLimited => "429",
            Self::Overloaded => "529",
            Self::Connect => "connect",
            Self::RefusedStream => "refused_stream",
        }
    }

    /// The rejecting status; `None` for a connection or a stream.
    pub fn status(self) -> Option<u16> {
        match self {
            Self::RateLimited => Some(429),
            Self::Overloaded => Some(529),
            Self::Connect | Self::RefusedStream => None,
        }
    }

    /// The reason a response with `status` gives, if any.
    pub fn of_status(status: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.status() == Some(status))
    }
}

/// The upstreams that serve one request, at least one, as indexes in the
/// order it tries them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ranking {
    order: [u8; MAX_UPSTREAMS],
    len: usize,
    sharing: usize,
}

impl Ranking {
    /// The upstreams' indexes, the pick first.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.order
            .get(..self.len)
            .unwrap_or_default()
            .iter()
            .map(|&i| usize::from(i))
    }

    /// The pick's index.
    pub fn first(&self) -> usize {
        self.order.first().map_or(0, |&i| usize::from(i))
    }

    /// How many of them are not standby: the ones that share affinity keys.
    pub fn sharing(&self) -> usize {
        self.sharing
    }

    /// Whether a rejected request moves to the next upstream: with two or
    /// more, on every [`FailoverReason`], for bodies up to
    /// [`FAILOVER_MAX_BODY_BYTES`].
    pub fn fails_over(&self) -> bool {
        self.len > 1
    }
}

/// The key that picks a request's upstream and its sampling: the client's
/// session id, else the gateway token's subject. Every replica computes the
/// same key, so a session keeps its upstream across them. Without either (no
/// `[auth]`: one loopback user), [`Route::rank`] takes the empty key, and
/// sampling takes such requests only at 100%.
pub fn affinity_key<'k>(session: Option<&'k [u8]>, subject: Option<&'k str>) -> Option<&'k [u8]> {
    session.or(subject.map(str::as_bytes))
}

/// Whether requests with [`affinity_key`] `key` are sampled when `percent`
/// are.
///
/// A pure function of the key, so every replica decides alike and a session
/// is checked whole or not at all. Requests without a key are sampled only
/// at 100%.
pub fn sampled(key: Option<&[u8]>, percent: u8) -> bool {
    match key {
        _ if percent >= 100 => true,
        Some(key) => xxh3_64(key) % 100 < u64::from(percent),
        None => false,
    }
}

/// A route: the upstreams that serve one provider family's native APIs.
/// Each `[[upstreams]]` entry serves the route its provider speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteId {
    /// Anthropic Messages: providers `anthropic`, `claude-platform-aws`,
    /// `bedrock` and `vertex`.
    Anthropic,
    /// OpenAI's: provider `openai`.
    OpenAi,
}

impl RouteId {
    /// Every route, Anthropic's first.
    pub const ALL: [Self; 2] = [Self::Anthropic, Self::OpenAi];

    /// Its API in messages: `the Anthropic API`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "the Anthropic API",
            Self::OpenAi => "the OpenAI API",
        }
    }
}

/// The upstreams that serve one API, and how a request picks one.
#[derive(Debug, Clone)]
pub struct Route {
    /// Non-empty, ids unique, at least one not standby.
    upstreams: Box<[Upstream]>,
    /// Per upstream, the hash seed derived from its id.
    seeds: Box<[u64]>,
}

impl Route {
    /// `upstreams` is validated: non-empty, at most [`MAX_UPSTREAMS`], ids
    /// unique, at least one not standby.
    pub(crate) fn new(upstreams: Vec<Upstream>) -> Self {
        Self {
            seeds: upstreams.iter().map(|u| xxh3_64(u.id.as_bytes())).collect(),
            upstreams: upstreams.into(),
        }
    }

    /// In config order.
    pub fn upstreams(&self) -> &[Upstream] {
        &self.upstreams
    }

    /// Whether requests need their model read: an upstream lists the models
    /// it serves, puts a prefix in front of their names, or has them in its
    /// addresses.
    pub fn reads_model(&self) -> bool {
        self.upstreams.iter().any(|u| {
            u.models.is_some() || u.model_prefix.is_some() || u.provider.has_model_in_address()
        })
    }

    /// Whether requests need their `stream` read: an upstream has that in its
    /// addresses.
    pub fn reads_stream(&self) -> bool {
        let mut providers = self.upstreams.iter().map(|u| u.provider);
        providers.any(Provider::has_model_in_address)
    }

    /// The upstreams that serve `model`, in the order a request with affinity
    /// `key` (the session id, else the gateway token's subject, else empty)
    /// tries them: those that are not standby by falling score, then the
    /// standbys in config order. `None` when no upstream serves it. Without a
    /// `model`, all of them serve the request, and on a route that needs it to
    /// tell ([`Self::reads_model`]), the [`fixed`](Self::fixed) one alone, if
    /// there is one.
    ///
    /// An upstream serves the models it lists. One without a list serves
    /// those that no upstream lists, a standby's list aside: it says what the
    /// standby can stand in for, and takes nothing from the others.
    ///
    /// Each upstream that is not standby scores `weight / -ln(u)`, with `u`
    /// uniform in (0, 1) from a hash of the key seeded by the upstream's id,
    /// so a key's first upstream is each one with probability proportional to
    /// its weight. Floating point only ranks; an exact tie, which needs equal
    /// 53-bit hashes, goes to the earlier upstream.
    pub fn rank(&self, key: &[u8], model: Option<&str>) -> Option<Ranking> {
        if model.is_none() && self.reads_model() {
            return self.fixed();
        }
        let lists = |u: &Upstream| match (&u.models, model) {
            (Some(models), Some(model)) => models.iter().any(|m| m.matches(model)),
            _ => false,
        };
        let listed = self.upstreams.iter().any(|u| !u.standby && lists(u));
        let serving = |standby: bool| {
            self.upstreams.iter().enumerate().filter(move |(_, u)| {
                u.standby == standby && (lists(u) || (u.models.is_none() && !listed))
            })
        };
        let mut ranking = Ranking {
            order: [0; MAX_UPSTREAMS],
            len: 0,
            sharing: 0,
        };
        let slots = ranking.order.iter_mut();
        for (slot, (i, upstream)) in slots.zip(serving(false).chain(serving(true))) {
            // At most MAX_UPSTREAMS (16): fits a byte.
            *slot = i as u8;
            ranking.len += 1;
            ranking.sharing += usize::from(!upstream.standby);
        }
        if ranking.sharing > 1 {
            let mut scores = [0f64; MAX_UPSTREAMS];
            for (score, (upstream, seed)) in scores
                .iter_mut()
                .zip(self.upstreams.iter().zip(&self.seeds))
                .filter(|(_, (upstream, _))| !upstream.standby)
            {
                *score = f64::from(upstream.weight) / -unit(xxh3_64_with_seed(key, *seed)).ln();
            }
            let sharing = ranking.order.get_mut(..ranking.sharing).unwrap_or_default();
            // Highest score first; equal scores keep config order (stable).
            sharing.sort_by(|&a, &b| {
                let (a, b) = (usize::from(a), usize::from(b));
                let score = |i: usize| scores.get(i).copied().unwrap_or_default();
                score(b).total_cmp(&score(a))
            });
        }
        (ranking.len > 0).then_some(ranking)
    }

    /// The upstream for requests whose model Wye can't tell and for endpoints
    /// it doesn't know: the first that lists no models, else the first,
    /// standbys aside. There is no other to try after it, and every replica
    /// picks the same, so the next request finds what this one stores there.
    /// `None` if every one has the model in its addresses and nothing but
    /// models.
    pub fn fixed(&self) -> Option<Ranking> {
        let takes_any = |u: &Upstream| !u.standby && !u.provider.has_model_in_address();
        let upstreams = self.upstreams.iter().enumerate();
        // Of several, the first.
        let (pick, _) = upstreams
            .filter(|(_, u)| takes_any(u))
            .min_by_key(|(_, u)| u.models.is_some())?;
        Some(Ranking {
            // At most MAX_UPSTREAMS (16): fits a byte.
            order: [pick as u8; MAX_UPSTREAMS],
            len: 1,
            sharing: 1,
        })
    }
}

/// Whether [`Route::rank`] can give one request both `a` and `b`: they list
/// the same model, or a model that one lists stays with the other, which has
/// no list.
pub(crate) fn share_a_model(a: &Upstream, b: &Upstream) -> bool {
    match (&a.models, &b.models) {
        (Some(a), Some(b)) => a
            .iter()
            .any(|a| b.iter().any(|b| a.covers(b) || b.covers(a))),
        (Some(_), None) => a.standby,
        (None, Some(_)) => b.standby,
        (None, None) => true,
    }
}

/// The top 53 bits of `hash` as a float in (0, 1), never 0 or 1.
fn unit(hash: u64) -> f64 {
    const STEPS: f64 = (1u64 << 53) as f64;
    // The largest float below 1: the top step's midpoint rounds up to 1.0,
    // whose -ln is 0. Clamping moves that one value, so no session moves.
    const BELOW_ONE: f64 = 1.0 - f64::EPSILON / 2.0;
    (((hash >> 11) as f64 + 0.5) / STEPS).min(BELOW_ONE)
}

#[cfg(test)]
mod tests;
