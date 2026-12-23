// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! One instance: its `sven rc` host, supervised for the whole run (a headless
//! agent profile has none), and the turns it completes while it is held.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWriteExt as _, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch, Semaphore};
use tokio::task::JoinHandle;

use crate::logins::{Login, LoginKind};
use crate::meter::Meter;
use crate::os::{ExitUsage, Started};
use crate::pacing::Schedule;
use crate::report::{AtExit, InstanceResult, ProcessTree, State, Turn, TurnStatus};
use crate::turns::{InstanceRef, Source, TurnOutcome};

/// How long a host may take to end after it is asked to, before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long a turn that is running when the hold ends may take to finish.
const TURN_GRACE: Duration = Duration::from_secs(120);
/// The most a host's output is kept of, for the reason it ended: lines.
const TAIL_LINES: usize = 6;
/// The most of a hosted sign-in a host reads.
const MAX_LOGIN_BYTES: usize = 64 * 1024;
/// The marker a host's last words carry when the server refused to admit it
/// (`src/run/remote.rs`).
const REFUSED_MARKER: &str = "[sven:refused] ";

/// What an instance is told about the run.
pub struct Spec {
    pub id: String,
    /// The server sign-in of its host; none for an instance that runs
    /// headless turns only.
    pub sign_in: Option<SignIn>,
    pub sven: PathBuf,
    /// The instance's own directory: its home, its work, its turns.
    pub dir: PathBuf,
    pub connect_timeout: Duration,
    pub turns: Source,
    /// When its turns start.
    pub pacing: InstancePacing,
    /// The turns it runs before it waits for the hold to end; `None`: as
    /// many as the hold allows.
    pub turn_limit: Option<usize>,
}

/// How an instance's host signs in to the server.
pub struct SignIn {
    pub login: Login,
    pub kind: LoginKind,
}

/// When one instance starts its turns ([`crate::pacing`]).
#[derive(Debug, Clone, Copy)]
pub enum InstancePacing {
    /// The next when the last ended.
    Closed,
    /// On this schedule from the hold's start, whatever the others' latency.
    Open(Schedule),
}

/// What the run tells every instance, and how they tell it.
#[derive(Clone)]
pub struct Control {
    /// Limits how many hosts are starting at once.
    pub starting: Arc<Semaphore>,
    /// One message when this instance is connected (true), refused or
    /// failed (false).
    pub settled: mpsc::UnboundedSender<bool>,
    /// One message when a connected instance has run its turn limit.
    pub done: mpsc::UnboundedSender<()>,
    /// True once every instance has settled: the hold begins.
    pub go: watch::Receiver<bool>,
    /// True once the hold is over: no new turn starts.
    pub over: watch::Receiver<bool>,
    /// True when the run is interrupted: stop at once.
    pub abort: watch::Receiver<bool>,
}

/// What the host's own words showed.
#[derive(Default)]
struct Seen {
    connected: bool,
    refusal: Option<String>,
}

struct Host {
    /// None for the host of an instance that has no host: a headless one.
    child: Option<Started>,
    pid: u32,
    seen: watch::Receiver<Seen>,
    tail: Arc<Mutex<VecDeque<String>>>,
    readers: Vec<JoinHandle<()>>,
}

