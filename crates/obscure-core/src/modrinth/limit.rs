// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Keeps Obscure well inside Modrinth's limit of 300 requests a minute.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use reqwest::header::HeaderMap;

use crate::clock::Clock;
use crate::net::MAX_RETRY_AFTER;

/// Requests that may be sent at once after a quiet period.
const BURST: f64 = 10.0;
/// Then this many each second: 240 a minute.
const PER_SECOND: f64 = 4.0;

/// Shared by every clone of the Modrinth client.
pub(super) struct Limiter {
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

struct State {
    /// Below zero when requests are waiting for their turn.
    tokens: f64,
    updated: Instant,
    /// Set when Modrinth says to wait.
    paused_until: Option<Instant>,
}

impl Limiter {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        let now = clock.now();
        Self {
            clock,
            state: Mutex::new(State {
                tokens: BURST,
                updated: now,
                paused_until: None,
            }),
        }
    }

    /// Takes a turn, and returns how long to wait before using it.
    pub fn reserve(&self) -> Duration {
        let now = self.clock.now();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let passed = now.saturating_duration_since(state.updated).as_secs_f64();
        state.tokens = (state.tokens + passed * PER_SECOND).min(BURST);
        state.updated = now;
        state.tokens -= 1.0;
        let turn = match state.tokens < 0.0 {
            true => Duration::from_secs_f64(-state.tokens / PER_SECOND),
            false => Duration::ZERO,
        };
        let paused = state
            .paused_until
            .map(|until| until.saturating_duration_since(now));
        turn.max(paused.unwrap_or_default())
    }

    /// Pauses every request when Modrinth says none are left.
    pub fn observe(&self, headers: &HeaderMap) {
        let number =
            |name: &str| -> Option<u64> { headers.get(name)?.to_str().ok()?.trim().parse().ok() };
        if number("x-ratelimit-remaining") == Some(0) {
            let reset = Duration::from_secs(number("x-ratelimit-reset").unwrap_or(60));
            self.pause(reset);
        }
    }

    /// No request is sent until `wait` has passed.
    pub fn pause(&self, wait: Duration) {
        let until = self.clock.now() + wait.min(MAX_RETRY_AFTER);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.paused_until = state.paused_until.max(Some(until));
    }
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;

    use super::*;
    use crate::clock::FakeClock;

    fn fresh() -> (Arc<FakeClock>, Limiter) {
        let clock = Arc::new(FakeClock::default());
        (clock.clone(), Limiter::new(clock))
    }

    #[test]
    fn a_burst_is_allowed_then_four_requests_a_second() {
        let (clock, limiter) = fresh();
        for _ in 0..10 {
            assert_eq!(limiter.reserve(), Duration::ZERO);
        }
        // Waiting requests queue up behind each other.
        assert_eq!(limiter.reserve(), Duration::from_millis(250));
        assert_eq!(limiter.reserve(), Duration::from_millis(500));
        clock.advance(Duration::from_millis(500));
        assert_eq!(limiter.reserve(), Duration::from_millis(250));
        // A minute of steady use stays under Modrinth's 300.
        let (clock, limiter) = fresh();
        let mut sent = 0;
        let mut time = Duration::ZERO;
        while time < Duration::from_secs(60) {
            let wait = limiter.reserve();
            clock.advance(wait);
            time += wait;
            sent += 1;
        }
        assert!((240..=251).contains(&sent), "{sent}");
    }

    #[test]
    fn modrinth_can_pause_every_request() {
        let (clock, limiter) = fresh();
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", HeaderValue::from_static("3"));
        limiter.observe(&headers);
        assert_eq!(limiter.reserve(), Duration::ZERO);
        headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        headers.insert("x-ratelimit-reset", HeaderValue::from_static("12"));
        limiter.observe(&headers);
        assert_eq!(limiter.reserve(), Duration::from_secs(12));
        clock.advance(Duration::from_secs(12));
        assert_eq!(limiter.reserve(), Duration::ZERO);
        // A server cannot make Obscure wait for long.
        limiter.pause(Duration::from_secs(3600));
        assert_eq!(limiter.reserve(), Duration::from_secs(60));
    }
}
