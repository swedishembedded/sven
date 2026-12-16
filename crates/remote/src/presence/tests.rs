// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The renewal loop against a scripted server, on tokio's paused clock: when
//! each renewal goes, what it says, and how each answer steers the next.

use std::sync::Mutex;

use async_trait::async_trait;
use sven_control::presence::PresenceGrant;
use tokio::time::Instant;

use super::*;

const SECOND: Duration = Duration::from_secs(1);

/// A server answering from a script (its last answer for every request
/// after), keeping each renewal with when it came.
struct Scripted {
    answers: Mutex<Vec<Result<Answer, &'static str>>>,
    heard: Mutex<Vec<(Duration, PresenceRenewal)>>,
    started: Instant,
}

impl Scripted {
    fn new(answers: Vec<Result<Answer, &'static str>>) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers),
            heard: Mutex::new(Vec::new()),
            started: Instant::now(),
        })
    }

    fn heard(&self) -> Vec<(Duration, PresenceRenewal)> {
        self.heard.lock().unwrap().clone()
    }
}

#[async_trait]
impl PresenceSink for Scripted {
    async fn renew(&self, renewal: &PresenceRenewal) -> anyhow::Result<Answer> {
        self.heard
            .lock()
            .unwrap()
            .push((self.started.elapsed(), renewal.clone()));
        let mut answers = self.answers.lock().unwrap();
        let answer = if answers.len() > 1 {
            answers.remove(0)
        } else {
            answers[0].clone()
        };
        answer.map_err(|e| anyhow::anyhow!(e))
    }
}

/// Generations in memory, as a slot keeps them.
struct Counted(u64);

impl Generations for Counted {
    fn instance(&self) -> &str {
        "cli-test0001"
    }
    fn current(&self) -> u64 {
        self.0
    }
    fn next(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }
}

fn granted(renew_seconds: u64) -> Result<Answer, &'static str> {
    Ok(Answer::Granted(PresenceGrant {
        renew_seconds,
        lease_seconds: 4 * renew_seconds,
    }))
}

/// Runs the loop on `server` for `run`, then stops it (the client exits),
/// and answers what the server heard. `use_at` marks the person's use at
/// those offsets.
async fn run(
    server: &Arc<Scripted>,
    run: Duration,
    use_at: &[Duration],
) -> Vec<(Duration, PresenceRenewal)> {
    let used = Arc::new(AtomicBool::new(false));
    let (stop, stopped) = oneshot::channel();
    let sink = Arc::clone(server);
    let flag = Arc::clone(&used);
    let task = tokio::spawn(async move {
        let mut generations = Counted(1);
        // No scatter: the waits are exactly what the server asked for.
        renew_until(
            sink.as_ref(),
            PresenceClient::Cli,
            &mut generations,
            &flag,
            |d| d,
            stopped,
        )
        .await;
    });
    let started = Instant::now();
    for at in use_at {
        tokio::time::sleep_until(started + *at).await;
        used.store(true, Ordering::Release);
    }
    tokio::time::sleep_until(started + run).await;
    let _ = stop.send(());
    task.await.unwrap();
    server.heard()
}

fn times(heard: &[(Duration, PresenceRenewal)]) -> Vec<u64> {
    heard.iter().map(|(at, _)| at.as_secs()).collect()
}

#[tokio::test(start_paused = true)]
async fn renews_at_once_then_as_granted_and_says_goodbye_on_exit() {
    let server = Scripted::new(vec![granted(30)]);
    let heard = run(&server, Duration::from_secs(70), &[Duration::from_secs(40)]).await;
    assert_eq!(times(&heard), [0, 30, 60, 70]);
    let activity: Vec<bool> = heard.iter().map(|(_, r)| r.activity).collect();
    assert_eq!(
        activity,
        [false, false, true, false],
        "used at 40 s: told once, at the next renewal"
    );
    let (_, last) = heard.last().unwrap();
    assert!(last.disconnect && last.generation == 1, "{last:?}");
    assert!(heard[..3].iter().all(|(_, r)| !r.disconnect));
}