impl Host {
    async fn start(spec: &Spec, sign_in: &SignIn) -> Result<Self, String> {
        let home = spec.dir.join("home");
        let mut command = Command::new(&spec.sven);
        let hosted_login = match sign_in.kind {
            LoginKind::StartCredential => {
                let work = spec.dir.join("work");
                std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
                command
                    .args(["rc", "--login-file"])
                    .arg(&sign_in.login.path)
                    .arg("--working-dir")
                    .arg(&work);
                None
            }
            LoginKind::Hosted => {
                // The sandbox is all the host reaches: its home is inside it.
                let sandbox = spec.dir.join("sandbox");
                std::fs::create_dir_all(sandbox.join("home"))
                    .map_err(|e| format!("{}: {e}", sandbox.display()))?;
                command.args(["rc", "--hosted", "--sandbox"]).arg(&sandbox);
                let text = std::fs::read(&sign_in.login.path)
                    .map_err(|e| format!("the sign-in {}: {e}", sign_in.login.path.display()))?;
                if text.len() > MAX_LOGIN_BYTES {
                    return Err(format!(
                        "the sign-in {} is larger than 64 KiB",
                        sign_in.login.path.display()
                    ));
                }
                Some(text)
            }
        };
        let home = if sign_in.kind == LoginKind::Hosted {
            spec.dir.join("sandbox/home")
        } else {
            home
        };
        std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
        command
            .env("HOME", &home)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CACHE_HOME")
            .stdin(if hosted_login.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::os::contain(&mut command);
        let mut started = Started::new(
            command
                .spawn()
                .map_err(|e| format!("starting {}: {e}", spec.sven.display()))?,
        );
        let child = started.child_mut();
        let pid = child.id().unwrap_or(0);
        if let (Some(text), Some(mut stdin)) = (hosted_login, child.stdin.take()) {
            // Closing standard input ends the sign-in the host is reading.
            if let Err(e) = stdin.write_all(&text).await {
                crate::os::kill_group(pid);
                return Err(format!("sending the sign-in to the host: {e}"));
            }
        }
        let (tell, seen) = watch::channel(Seen::default());
        let tell = Arc::new(tell);
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let mut readers = Vec::new();
        if let Some(out) = child.stdout.take() {
            readers.push(read_lines(out, Arc::clone(&tell), Arc::clone(&tail)));
        }
        if let Some(err) = child.stderr.take() {
            readers.push(read_lines(err, tell, Arc::clone(&tail)));
        }
        Ok(Self {
            child: Some(started),
            pid,
            seen,
            tail,
            readers,
        })
    }

    /// The stand-in for the host of an instance that runs headless turns
    /// only: it never connects, never ends and has nothing to stop.
    fn absent() -> Self {
        let (_, seen) = watch::channel(Seen::default());
        Self {
            child: None,
            pid: 0,
            seen,
            tail: Arc::default(),
            readers: Vec::new(),
        }
    }

    /// The host's last words, for the reason it ended.
    fn last_words(&self) -> String {
        let tail = self
            .tail
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        tail.iter().cloned().collect::<Vec<_>>().join(" | ")
    }

    /// Ends the host and everything it started: asked, then forced.
    async fn stop(&mut self) {
        let Some(child) = &mut self.child else {
            return;
        };
        crate::os::terminate_group(self.pid);
        if tokio::time::timeout(STOP_GRACE, child.wait())
            .await
            .is_err()
        {
            crate::os::kill_group(self.pid);
            let _ = child.wait().await;
        }
        // Whatever is left of the group is ended too.
        crate::os::kill_group(self.pid);
    }

    /// What the host's tree used in all, once it has ended and been reaped.
    fn take_usage(&mut self) -> Option<Result<ExitUsage, &'static str>> {
        self.child.as_mut().and_then(Started::take_usage)
    }

    /// Waits for what the host said last to be read (its pipes close when it ends).
    async fn drain(&mut self) {
        for reader in self.readers.drain(..) {
            let _ = tokio::time::timeout(Duration::from_secs(2), reader).await;
        }
    }
}

fn read_lines(
    stream: impl AsyncRead + Unpin + Send + 'static,
    tell: Arc<watch::Sender<Seen>>,
    tail: Arc<Mutex<VecDeque<String>>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if line.starts_with(sven_remote::WAITING_LINE) {
                tell.send_modify(|seen| seen.connected = true);
            } else if let Some(refusal) = line.strip_prefix(REFUSED_MARKER) {
                tell.send_modify(|seen| seen.refusal = Some(format!("HTTP {refusal}")));
            }
            let mut tail = tail
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if tail.len() == TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(line);
        }
    })
}

