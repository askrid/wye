//! The upstream connection pools' clock, which counts the host's sleeps.
//!
//! hyper-util's pool drops a connection at checkout once it has been idle
//! longer than the idle timeout, by the clock of its timer. Monotonic time
//! stops while the host sleeps: `Instant` (and Tokio's clock, built on it)
//! reads `CLOCK_UPTIME_RAW` on macOS and `CLOCK_MONOTONIC` on Linux, and
//! neither counts a suspend. So a connection pooled before a laptop slept an
//! hour looks no older after the wake, and the next request is written into
//! it, though the provider has likely dropped it; macOS then drops it too, at
//! its fifth retransmission timeout once the host slept ten minutes or more
//! (XNU's `TCP_SLEEP_TOO_LONG`), about 17 s later, as a `lost` connection.
//!
//! [`PoolClock`] is monotonic time plus each sleep [`watch_for_sleep`] saw,
//! each with [`POOL_IDLE_TIMEOUT`] added: after a sleep, every connection
//! pooled before it is past the idle timeout, so the next request on its
//! lane opens a new connection. Requests in flight on an old one finish or
//! fail as they would. A request reads the clock where the pool already read
//! `Instant::now()`, plus one relaxed atomic load.
//!
//! A sleep shows as wall-clock time running ahead of monotonic time, since
//! the kernel sets the wall clock forward on wake. The watch compares the two
//! once a second, so for up to a second after a wake a request may still go
//! out on an old connection.