#[tokio::test(start_paused = true)]
async fn an_obsolete_generation_starts_a_new_one_at_once() {
    let server = Scripted::new(vec![Ok(Answer::Obsolete), granted(30)]);
    let heard = run(&server, Duration::from_secs(31), &[]).await;
    let generations: Vec<(u64, u64)> = heard
        .iter()
        .map(|(at, r)| (at.as_secs(), r.generation))
        .collect();
    assert_eq!(generations, [(0, 1), (0, 2), (30, 2), (31, 2)]);
}

#[tokio::test(start_paused = true)]
async fn a_rate_limit_waits_its_retry_after() {
    let server = Scripted::new(vec![
        granted(30),
        Ok(Answer::RateLimited(Duration::from_secs(90))),
        granted(30),
    ]);
    // Stopped between two renewals: a stop at the very instant of one may
    // come before or after it.
    let heard = run(&server, Duration::from_secs(140), &[]).await;
    assert_eq!(times(&heard), [0, 30, 120, 140]);
}

#[tokio::test(start_paused = true)]
async fn an_older_server_or_a_refused_key_ends_it_without_a_goodbye() {
    for answer in [
        Ok(Answer::Unsupported),
        Ok(Answer::Refused("not_a_machine_key".into())),
    ] {
        let server = Scripted::new(vec![answer]);
        let heard = run(&server, Duration::from_secs(600), &[]).await;
        assert_eq!(times(&heard), [0], "asked once, never again this run");
    }
}

#[tokio::test(start_paused = true)]
async fn an_unreachable_server_is_tried_again_and_told_the_use_it_missed() {
    let server = Scripted::new(vec![granted(20), Err("connection refused"), granted(20)]);
    let heard = run(&server, Duration::from_secs(41), &[SECOND]).await;
    // Granted at 0 (every 20 s), failed at 20, tried again 20 s later.
    assert_eq!(times(&heard), [0, 20, 40, 41]);
    let activity: Vec<bool> = heard.iter().map(|(_, r)| r.activity).collect();
    assert_eq!(
        activity,
        [false, true, true, false],
        "the use it missed goes with the next"
    );
}

#[tokio::test(start_paused = true)]
async fn a_client_that_never_had_a_lease_says_no_goodbye() {
    let server = Scripted::new(vec![Err("connection refused")]);
    let heard = run(&server, Duration::from_secs(45), &[]).await;
    assert_eq!(times(&heard), [0, 30]);
    assert!(heard.iter().all(|(_, r)| !r.disconnect));
}

#[tokio::test(start_paused = true)]
async fn a_server_that_keeps_refusing_each_new_generation_is_left_alone() {
    let server = Scripted::new(vec![Ok(Answer::Obsolete)]);
    let heard = run(&server, Duration::from_secs(600), &[]).await;
    assert_eq!(heard.len(), 4, "the first and three new generations");
}

#[tokio::test(start_paused = true)]
async fn a_servers_interval_is_held_within_bounds_and_scattered() {
    let server = Scripted::new(vec![granted(0)]);
    let used = AtomicBool::new(false);
    let (stop, stopped) = oneshot::channel();
    let asked = Mutex::new(Vec::new());
    let mut generations = Counted(1);
    {
        let renewing = renew_until(
            server.as_ref(),
            PresenceClient::Ide,
            &mut generations,
            &used,
            |d| {
                asked.lock().unwrap().push(d);
                d * 2
            },
            stopped,
        );
        tokio::pin!(renewing);
        tokio::select! {
            () = &mut renewing => unreachable!("it renews until stopped"),
            () = tokio::time::sleep(Duration::from_secs(25)) => {}
        }
        let _ = stop.send(());
        renewing.await;
    }
    assert_eq!(times(&server.heard()), [0, 10, 20, 25]);
    let asked = asked.into_inner().unwrap();
    assert!(asked.iter().all(|d| *d == SHORTEST_RENEW), "{asked:?}");
}