/// Completes when the process of a host has ended; never for an absent one.
/// Takes the field, not the host, so a caller can wait on its output too.
async fn exited(child: &mut Option<Started>) -> std::io::Result<ExitStatus> {
    match child {
        Some(child) => child.wait().await,
        None => std::future::pending().await,
    }
}

/// Completes once the flag `rx` carries is true (or its sender is gone). The
/// guard `wait_for` returns is dropped here, never held across another await.
async fn flagged(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|set| *set).await;
}

/// What settled an instance before the hold.
enum Settled {
    Connected,
    Exited(ExitStatus),
    TimedOut,
    Aborted,
}

async fn settle(host: &mut Host, within: Duration, abort: &mut watch::Receiver<bool>) -> Settled {
    let deadline = tokio::time::sleep(within);
    tokio::pin!(deadline);
    loop {
        if host.seen.borrow().connected {
            return Settled::Connected;
        }
        tokio::select! {
            changed = host.seen.changed() => {
                // The readers ended: the host's output is closed; its exit follows.
                if changed.is_err() {
                    return match exited(&mut host.child).await {
                        Ok(status) => Settled::Exited(status),
                        Err(_) => Settled::Aborted,
                    };
                }
            }
            status = exited(&mut host.child) => {
                return status.map_or(Settled::Aborted, Settled::Exited);
            }
            () = &mut deadline => return Settled::TimedOut,
            _ = flagged(abort) => return Settled::Aborted,
        }
    }
}

/// Runs the instance for the whole run and says what became of it.
pub async fn drive(spec: Spec, mut control: Control, meter: Arc<Meter>) -> InstanceResult {
    let mut result = Outcome::new(&spec.id);
    let Some(sign_in) = &spec.sign_in else {
        return drive_headless(&spec, control, &meter, result).await;
    };
    let starting = tokio::select! {
        permit = Arc::clone(&control.starting).acquire_owned() => permit.ok(),
        _ = flagged(&mut control.abort) => None,
    };
    let Some(starting) = starting else {
        let _ = control.settled.send(false);
        return result.ended(
            State::Failed,
            Some("interrupted before it started".into()),
            &meter,
        );
    };
    let mut host = match Host::start(&spec, sign_in).await {
        Ok(host) => host,
        Err(reason) => {
            let _ = control.settled.send(false);
            return result.ended(State::Failed, Some(reason), &meter);
        }
    };
    meter.set_host(host.pid);
    let settled = settle(&mut host, spec.connect_timeout, &mut control.abort).await;
    drop(starting);
    let _ = control.settled.send(matches!(settled, Settled::Connected));
    let ending = match settled {
        Settled::Connected => {
            result.connected = true;
            hold(&spec, &mut control, &mut host, &meter, &mut result).await
        }
        Settled::Exited(status) => {
            host.drain().await;
            let refusal = host.seen.borrow().refusal.clone();
            match refusal {
                Some(reason) => Ending::Refused(reason),
                None => Ending::Failed(format!(
                    "exited before it connected ({status}): {}",
                    host.last_words()
                )),
            }
        }
        Settled::TimedOut => Ending::Failed(format!(
            "did not connect within {} s: {}",
            spec.connect_timeout.as_secs(),
            host.last_words()
        )),
        Settled::Aborted => Ending::Failed("interrupted".into()),
    };
    host.stop().await;
    meter.set_host(0);
    if let Some(usage) = host.take_usage() {
        meter.ended(usage);
    }
    match ending {
        Ending::Held => result.ended(State::Held, None, &meter),
        Ending::Refused(reason) => result.ended(State::Refused, Some(reason), &meter),
        Ending::Failed(reason) => result.ended(State::Failed, Some(reason), &meter),
    }
}