use std::{
    convert::Infallible,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use hyper::rt::{Sleep, Timer};
use hyper_util::rt::TokioTimer;
use tokio::time::MissedTickBehavior;

/// How long a pooled upstream connection may sit idle before the pool drops
/// it: hyper-util's default, stated here because a sleep ages connections
/// past it.
pub(super) const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

/// How often [`watch_for_sleep`] compares the clocks: how long after a wake
/// a request may still use a connection pooled before the sleep.
const SLEEP_CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// How far wall-clock time may run ahead of monotonic time over one check
/// without counting as a sleep. Far above what the clocks drift apart when
/// the host is awake: an NTP slew is at most 500 ppm (0.5 ms a second), and
/// both are read back to back. Far below what kills a connection: provider
/// and NAT idle timeouts are a minute or more, XNU's ten minutes. A wall
/// clock stepped forward as far counts as a sleep too, which costs one new
/// connection per lane in use.
const SLEEP_THRESHOLD: Duration = Duration::from_secs(2);

/// The pools' clock: monotonic time plus every sleep seen, each with
/// [`POOL_IDLE_TIMEOUT`]. Its timers run on Tokio's clock.
#[derive(Clone, Default)]
pub(crate) struct PoolClock {
    /// Nanoseconds added to monotonic time.
    ahead: Arc<AtomicU64>,
}

impl PoolClock {
    /// Counts a sleep of `slept`, aging every connection pooled before now
    /// past [`POOL_IDLE_TIMEOUT`].
    fn host_slept(&self, slept: Duration) {
        let add =
            u64::try_from(slept.saturating_add(POOL_IDLE_TIMEOUT).as_nanos()).unwrap_or(u64::MAX);
        // `Relaxed`: the count publishes no other memory, and a checkout
        // racing the sleep's discovery may read either value.
        self.ahead
            .update(Ordering::Relaxed, Ordering::Relaxed, |ahead| {
                ahead.saturating_add(add)
            });
    }

    fn ahead(&self) -> Duration {
        Duration::from_nanos(self.ahead.load(Ordering::Relaxed))
    }

    /// `deadline`, on this clock, as monotonic time.
    fn monotonic(&self, deadline: Instant) -> Instant {
        deadline.checked_sub(self.ahead()).unwrap_or(deadline)
    }
}

impl Timer for PoolClock {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Sleep>> {
        TokioTimer::new().sleep(duration)
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn Sleep>> {
        TokioTimer::new().sleep_until(self.monotonic(deadline))
    }

    fn reset(&self, sleep: &mut Pin<Box<dyn Sleep>>, new_deadline: Instant) {
        TokioTimer::new().reset(sleep, self.monotonic(new_deadline));
    }

    fn now(&self) -> Instant {
        let now = Instant::now();
        now.checked_add(self.ahead()).unwrap_or(now)
    }
}

/// Checks once a second, by `wall_clock`, whether the host slept, and counts
/// each sleep on `clock`. Runs until dropped.
pub(crate) async fn watch_for_sleep(
    clock: PoolClock,
    wall_clock: fn() -> SystemTime,
) -> Infallible {
    let mut watch = SleepWatch::new(wall_clock(), Instant::now());
    let mut ticks = tokio::time::interval(SLEEP_CHECK_INTERVAL);
    // A tick late from a busy runtime is not a sleep: the clocks are
    // compared, not the tick's time.
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        if let Some(slept) = watch.observe(wall_clock(), Instant::now()) {
            clock.host_slept(slept);
        }
    }
}

/// The last readings of the wall clock and the monotonic clock, to tell a
/// sleep from them.
struct SleepWatch {
    wall: SystemTime,
    monotonic: Instant,
}

impl SleepWatch {
    fn new(wall: SystemTime, monotonic: Instant) -> Self {
        Self { wall, monotonic }
    }

    /// How long the host slept since the last readings: how far wall-clock
    /// time ran ahead of monotonic time, when that is past
    /// [`SLEEP_THRESHOLD`]. `None` when it did not sleep, and when the wall
    /// clock was set back.
    fn observe(&mut self, wall: SystemTime, monotonic: Instant) -> Option<Duration> {
        let wall_elapsed = wall.duration_since(self.wall).unwrap_or_default();
        let monotonic_elapsed = monotonic.saturating_duration_since(self.monotonic);
        *self = Self::new(wall, monotonic);
        wall_elapsed
            .checked_sub(monotonic_elapsed)
            .filter(|gap| *gap > SLEEP_THRESHOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// A watch started at fixed readings, and those readings.
    fn watch() -> (SleepWatch, SystemTime, Instant) {
        let (wall, monotonic) = (SystemTime::UNIX_EPOCH + 1000 * SECOND, Instant::now());
        (SleepWatch::new(wall, monotonic), wall, monotonic)
    }

    #[test]
    fn a_gap_between_the_clocks_is_a_sleep_of_its_length() {
        let (mut watch, wall, monotonic) = watch();
        // One second awake, then an hour asleep, seen at the next tick.
        let slept = watch.observe(wall + 3601 * SECOND, monotonic + SECOND);
        assert_eq!(slept, Some(3600 * SECOND));
        // The next tick compares with the readings after the wake.
        let after = watch.observe(wall + 3602 * SECOND, monotonic + 2 * SECOND);
        assert_eq!(after, None);
    }

    #[test]
    fn clocks_that_agree_drift_or_step_back_are_no_sleep() {
        let (mut watch, mut wall, mut monotonic) = watch();
        for _ in 0..3 {
            wall += SECOND;
            monotonic += SECOND;
            assert_eq!(watch.observe(wall, monotonic), None, "awake");
        }
        // A tick a minute late, from a busy runtime: both clocks moved.
        wall += 60 * SECOND;
        monotonic += 60 * SECOND;
        assert_eq!(watch.observe(wall, monotonic), None, "a late tick");
        // NTP slewing at its limit, 500 ppm.
        wall += SECOND + Duration::from_micros(500);
        monotonic += SECOND;
        assert_eq!(watch.observe(wall, monotonic), None, "a slew");
        // The wall clock set back an hour.
        wall -= 3600 * SECOND;
        monotonic += SECOND;
        assert_eq!(watch.observe(wall, monotonic), None, "set back");
        // Just past the threshold is a sleep.
        wall += SECOND + SLEEP_THRESHOLD + Duration::from_millis(1);
        monotonic += SECOND;
        assert!(
            watch.observe(wall, monotonic).is_some(),
            "past the threshold"
        );
    }

    #[test]
    fn a_sleep_ages_the_pools_clock_past_the_idle_timeout() {
        let clock = PoolClock::default();
        let before = Instant::now();
        let read = clock.now();
        assert!(
            read >= before && read <= Instant::now(),
            "monotonic until a sleep"
        );

        let pooled = clock.now();
        clock.host_slept(10 * SECOND);
        let idle = clock.now().saturating_duration_since(pooled);
        assert!(idle > POOL_IDLE_TIMEOUT + 10 * SECOND, "{idle:?}");
        assert!(idle < POOL_IDLE_TIMEOUT + 20 * SECOND, "{idle:?}");
        // Timers still run on monotonic time.
        let deadline = clock.now() + SECOND;
        let monotonic = clock.monotonic(deadline);
        assert!(monotonic <= Instant::now() + SECOND, "{monotonic:?}");
        assert!(monotonic > Instant::now(), "{monotonic:?}");
    }
}
