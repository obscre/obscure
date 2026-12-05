// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Time, passed in so that tests can control it.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub trait Clock: Send + Sync {
    /// For measuring intervals.
    fn now(&self) -> Instant;
    /// Milliseconds since 1970, for what is saved.
    fn unix_millis(&self) -> u64;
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
}

#[cfg(test)]
pub use fake::FakeClock;

#[cfg(test)]
mod fake {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::Clock;

    /// Stands still until told to move.
    pub struct FakeClock {
        start: Instant,
        passed: Mutex<Duration>,
    }

    impl Default for FakeClock {
        fn default() -> Self {
            Self {
                start: Instant::now(),
                passed: Mutex::new(Duration::ZERO),
            }
        }
    }

    impl FakeClock {
        pub fn advance(&self, time: Duration) {
            *self.passed.lock().unwrap() += time;
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.start + *self.passed.lock().unwrap()
        }

        fn unix_millis(&self) -> u64 {
            1_800_000_000_000 + self.passed.lock().unwrap().as_millis() as u64
        }
    }
}