/// An instance with no host: it is ready at once and runs its turns for the hold.
async fn drive_headless(
    spec: &Spec,
    mut control: Control,
    meter: &Arc<Meter>,
    mut result: Outcome,
) -> InstanceResult {
    let _ = control.settled.send(true);
    result.connected = true;
    let ending = hold(spec, &mut control, &mut Host::absent(), meter, &mut result).await;
    match ending {
        Ending::Held => result.ended(State::Held, None, meter),
        Ending::Refused(reason) => result.ended(State::Refused, Some(reason), meter),
        Ending::Failed(reason) => result.ended(State::Failed, Some(reason), meter),
    }
}

enum Ending {
    Held,
    Refused(String),
    Failed(String),
}

/// Holds a connected instance until the hold is over, running its turns.
async fn hold(
    spec: &Spec,
    control: &mut Control,
    host: &mut Host,
    meter: &Arc<Meter>,
    result: &mut Outcome,
) -> Ending {
    let mut abort = control.abort.clone();
    tokio::select! {
        _ = flagged(&mut control.go) => {}
        status = exited(&mut host.child) => return lost(host, status).await,
        _ = flagged(&mut abort) => return Ending::Failed("interrupted".into()),
    }
    if !matches!(spec.turns, Source::None) {
        let ran = match spec.pacing {
            InstancePacing::Closed => closed_loop(spec, control, host, meter, result).await,
            InstancePacing::Open(schedule) => {
                open_loop(spec, schedule, control, host, meter, result).await
            }
        };
        if let Some(ending) = ran {
            return ending;
        }
        // Its turn limit is run: the run hears so, and it is held to the end.
        let _ = control.done.send(());
    }
    tokio::select! {
        _ = flagged(&mut control.over) => Ending::Held,
        status = exited(&mut host.child) => lost(host, status).await,
        _ = flagged(&mut abort) => Ending::Failed("interrupted".into()),
    }
}

/// Runs turns one after another until the hold is over or the turn limit is
/// run (`None`), or the instance ends (`Some`).
async fn closed_loop(
    spec: &Spec,
    control: &mut Control,
    host: &mut Host,
    meter: &Arc<Meter>,
    result: &mut Outcome,
) -> Option<Ending> {
    let mut abort = control.abort.clone();
    for next in 0.. {
        if *control.over.borrow() || spec.turn_limit.is_some_and(|limit| next >= limit) {
            return None;
        }
        let turn_id = format!("{}-t{next}", spec.id);
        let started = Instant::now();
        let turn = guarded_turn(spec, &turn_id, meter, control);
        tokio::pin!(turn);
        let (outcome, ending) = tokio::select! {
            outcome = &mut turn => (outcome, None),
            status = exited(&mut host.child) => {
                (TurnOutcome::failed("its host ended during the turn", None, None), Some(lost(host, status).await))
            }
            _ = flagged(&mut abort) => {
                (TurnOutcome::failed("interrupted", None, None), Some(Ending::Failed("interrupted".into())))
            }
        };
        result.record(&turn_id, started.elapsed(), outcome);
        if ending.is_some() {
            return ending;
        }
    }
    None
}

/// Starts turns on `schedule` until the hold is over or the turn limit is
/// started, and waits for all of them (`None`), or the instance ends
/// (`Some`; its running turns are stopped).
async fn open_loop(
    spec: &Spec,
    schedule: Schedule,
    control: &mut Control,
    host: &mut Host,
    meter: &Arc<Meter>,
    result: &mut Outcome,
) -> Option<Ending> {
    let mut abort = control.abort.clone();
    let shared: &Control = control;
    let turns = crate::pacing::open_loop(schedule, spec.turn_limit, shared.over.clone(), |k| {
        let turn_id = format!("{}-t{k}", spec.id);
        async move {
            let started = Instant::now();
            let outcome = guarded_turn(spec, &turn_id, meter, shared).await;
            (turn_id, started.elapsed(), outcome)
        }
    });
    let (ended, ending) = tokio::select! {
        ended = turns => (ended, None),
        status = exited(&mut host.child) => (Vec::new(), Some(lost(host, status).await)),
        _ = flagged(&mut abort) => (Vec::new(), Some(Ending::Failed("interrupted".into()))),
    };
    for (turn_id, took, outcome) in ended {
        result.record(&turn_id, took, outcome);
    }
    ending
}

