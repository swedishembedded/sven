// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The load of a person's own computer, reported to the server while `sven
//! rc` serves it, so a conversation shows CPU, memory and storage as it does
//! for a server's own environments.
//!
//! One report goes out [`FIRST_REPORT_DELAY`] after the host attaches (its CPU
//! is measured from a baseline taken at attach) and then every [`PERIOD`], one
//! request at a time: a request that outlasts a period delays the next, it
//! never overlaps it. A server that has no such endpoint (404 or 405, an older
//! one) ends the reporting for the run, said once; any other failure is tried
//! again at the next tick, never sooner. Reporting is a task of its own:
//! nothing the host does waits for it, and it ends with the host's
//! attachment.
//!
//! Swedish Embedded AB implements solutions for showing what an agent's
//! machine has left to give it, for its clients. If your team needs expertise
//! in resource accounting for remote agent hosts then you can procure our
//! services by sending an email to info@swedishembedded.com.

// Measured on Linux alone; the rest still compiles, and is tested, everywhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sven_control::remote::UsageReport;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

#[cfg(target_os = "linux")]
mod sample;

/// How often the load is reported.
pub(crate) const PERIOD: Duration = Duration::from_secs(30);

/// How long after attaching the first report waits: CPU is an average between
/// two readings, so it needs a short stretch to measure, and the first report
/// never averages since the machine started. Memory and storage wait with it.
pub(crate) const FIRST_REPORT_DELAY: Duration = Duration::from_secs(5);

/// What the server made of a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// It took the report.
    Accepted,
    /// It has no such endpoint: an older server.
    Unsupported,
}

/// Where reports go.
#[async_trait]
pub(crate) trait UsageSink: Send + Sync {
    /// Posts `report`.
    ///
    /// # Errors
    ///
    /// The server could not be reached or refused the report.
    async fn deliver(&self, report: &UsageReport) -> anyhow::Result<Delivery>;
}

/// Reports what `sample` reads to `sink` every `period`, the first `first_in`
/// from now, until the sink says it does not take them.
pub(crate) async fn report_every(
    first_in: Duration,
    period: Duration,
    mut sample: impl FnMut() -> anyhow::Result<UsageReport>,
    sink: &dyn UsageSink,
) {
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + first_in, period);
    // A request that outlasts a period is not made up for by a burst.
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut failing = false;
    loop {
        ticks.tick().await;
        let attempt = match sample() {
            Ok(report) => sink.deliver(&report).await,
            Err(e) => Err(e.context("reading the machine's load")),
        };
        match attempt {
            Ok(Delivery::Accepted) => failing = false,
            Ok(Delivery::Unsupported) => {
                tracing::info!("the server takes no usage reports; not reporting this run");
                return;
            }
            Err(e) => {
                // Said once while it lasts; the next tick tries again.
                if failing {
                    tracing::debug!("usage report failed again: {e:#}");
                } else {
                    tracing::warn!("usage report failed, trying again in {period:?}: {e:#}");
                }
                failing = true;
            }
        }
    }
}

/// A running report loop. Dropping it stops the reporting, also a request
/// in flight.
pub(crate) struct Reporting(JoinHandle<()>);

impl Reporting {
    /// Starts reporting what `sample` reads to `sink`, the first report
    /// `first_in` from now and then every `period`.
    pub(crate) fn spawn(
        first_in: Duration,
        period: Duration,
        sample: impl FnMut() -> anyhow::Result<UsageReport> + Send + 'static,
        sink: Arc<dyn UsageSink>,
    ) -> Self {
        Self(tokio::spawn(async move {
            report_every(first_in, period, sample, sink.as_ref()).await;
        }))
    }
}

