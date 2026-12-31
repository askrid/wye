//! Values that are read again while the gateway runs, such as a key that a
//! command prints, or those that an identity provider publishes.

use std::{
    fmt,
    sync::{PoisonError, RwLock},
    time::{Duration, SystemTime},
};

use super::StartupError;

/// How soon a try that failed is made again, unless `every` is shorter.
pub(crate) const RETRY: Duration = Duration::from_secs(60);

/// A value as requests use it. One with `every` is read again each time that
/// has passed, and requests have the old one until then.
#[derive(Debug)]
pub struct Renewable<T> {
    /// Each request takes this lock, so it's held only to copy a value, never
    /// while one is read. Without it, a new key would need a new gateway,
    /// which has no open connections and counts from zero.
    last: RwLock<Last<T>>,
    again: Option<Again<T>>,
}

/// The value read last, and how the last try went.
#[derive(Debug)]
struct Last<T> {
    value: T,
    tried: SystemTime,
    failed: bool,
}

/// How to read it again, and how often.
struct Again<T> {
    every: Duration,
    read: Box<dyn Fn() -> Result<T, StartupError> + Send + Sync>,
}

impl<T> fmt::Debug for Again<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "every {:?}", self.every)
    }
}

/// How a try to read a value again went.
#[derive(Debug)]
pub(crate) struct Tried {
    pub(crate) outcome: Result<(), StartupError>,
    /// Whether the one before went the other way. Only that goes to a log.
    pub(crate) news: bool,
}

impl<T> From<T> for Renewable<T> {
    /// A value that stays.
    fn from(value: T) -> Self {
        Self::new(value, None)
    }
}

impl<T> Renewable<T> {
    fn new(value: T, again: Option<Again<T>>) -> Self {
        let last = RwLock::new(Last {
            value,
            tried: SystemTime::now(),
            failed: false,
        });
        Self { last, again }
    }

    /// What `read` gives now and, if there is an `every`, each time that has
    /// passed.
    pub(super) fn read(
        every: Option<Duration>,
        read: impl Fn() -> Result<T, StartupError> + Send + Sync + 'static,
    ) -> Result<Self, StartupError> {
        let value = read()?;
        let read = Box::new(read);
        Ok(Self::new(value, every.map(|every| Again { every, read })))
    }

    /// Reads it again if its `every` has passed by `now`. If that fails, the
    /// old value stays, and the next try comes sooner.
    pub(crate) fn renew(&self, now: SystemTime) -> Option<Tried> {
        let again = self.again.as_ref()?;
        let failed = {
            let last = self.last.read().unwrap_or_else(PoisonError::into_inner);
            let wait = if last.failed {
                again.every.min(RETRY)
            } else {
                again.every
            };
            // After the clock was set back, nobody knows how long it's been.
            if now.duration_since(last.tried).is_ok_and(|age| age < wait) {
                return None;
            }
            last.failed
        };
        let value = (again.read)();
        let mut last = self.last.write().unwrap_or_else(PoisonError::into_inner);
        last.tried = now;
        last.failed = value.is_err();
        let outcome = value.map(|value| last.value = value);
        Some(Tried {
            news: outcome.is_err() != failed,
            outcome,
        })
    }
}

impl<T: Clone> Renewable<T> {
    /// What the next request uses.
    pub(crate) fn get(&self) -> T {
        let last = self.last.read().unwrap_or_else(PoisonError::into_inner);
        last.value.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);
    const MINUTE: Duration = Duration::from_secs(60);

    /// What there is to read, or `None` if that fails, and how often it was.
    #[derive(Default)]
    struct Source(Mutex<(Option<&'static str>, usize)>);

    impl Source {
        fn has(&self, value: Option<&'static str>) {
            self.0.lock().unwrap().0 = value;
        }

        fn runs(&self) -> usize {
            self.0.lock().unwrap().1
        }

        fn every(self: &Arc<Self>, every: Option<Duration>) -> Renewable<&'static str> {
            let source = Arc::clone(self);
            Renewable::read(every, move || {
                let mut source = source.0.lock().unwrap();
                source.1 += 1;
                source.0.ok_or(StartupError::InvalidOtlpHeaders)
            })
            .unwrap()
        }
    }

    #[test]
    fn a_value_is_read_again_when_its_time_has_passed() {
        let source = Arc::new(Source::default());
        source.has(Some("one"));
        let once = source.every(None);
        let hourly = source.every(Some(HOUR));
        let start = SystemTime::now();
        source.has(Some("two"));

        assert!(once.renew(start + 1000 * HOUR).is_none());
        assert!(hourly.renew(start + HOUR / 2).is_none());
        assert_eq!((once.get(), hourly.get()), ("one", "one"));
        assert_eq!(source.runs(), 2, "each has been read once");

        let tried = hourly.renew(start + HOUR).unwrap();
        assert!(tried.outcome.is_ok() && !tried.news);
        assert_eq!((hourly.get(), source.runs()), ("two", 3));
        assert!(hourly.renew(start + HOUR + HOUR / 2).is_none());
        assert_eq!(source.runs(), 3, "an hour since the last time");

        // Somebody has set the clock back.
        source.has(Some("three"));
        assert!(hourly.renew(start - HOUR).is_some());
        assert_eq!((hourly.get(), source.runs()), ("three", 4));
    }

    #[test]
    fn a_failure_leaves_the_old_value_and_is_soon_tried_again() {
        let source = Arc::new(Source::default());
        source.has(Some("one"));
        let value = source.every(Some(HOUR));
        let start = SystemTime::now();
        source.has(None);

        let tried = value.renew(start + HOUR).unwrap();
        assert!(tried.outcome.is_err() && tried.news);
        assert_eq!((value.get(), source.runs()), ("one", 2));
        assert!(value.renew(start + HOUR + MINUTE / 2).is_none());
        let tried = value.renew(start + HOUR + MINUTE).unwrap();
        assert!(tried.outcome.is_err() && !tried.news, "said already");
        assert_eq!((value.get(), source.runs()), ("one", 3));

        source.has(Some("two"));
        let tried = value.renew(start + HOUR + 2 * MINUTE).unwrap();
        assert!(tried.outcome.is_ok() && tried.news);
        assert_eq!((value.get(), source.runs()), ("two", 4));
        assert!(value.renew(start + HOUR + 4 * MINUTE).is_none());
        assert_eq!(source.runs(), 4, "every hour again");
    }
}
