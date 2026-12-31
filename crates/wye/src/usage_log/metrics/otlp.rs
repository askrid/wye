//! The metrics as an OTLP `ExportMetricsServiceRequest` in JSON.

use std::io::Write;

use super::{
    super::otlp::{Value, write_attributes},
    DURATION_BOUNDS, Histogram,
    list::{Attribute, Format, Metric},
};

/// An export of cumulative metrics, as far as it is written.
pub(super) struct Otlp {
    buf: Vec<u8>,
    /// When the counting began, and now.
    times: String,
    now_ns: u64,
}

impl Otlp {
    pub(super) fn new(resource: &[u8], start_ns: u64, now_ns: u64) -> Self {
        let mut buf = Vec::with_capacity(4096);
        buf.extend_from_slice(br#"{"resourceMetrics":[{"resource":"#);
        buf.extend_from_slice(resource);
        buf.extend_from_slice(br#","scopeMetrics":[{"scope":{"name":"wye"},"metrics":["#);
        Self {
            buf,
            times: format!(r#""startTimeUnixNano":"{start_ns}","timeUnixNano":"{now_ns}""#),
            now_ns,
        }
    }

    pub(super) fn finish(mut self) -> Vec<u8> {
        self.buf.extend_from_slice(b"]}]}]}");
        self.buf
    }

    /// Opens a metric up to its `data`, whose points follow.
    fn open(&mut self, metric: &Metric, data: &str) {
        self.next();
        let Metric {
            name,
            unit,
            description,
        } = metric;
        let _ = write!(
            self.buf,
            r#"{{"name":"{name}","unit":"{unit}","description":"{description}",{data}"dataPoints":["#
        );
    }

    /// Separates an item of a list from the one before.
    fn next(&mut self) {
        if self.buf.last() != Some(&b'[') {
            self.buf.push(b',');
        }
    }

    /// Closes a data point with its attributes.
    fn close_point(&mut self, attributes: &[Attribute<'_>]) {
        self.buf.extend_from_slice(br#""attributes":["#);
        write_attributes(&mut self.buf, attributes);
        self.buf.extend_from_slice(b"]}");
    }

    fn close(&mut self) {
        self.buf.extend_from_slice(b"]}}");
    }
}

impl Format for Otlp {
    fn counter<'a, const N: usize>(
        &mut self,
        metric: &Metric,
        points: impl Iterator<Item = (Value<'a>, [Attribute<'a>; N])>,
    ) {
        self.open(
            metric,
            r#""sum":{"aggregationTemporality":2,"isMonotonic":true,"#,
        );
        for (value, attributes) in points {
            self.next();
            let _ = write!(self.buf, "{{{},", self.times);
            match value {
                Value::Int(n) => {
                    let _ = write!(self.buf, r#""asInt":"{n}","#);
                }
                Value::Double(x) => {
                    self.buf.extend_from_slice(br#""asDouble":"#);
                    let _ = serde_json::to_writer(&mut self.buf, &x);
                    self.buf.push(b',');
                }
                // A point's value is a number.
                Value::Str(_) => {}
            }
            self.close_point(&attributes);
        }
        self.close();
    }

    fn histogram<'a, const N: usize>(
        &mut self,
        metric: &Metric,
        points: impl Iterator<Item = (&'a Histogram, [Attribute<'a>; N])>,
    ) {
        self.open(metric, r#""histogram":{"aggregationTemporality":2,"#);
        for (Histogram { buckets, sum }, attributes) in points {
            self.next();
            let count: u64 = buckets.iter().sum();
            let _ = write!(self.buf, r#"{{{},"count":"{count}","sum":"#, self.times);
            let _ = serde_json::to_writer(&mut self.buf, sum);
            self.buf.extend_from_slice(br#","bucketCounts":["#);
            for count in buckets {
                self.next();
                let _ = write!(self.buf, r#""{count}""#);
            }
            self.buf.extend_from_slice(br#"],"explicitBounds":"#);
            let _ = serde_json::to_writer(&mut self.buf, &DURATION_BOUNDS);
            self.buf.push(b',');
            self.close_point(&attributes);
        }
        self.close();
    }

    fn gauge(&mut self, metric: &Metric, value: u64) {
        self.open(metric, r#""gauge":{"#);
        let _ = write!(
            self.buf,
            r#"{{"timeUnixNano":"{}","asInt":"{value}","#,
            self.now_ns
        );
        self.close_point(&[]);
        self.close();
    }
}
