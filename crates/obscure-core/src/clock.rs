// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Time, passed in so that tests can control it.

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A wait that ends when [`Clock::sleep`] says.
pub type Sleep<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

pub trait Clock: Send + Sync {
    /// For measuring intervals.
    fn now(&self) -> Instant;
    /// Milliseconds since 1970, for what is saved.
    fn unix_millis(&self) -> u64;
    /// Waits, so that tests can move time on without waiting.
    fn sleep(&self, time: Duration) -> Sleep<'_>;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn unix_millis(&self) -> u64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.map_or(0, |since| since.as_millis() as u64)
    }

    fn sleep(&self, time: Duration) -> Sleep<'_> {
        Box::pin(tokio::time::sleep(time))
    }
}

#[cfg(test)]
pub use fake::FakeClock;

#[cfg(test)]
mod fake {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::{Clock, Sleep};

    /// Stands still until told to move.
    pub struct FakeClock {
        start: Instant,
        passed: Mutex<Duration>,
        slept: Mutex<Vec<Duration>>,
    }

    impl Default for FakeClock {
        fn default() -> Self {
            Self {
                start: Instant::now(),
                passed: Mutex::new(Duration::ZERO),
                slept: Mutex::new(Vec::new()),
            }
        }
    }

    impl FakeClock {
        pub fn advance(&self, time: Duration) {
            *self.passed.lock().unwrap() += time;
        }

        /// Every wait asked for, in order.
        pub fn slept(&self) -> Vec<Duration> {
            self.slept.lock().unwrap().clone()
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.start + *self.passed.lock().unwrap()
        }

        fn unix_millis(&self) -> u64 {
            1_800_000_000_000 + self.passed.lock().unwrap().as_millis() as u64
        }

        /// Moves time on at once.
        fn sleep(&self, time: Duration) -> Sleep<'_> {
            self.slept.lock().unwrap().push(time);
            self.advance(time);
            Box::pin(std::future::ready(()))
        }
    }
}
