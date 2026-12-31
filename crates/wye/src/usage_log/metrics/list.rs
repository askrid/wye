//! Every metric with its name, unit and attributes, once for all the formats it
//! is written in.

use gateway_core::{agent::CacheMiss, pricing::PICO_PER_USD};

use super::{
    super::otlp::{Value, attr},
    Histogram, Metrics, ModelSeries, TOKEN_KINDS,
};

/// A metric as OpenTelemetry describes it.
pub(super) struct Metric {
    pub(super) name: &'static str,
    /// In braces if it only says what is counted.
    pub(super) unit: &'static str,
    pub(super) description: &'static str,
}

/// An attribute and its value, if there is one.
pub(super) type Attribute<'a> = (&'static str, Option<Value<'a>>);

/// A format that the metrics are written in.
pub(super) trait Format {
    /// A total that only grows, by its attributes.
    fn counter<'a, const N: usize>(
        &mut self,
        metric: &Metric,
        points: impl Iterator<Item = (Value<'a>, [Attribute<'a>; N])>,
    );

    /// How long something took, by its attributes.
    fn histogram<'a, const N: usize>(
        &mut self,
        metric: &Metric,
        points: impl Iterator<Item = (&'a Histogram, [Attribute<'a>; N])>,
    );

    /// A number that goes up and down.
    fn gauge(&mut self, metric: &Metric, value: u64);
}

/// Which model the totals are of, at which provider and for what.
fn model(s: &ModelSeries) -> [Attribute<'_>; 3] {
    [
        (attr::MODEL, Some(Value::Str(&s.model))),
        (attr::REQUEST_CLASS, s.request_class.map(Value::Str)),
        (attr::UPSTREAM, s.upstream.as_deref().map(Value::Str)),
    ]
}

impl Metrics {
    /// Writes every metric to `to`.
    pub(super) fn write(&self, to: &mut impl Format) {
        let counts = self.counts();
        to.counter(
            &Metric {
                name: "wye.requests",
                unit: "{request}",
                description: "Requests that have ended",
            },
            counts.requests.iter().map(|s| {
                (
                    Value::Int(s.count),
                    [
                        (attr::ROUTE, Some(Value::Str(&s.key.route))),
                        (attr::UPSTREAM, s.key.upstream.as_deref().map(Value::Str)),
                        (attr::STATUS, Some(Value::Int(u64::from(s.key.status)))),
                        (attr::OUTCOME, Some(Value::Str(s.key.outcome))),
                    ],
                )
            }),
        );
        to.histogram(
            &Metric {
                name: "wye.request.duration",
                unit: "s",
                description: "Time from a request to the end of its answer",
            },
            counts.durations.iter().map(|s| {
                (
                    &s.times,
                    [
                        (attr::ROUTE, Some(Value::Str(&s.route))),
                        (attr::OUTCOME, Some(Value::Str(s.outcome))),
                    ],
                )
            }),
        );
        to.histogram(
            &Metric {
                name: "wye.time_to_first_token",
                unit: "s",
                description: "Time from a request to the first token of a streamed answer",
            },
            counts
                .models
                .iter()
                .filter(|s| !s.first_token.is_empty())
                .map(|s| (&s.first_token, model(s))),
        );
        to.counter(
            &Metric {
                name: "wye.tokens",
                unit: "{token}",
                description: "Tokens as the provider counted them",
            },
            counts.models.iter().flat_map(|s| {
                let used = TOKEN_KINDS.iter().zip(s.tokens);
                used.filter(|&(_, count)| count > 0)
                    .map(move |(kind, count)| {
                        let [name, class, upstream] = model(s);
                        let kind = ("gen_ai.token.type", Some(Value::Str(kind)));
                        (Value::Int(count), [kind, name, class, upstream])
                    })
            }),
        );
        to.counter(
            &Metric {
                name: "wye.cost",
                unit: "USD",
                description: "Cost of the tokens whose price is known",
            },
            counts.models.iter().filter(|s| s.cost > 0).map(|s| {
                // Costs are exact integers here, and shown in USD.
                let usd = s.cost as f64 / PICO_PER_USD as f64;
                (Value::Double(usd), model(s))
            }),
        );
        to.counter(
            &Metric {
                name: "wye.upgrade.issues",
                unit: "{issue}",
                description: "What a newer model would reject in the requests",
            },
            counts.upgrades.iter().map(|s| {
                (
                    Value::Int(s.count),
                    [
                        ("wye.upgrade.target", Some(Value::Str(&s.key.target))),
                        ("wye.upgrade.rule", Some(Value::Str(s.key.rule))),
                    ],
                )
            }),
        );
        to.counter(
            &Metric {
                name: "wye.failovers",
                unit: "{failover}",
                description: "Requests that went on to the next provider, by the one that \
                              rejected them",
            },
            counts.failovers.iter().map(|s| {
                let upstream = s.key.upstream.as_deref().map(Value::Str);
                let reason = Some(Value::Str(s.key.reason.as_str()));
                (
                    Value::Int(s.count),
                    [
                        ("wye.failover.upstream", upstream),
                        ("wye.failover.reason", reason),
                    ],
                )
            }),
        );
        to.counter(
            &Metric {
                name: "wye.tool.calls",
                unit: "{call}",
                description: "Tool calls that answers asked for",
            },
            counts.tool_calls.iter().map(|s| {
                let name = Some(Value::Str(&s.key));
                (Value::Int(s.count), [(attr::TOOL, name)])
            }),
        );
        to.counter(
            &Metric {
                name: "wye.cache.misses",
                unit: "{request}",
                description: "Requests that wrote the prompt cache without reading it",
            },
            CacheMiss::ALL
                .iter()
                .zip(counts.cache_misses)
                .map(|(reason, count)| {
                    let reason = Some(Value::Str(reason.as_str()));
                    (Value::Int(count), [(attr::CACHE_MISS, reason)])
                }),
        );
        let dropped = self.lost().saturating_add(counts.overflow);
        to.counter(
            &Metric {
                name: "wye.records.dropped",
                unit: "{record}",
                description: "Records that are missing in the usage log, at the collector or in \
                              these metrics",
            },
            std::iter::once((Value::Int(dropped), [])),
        );
        to.gauge(
            &Metric {
                name: "wye.requests.active",
                unit: "{request}",
                description: "Requests whose answer hasn't ended",
            },
            self.active.current() as u64,
        );
    }
}
