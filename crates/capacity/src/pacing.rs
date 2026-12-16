// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! When an instance starts its turns during the hold.
//!
//! A closed loop starts the next turn when the last one ended: the load
//! follows what the server and the machine manage. An open loop (an arrival
//! rate) starts turns on a fixed schedule whatever the others' latency, as
//! independent people would: the run's rate is spread evenly over its
//! instances, instance `n` of `N` at a rate `R` a minute starting its `k`-th
//! turn at `(k * N + n) * 60 / R` seconds into the hold, so turns may run at
//! once on one instance. Either may stop after a number of turns per
//! instance, which also ends the hold once every instance has run them.

use std::future::Future;
use std::time::Duration;

use futures::stream::{FuturesUnordered, StreamExt as _};
use tokio::sync::watch;
use tokio::time::Instant;

/// How turns arrive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pacing {
    /// Each instance starts its next turn when its last one ended.
    Closed,
    /// Turns start at this many a minute across the run, on schedule.
    Open { per_minute: f64 },
}

impl Pacing {
    /// The open loop at `per_minute` turns a minute: a finite rate above 0
    /// and at most 60 000.
    ///
    /// # Errors
    ///
    /// The rate is not one.
    pub fn open(per_minute: f64) -> Result<Self, String> {
        if per_minute.is_finite() && per_minute > 0.0 && per_minute <= 60_000.0 {
            Ok(Self::Open { per_minute })
        } else {
            Err(format!(
                "an arrival rate is more than 0 and at most 60000 turns a minute, not {per_minute}"
            ))
        }
    }

    /// The rate, for the result: `None` for a closed loop.
    #[must_use]
    pub fn per_minute(self) -> Option<f64> {
        match self {
            Self::Closed => None,
            Self::Open { per_minute } => Some(per_minute),
        }
    }
}

/// When one instance's turns start under an open loop, from the hold's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    pub phase: Duration,
    pub interval: Duration,
}

impl Schedule {
    /// Instance `n` of `instances` at a run-wide `per_minute`.
    #[must_use]
    pub fn of_instance(per_minute: f64, instances: usize, n: usize) -> Self {
        let gap = Duration::from_secs_f64(60.0 / per_minute);
        Self {
            phase: gap * u32::try_from(n).unwrap_or(u32::MAX),
            interval: gap * u32::try_from(instances).unwrap_or(u32::MAX),
        }
    }

    /// When turn `k` starts.
    #[must_use]
    pub fn start(&self, k: usize) -> Duration {
        self.phase + self.interval * u32::try_from(k).unwrap_or(u32::MAX)
    }
}

/// Starts `turn(k)` at each of `schedule`'s times from now until `over` is
/// set or `limit` turns have started, without waiting for one to end before
/// the next starts, and answers every turn's output once all have ended, in
/// the order they ended. A turn is cut off by `turn` itself (its own deadline
/// after the hold), never here.
pub async fn open_loop<T, F, Fut>(
    schedule: Schedule,
    limit: Option<usize>,
    mut over: watch::Receiver<bool>,
    mut turn: F,
) -> Vec<T>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = T>,
{
    let begin = Instant::now();
    let mut running = FuturesUnordered::new();
    let mut ended = Vec::new();
    let mut k = 0;
    loop {
        if limit.is_some_and(|limit| k >= limit) || *over.borrow() {
            break;
        }
        let due = begin + schedule.start(k);
        tokio::select! {
            () = tokio::time::sleep_until(due) => {
                running.push(turn(k));
                k += 1;
            }
            Some(output) = running.next(), if !running.is_empty() => ended.push(output),
            _ = over.wait_for(|set| *set) => break,
        }
    }
    while let Some(output) = running.next().await {
        ended.push(output);
    }
    ended
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;

    #[test]
    fn the_runs_rate_is_spread_evenly_over_its_instances() {
        // 120 a minute over 3 instances: a turn every 0.5 s, each instance
        // every 1.5 s, the second instance half a second after the first.
        let second = Schedule::of_instance(120.0, 3, 1);
        assert_eq!(second.phase, Duration::from_millis(500));
        assert_eq!(second.interval, Duration::from_millis(1500));
        assert_eq!(second.start(2), Duration::from_millis(3500));
        for wrong in [0.0, -1.0, f64::NAN, f64::INFINITY, 60_001.0] {
            assert!(Pacing::open(wrong).is_err(), "{wrong}");
        }
        assert_eq!(Pacing::open(30.0).unwrap().per_minute(), Some(30.0));
        assert_eq!(Pacing::Closed.per_minute(), None);
    }

    /// On tokio's paused clock: turns that take 5 s each, scheduled once a
    /// second, start on schedule whatever their latency (an open loop), so
    /// five run at once; the hold's end starts no more and every started
    /// turn still ends.
    #[tokio::test(start_paused = true)]
    async fn turns_start_on_schedule_whatever_the_others_latency() {
        let (over_tx, over) = watch::channel(false);
        let begin = Instant::now();
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let schedule = Schedule::of_instance(60.0, 1, 0);
        let run = open_loop(schedule, None, over, |k| {
            let (running, most) = (Arc::clone(&running), Arc::clone(&most));
            async move {
                let started = begin.elapsed();
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(5)).await;
                running.fetch_sub(1, Ordering::SeqCst);
                (k, started)
            }
        });
        let hold = async {
            tokio::time::sleep(Duration::from_millis(9_500)).await;
            let _ = over_tx.send(true);
        };
        let (mut ended, ()) = tokio::join!(run, hold);
        ended.sort_by_key(|(k, _)| *k);
        let starts: Vec<Duration> = ended.iter().map(|(_, at)| *at).collect();
        let expected: Vec<Duration> = (0..10).map(Duration::from_secs).collect();
        assert_eq!(starts, expected);
        assert_eq!(most.load(Ordering::SeqCst), 5);
        assert_eq!(running.load(Ordering::SeqCst), 0, "every turn ended");
    }

    #[tokio::test(start_paused = true)]
    async fn a_limit_starts_that_many_turns_and_then_ends_without_the_hold() {
        let (_over_tx, over) = watch::channel(false);
        let ended = open_loop(
            Schedule::of_instance(600.0, 2, 1),
            Some(3),
            over,
            |k| async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                k
            },
        )
        .await;
        assert_eq!(ended.len(), 3);
    }
}