/// One turn, cut off when it outlasts the hold by [`TURN_GRACE`] or the run
/// is interrupted; a cut-off turn's processes end with it.
async fn guarded_turn(
    spec: &Spec,
    turn_id: &str,
    meter: &Arc<Meter>,
    control: &Control,
) -> TurnOutcome {
    let (mut over, mut abort) = (control.over.clone(), control.abort.clone());
    let cut_off = async {
        let _ = flagged(&mut over).await;
        tokio::time::sleep(TURN_GRACE).await;
    };
    tokio::select! {
        outcome = run_turn(spec, turn_id, meter) => outcome,
        () = cut_off => TurnOutcome::failed("cut off: it outlasted the hold", None, None),
        _ = flagged(&mut abort) => TurnOutcome::failed("interrupted", None, None),
    }
}

async fn lost(host: &mut Host, status: std::io::Result<ExitStatus>) -> Ending {
    host.drain().await;
    let how = status.map_or_else(|e| format!("lost: {e}"), |s| s.to_string());
    Ending::Failed(format!("exited ({how}): {}", host.last_words()))
}

async fn run_turn(spec: &Spec, turn_id: &str, meter: &Arc<Meter>) -> TurnOutcome {
    match &spec.turns {
        Source::None => TurnOutcome::failed("no turns are run in this profile", None, None),
        Source::Local(local) => {
            let workspace = spec.dir.join("turns").join(turn_id);
            let log = spec.dir.join("logs");
            if let Err(e) = std::fs::create_dir_all(&log)
                .and_then(|()| std::fs::create_dir_all(spec.dir.join("turn-home")))
            {
                return TurnOutcome::failed(format!("the turn's directories: {e}"), None, None);
            }
            local
                .run(
                    &workspace,
                    &spec.dir.join("turn-home"),
                    &log.join(format!("{turn_id}.log")),
                    meter,
                )
                .await
        }
        Source::Hosted(hosted) => {
            let instance = InstanceRef {
                id: spec.id.clone(),
                login: spec
                    .sign_in
                    .as_ref()
                    .map_or_else(String::new, |sign_in| sign_in.login.name.clone()),
            };
            hosted.run_turn(&instance, turn_id).await
        }
    }
}

/// An instance's result as it is built.
struct Outcome {
    id: String,
    connected: bool,
    turns: Vec<Turn>,
}

impl Outcome {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            connected: false,
            turns: Vec::new(),
        }
    }

    fn record(&mut self, turn_id: &str, took: Duration, outcome: TurnOutcome) {
        self.turns.push(Turn {
            turn_id: turn_id.to_string(),
            status: outcome.status,
            exit_code: outcome.exit_code,
            artifact_dir: outcome.artifact_dir.map(|dir| dir.display().to_string()),
            duration_ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
            reason: outcome.reason,
        });
    }

    fn ended(self, state: State, reason: Option<String>, meter: &Meter) -> InstanceResult {
        let completed = self
            .turns
            .iter()
            .filter(|t| t.status == TurnStatus::Completed)
            .count();
        InstanceResult {
            id: self.id,
            state,
            reason,
            connected: self.connected,
            accepted_turns: self.turns.len(),
            completed_turns: completed,
            failed_turns: self.turns.len() - completed,
            turns: self.turns,
            process_tree: if state == State::Refused {
                ProcessTree::unavailable(
                    "refused: nothing ran",
                    0,
                    AtExit::unavailable("refused: nothing ran", 0),
                )
            } else {
                meter.result()
            },
        }
    }
}