impl Drop for Reporting {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Starts reporting this machine's load to `sink`, its storage that of
/// `working_dir`'s filesystem. Only Linux can say what it is; elsewhere
/// nothing is reported.
pub(crate) fn start(sink: Arc<dyn UsageSink>, working_dir: &std::path::Path) -> Option<Reporting> {
    #[cfg(target_os = "linux")]
    {
        let mut sampler = sample::Sampler::new(working_dir);
        Some(Reporting::spawn(
            FIRST_REPORT_DELAY,
            PERIOD,
            move || sampler.sample(),
            sink,
        ))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (sink, working_dir);
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use tokio::sync::{mpsc, Notify};
    use tokio::time::Instant;

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn report() -> UsageReport {
        UsageReport {
            cpu_millicores: 1,
            cpu_capacity_millicores: 2,
            memory_bytes: 3,
            memory_capacity_bytes: 4,
            disk_used_bytes: 5,
            disk_capacity_bytes: 6,
        }
    }

    /// A server: what each of its answers is, in order (the last one for
    /// every request after), and when each request came and went.
    struct FakeServer {
        answers: Mutex<Vec<Answer>>,
        started: Instant,
        /// When each request arrived, after the first report's clock.
        arrivals: mpsc::UnboundedSender<Duration>,
        in_flight: AtomicUsize,
        most_in_flight: AtomicUsize,
        /// Held by a request that must not finish until released.
        release: Notify,
    }

    #[derive(Clone, Copy)]
    enum Answer {
        Accept,
        Older,
        Fail,
        /// Accepts once `release` is notified.
        AcceptWhenReleased,
    }

    impl FakeServer {
        fn new(answers: Vec<Answer>) -> (Arc<Self>, mpsc::UnboundedReceiver<Duration>) {
            let (arrivals, seen) = mpsc::unbounded_channel();
            let server = Arc::new(Self {
                answers: Mutex::new(answers),
                started: Instant::now(),
                arrivals,
                in_flight: AtomicUsize::new(0),
                most_in_flight: AtomicUsize::new(0),
                release: Notify::new(),
            });
            (server, seen)
        }
    }

    #[async_trait]
    impl UsageSink for FakeServer {
        async fn deliver(&self, got: &UsageReport) -> anyhow::Result<Delivery> {
            assert_eq!(*got, report());
            let _ = self.arrivals.send(self.started.elapsed());
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_in_flight.fetch_max(now, Ordering::SeqCst);
            let answer = {
                let mut answers = self.answers.lock().unwrap();
                if answers.len() > 1 {
                    answers.remove(0)
                } else {
                    answers[0]
                }
            };
            if matches!(answer, Answer::AcceptWhenReleased) {
                self.release.notified().await;
            }
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            match answer {
                Answer::Accept | Answer::AcceptWhenReleased => Ok(Delivery::Accepted),
                Answer::Older => Ok(Delivery::Unsupported),
                Answer::Fail => Err(anyhow::anyhow!("the server is down")),
            }
        }
    }

    /// When the requests came, in seconds after the first report's delay.
    fn seconds(times: &[Duration]) -> Vec<u64> {
        times
            .iter()
            .map(|at| (*at - FIRST_REPORT_DELAY).as_secs())
            .collect()
    }

    /// The `n` arrival times the server sees from a reporting that started
    /// with it.
    async fn arrivals(seen: &mut mpsc::UnboundedReceiver<Duration>, n: usize) -> Vec<Duration> {
        let mut times = Vec::new();
        while times.len() < n {
            times.push(seen.recv().await.expect("the reporting goes on"));
        }
        times
    }

    /// The first CPU figure is a measurement over a short interval from
    /// attach, so nothing is sent before it has passed.
    #[tokio::test(start_paused = true)]
    async fn the_first_report_waits_for_the_measuring_interval() {
        let (server, mut seen) = FakeServer::new(vec![Answer::Accept]);
        let _reporting = Reporting::spawn(FIRST_REPORT_DELAY, PERIOD, || Ok(report()), server);
        tokio::time::sleep(FIRST_REPORT_DELAY - SECOND).await;
        assert!(seen.try_recv().is_err(), "a report before the interval");
        assert_eq!(arrivals(&mut seen, 1).await, [FIRST_REPORT_DELAY]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_reports_after_the_first_come_every_period() {
        let (server, mut seen) = FakeServer::new(vec![Answer::Accept]);
        let _reporting = Reporting::spawn(FIRST_REPORT_DELAY, PERIOD, || Ok(report()), server);
        assert_eq!(seconds(&arrivals(&mut seen, 4).await), [0, 30, 60, 90]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_with_no_such_endpoint_ends_the_reporting_for_the_run() {
        let (server, mut seen) = FakeServer::new(vec![Answer::Accept, Answer::Older]);
        let reporting = Reporting::spawn(FIRST_REPORT_DELAY, PERIOD, || Ok(report()), server);
        assert_eq!(seconds(&arrivals(&mut seen, 2).await), [0, 30]);
        tokio::time::sleep(PERIOD * 10).await;
        assert!(seen.try_recv().is_err(), "no report after it said no");
        assert!(reporting.0.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_report_is_tried_again_at_the_next_tick_and_not_sooner() {
        let (server, mut seen) = FakeServer::new(vec![Answer::Fail, Answer::Fail, Answer::Accept]);
        let _reporting = Reporting::spawn(FIRST_REPORT_DELAY, PERIOD, || Ok(report()), server);
        assert_eq!(seconds(&arrivals(&mut seen, 4).await), [0, 30, 60, 90]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_load_that_cannot_be_read_is_tried_again_at_the_next_tick() {
        let (server, mut seen) = FakeServer::new(vec![Answer::Accept]);
        let reads = AtomicUsize::new(0);
        let _reporting = Reporting::spawn(
            FIRST_REPORT_DELAY,
            PERIOD,
            move || {
                if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                    anyhow::bail!("/proc is gone")
                }
                Ok(report())
            },
            server,
        );
        assert_eq!(seconds(&arrivals(&mut seen, 2).await), [30, 60]);
    }

    #[tokio::test(start_paused = true)]
    async fn only_one_request_is_in_flight_and_a_slow_one_is_not_made_up_for() {
        let (server, mut seen) = FakeServer::new(vec![Answer::AcceptWhenReleased, Answer::Accept]);
        let _reporting = Reporting::spawn(
            FIRST_REPORT_DELAY,
            PERIOD,
            || Ok(report()),
            Arc::clone(&server) as _,
        );
        assert_eq!(seconds(&arrivals(&mut seen, 1).await), [0]);

        // Three periods pass with the first request open: nothing else is sent.
        tokio::time::sleep(PERIOD * 3 + SECOND).await;
        assert!(
            seen.try_recv().is_err(),
            "a second request overlapped the first"
        );

        server.release.notify_one();
        let next = arrivals(&mut seen, 2).await;
        // The overdue tick is taken once, then the period is kept.
        assert_eq!(next[1] - next[0], PERIOD);
        assert_eq!(server.most_in_flight.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_reporting_stops_with_the_host_that_held_it() {
        let (server, mut seen) = FakeServer::new(vec![Answer::Accept]);
        let reporting = Reporting::spawn(FIRST_REPORT_DELAY, PERIOD, || Ok(report()), server);
        assert_eq!(seconds(&arrivals(&mut seen, 2).await), [0, 30]);
        drop(reporting);
        tokio::time::sleep(PERIOD * 10).await;
        assert!(seen.try_recv().is_err(), "a report after the host stopped");
    }
}
