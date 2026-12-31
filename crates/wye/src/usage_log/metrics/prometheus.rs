//! The metrics in Prometheus' text format, version 0.0.4.
//!
//! The names are those that a collector's Prometheus exporter makes of the ones
//! it gets over OTLP, so that a dashboard works with either.

use std::fmt::{Display, Write};

use super::{
    super::otlp::Value,
    DURATION_BOUNDS, Histogram,
    list::{Attribute, Format, Metric},
};

/// The text, as far as it is written.
#[derive(Default)]
pub(super) struct Text(pub(super) String);

impl Text {
    /// The lines that describe a metric, before its samples.
    fn describe(&mut self, name: &str, kind: &str, metric: &Metric) {
        let description = metric.description;
        let _ = write!(
            self.0,
            "# HELP {name} {description}\n# TYPE {name} {kind}\n"
        );
    }

    /// One line: a name, its labels and a number.
    fn sample<'a>(
        &mut self,
        name: &str,
        attributes: impl IntoIterator<Item = &'a Attribute<'a>>,
        value: impl Display,
    ) {
        self.0.push_str(name);
        let mut before = '{';
        for (key, value) in attributes {
            let Some(value) = value else { continue };
            let _ = write!(self.0, "{before}{}=\"", key.replace('.', "_"));
            for c in value.to_string().chars() {
                match c {
                    '\\' => self.0.push_str("\\\\"),
                    '"' => self.0.push_str("\\\""),
                    '\n' => self.0.push_str("\\n"),
                    c => self.0.push(c),
                }
            }
            self.0.push('"');
            before = ',';
        }
        if before == ',' {
            self.0.push('}');
        }
        let _ = writeln!(self.0, " {value}");
    }
}

/// The name a collector gives a metric: underscores for the dots and the unit
/// at the end, unless that only says what is counted.
fn name(metric: &Metric) -> String {
    let name = metric.name.replace('.', "_");
    match metric.unit {
        "s" => name + "_seconds",
        unit if unit.starts_with('{') => name,
        unit => format!("{name}_{unit}"),
    }
}

impl Format for Text {
    fn counter<'a, const N: usize>(
        &mut self,
        metric: &Metric,
        points: impl Iterator<Item = (Value<'a>, [Attribute<'a>; N])>,
    ) {
        let name = name(metric) + "_total";
        self.describe(&name, "counter", metric);
        for (value, attributes) in points {
            self.sample(&name, &attributes, value);
        }
    }

    fn histogram<'a, const N: usize>(
        &mut self,
        metric: &Metric,
        points: impl Iterator<Item = (&'a Histogram, [Attribute<'a>; N])>,
    ) {
        let name = name(metric);
        self.describe(&name, "histogram", metric);
        let [bucket, sum, count] = ["bucket", "sum", "count"].map(|part| format!("{name}_{part}"));
        for (times, attributes) in points {
            let bounds = DURATION_BOUNDS.map(Value::Double);
            let bounds = bounds.iter().chain([&Value::Str("+Inf")]);
            let mut within = 0;
            for (more, bound) in times.buckets.iter().zip(bounds) {
                within += more;
                let bound = ("le", Some(*bound));
                self.sample(&bucket, attributes.iter().chain([&bound]), within);
            }
            self.sample(&sum, &attributes, times.sum);
            self.sample(&count, &attributes, within);
        }
    }

    fn gauge(&mut self, metric: &Metric, value: u64) {
        let name = name(metric);
        self.describe(&name, "gauge", metric);
        self.sample(&name, [], value);
    }
}
