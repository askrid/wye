//! The writer task: formats queued records into the JSON-lines log, counts
//! them and, with an `otlp_endpoint`, exports them, without letting a blocked
//! log stop either. A log file is rotated here too, between lines.

use std::{
    io,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use tokio::{
    io::AsyncWrite,
    sync::{Mutex, mpsc},
};

use super::{
    Metrics, QUEUE_CAPACITY, Record, Sinks, UsageOut,
    line::{self, RECORD_VERSION, line, push_line},
    otlp::Batch,
};
use crate::message;

/// Queued records batched into one write at most: bounds the write buffer,
/// and lets the export ticks run while records keep arriving. While a write
/// waits, up to [`QUEUE_CAPACITY`] records taken to be counted are kept for
/// the next write.
const WRITE_BATCH: usize = 256;
/// A partly filled OTLP batch is sent after at most this long.
const OTLP_FLUSH_INTERVAL: Duration = Duration::from_secs(1);
/// Cumulative OTLP metrics are exported this often.
const OTLP_METRICS_INTERVAL: Duration = Duration::from_secs(10);
/// How long the last exports may take when the gateway stops. `serve` waits
/// longer for the writer, so that what a hanging collector costs is still
/// written to the log.
const OTLP_LAST_EXPORTS: Duration = Duration::from_secs(2);

pub(super) async fn write_records<W>(
    mut rx: mpsc::Receiver<Record>,
    out: Arc<Mutex<UsageOut<W>>>,
    sinks: Sinks,
) where
    W: AsyncWrite + Unpin,
{
    let mut buf = Vec::with_capacity(4096);
    let context = line::Context {
        pricing: sinks.pricing.as_deref(),
        upgrade_targets: sinks.upgrade_targets.as_deref(),
    };
    let metrics = sinks.metrics;
    // The exporter task is owned here and finishes its queue after the loop.
    let (mut otlp, exporter) = sinks
        .otlp
        .map(|target| Batch::start(target, Arc::clone(&metrics)))
        .unzip();
    // The first ticks come one period after start, not immediately.
    let after = |period| tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    let mut logs_tick = after(OTLP_FLUSH_INTERVAL);
    logs_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut metrics_tick = after(OTLP_METRICS_INTERVAL);
    metrics_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let flush = |otlp: &mut Option<Batch>| otlp.iter_mut().for_each(Batch::flush);
    let export = |otlp: &Option<Batch>| otlp.iter().for_each(Batch::send_metrics);
    let count = |otlp: &mut Option<Batch>, line: &line::Line<'_>| {
        metrics.record(line);
        otlp.iter_mut().for_each(|batch| batch.push(line));
    };
    // A log whose reader is gone is not written again; the rest goes on
    // without it. Any other failure may pass, as a full disk does: it costs
    // the lines of that write, and the next is tried.
    let mut log_open = true;
    let mut failing = false;
    // Records taken while the log's write waits: kept for the next write up to
    // the queue's capacity.
    let mut spill = Vec::new();
    let mut spilled: u64 = 0;
    let mut queue_open = true;
    loop {
        // Cancel safety: `recv` and the ticks lose nothing when another branch wins.
        let record = tokio::select! {
            record = rx.recv() => record,
            _ = logs_tick.tick(), if otlp.is_some() => { flush(&mut otlp); continue; }
            _ = metrics_tick.tick(), if otlp.is_some() => { export(&otlp); continue; }
        };
        let Some(record) = record else { break };
        let mut next = Some(record);
        let mut lines: u64 = 0;
        // Batch what else is queued into one write.
        for _ in 0..WRITE_BATCH {
            let Some(r) = next.take().or_else(|| rx.try_recv().ok()) else {
                break;
            };
            let line = line(&r, &context);
            push_line(&mut buf, &line);
            lines += 1;
            count(&mut otlp, &line);
        }
        while !buf.is_empty() {
            if log_open {
                // A log that blocks (a full pipe nobody reads) must not stop
                // the metrics or an export: records and ticks are served while
                // the write waits. Cancel safety: the write is never dropped
                // before it completes, and `recv` loses nothing.
                let write = async { out.lock().await.write(&buf).await };
                tokio::pin!(write);
                let written = loop {
                    tokio::select! {
                        written = &mut write => break written,
                        record = rx.recv(), if queue_open => {
                            let Some(r) = record else {
                                // Shutdown: export what was counted now,
                                // not after a write that may never end.
                                queue_open = false;
                                flush(&mut otlp);
                                export(&otlp);
                                continue;
                            };
                            let line = line(&r, &context);
                            count(&mut otlp, &line);
                            if spilled < QUEUE_CAPACITY as u64 {
                                push_line(&mut spill, &line);
                                spilled += 1;
                            } else {
                                metrics.lost_to_log.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        _ = logs_tick.tick(), if otlp.is_some() => flush(&mut otlp),
                        _ = metrics_tick.tick(), if otlp.is_some() => export(&otlp),
                    }
                };
                if let Err(e) = &written {
                    log_open = e.kind() != io::ErrorKind::BrokenPipe;
                    if !failing {
                        message(format_args!("cannot write the usage log: {e}"));
                    }
                }
                failing = written.is_err();
            }
            if failing {
                // Counted like a full queue's losses.
                metrics.lost_to_log.fetch_add(lines, Ordering::Relaxed);
            }
            buf.clear();
            std::mem::swap(&mut buf, &mut spill);
            lines = std::mem::take(&mut spilled);
        }
    }
    flush(&mut otlp);
    export(&otlp);
    drop(otlp);
    if let Some(mut exporter) = exporter
        && tokio::time::timeout(OTLP_LAST_EXPORTS, &mut exporter)
            .await
            .is_err()
    {
        exporter.abort();
        let _ = exporter.await;
    }
}

/// Writes down how many records the log and the collector don't have, once
/// every writer has ended.
pub(crate) async fn write_losses<W>(out: &Mutex<UsageOut<W>>, metrics: &Metrics)
where
    W: AsyncWrite + Unpin,
{
    for (event, lost) in [
        ("usage_log_dropped", &metrics.lost_to_log),
        ("otlp_dropped", &metrics.lost_to_otlp),
    ] {
        let records = lost.load(Ordering::Relaxed);
        if records > 0 {
            let line =
                format!("{{\"event\":\"{event}\",\"v\":{RECORD_VERSION},\"records\":{records}}}\n");
            // It has nobody to tell if this fails too.
            let _ = out.lock().await.write(line.as_bytes()).await;
        }
    }
}
