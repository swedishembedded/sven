// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! One run: validate everything, launch the instances, hold them, stop them
//! all, and say what each did.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch, Semaphore};

use crate::instance::{drive, Control, InstancePacing, Spec};
use crate::meter::{self, Meter};
use crate::pacing::{Pacing, Schedule};
use crate::profile::Profile;
use crate::report::{InstanceResult, Report, Totals};
use crate::task::Task;
use crate::turns::{HostedTurns, LocalTurns, Source};

/// How many hosts start at once: the rest wait their turn, so a run of
/// hundreds does not begin with hundreds of processes starting together.
const STARTING_AT_ONCE: usize = 16;

/// What a run is asked to do.
#[derive(Debug, Clone)]
pub struct Plan {
    pub profile: Profile,
    pub instances: usize,
    /// How long the instances are held, from the moment all are connected:
    /// the most, when `turns_per_instance` ends the hold first.
    pub seconds: u64,
    /// When the turns of WK-004 and WK-006 start ([`Pacing`]).
    pub pacing: Pacing,
    /// Each instance runs this many turns, then waits; the hold ends once
    /// every connected instance has run them (or `seconds` passed).
    pub turns_per_instance: Option<usize>,
    /// The remote-control server, as the sign-ins name it.
    pub server: String,
    /// The directory of sign-ins ([`crate::logins`]).
    pub logins: PathBuf,
    /// The bench task WK-004 runs.
    pub task: Option<PathBuf>,
    /// The `sven` the instances run.
    pub sven: PathBuf,
    /// Where the instances live and leave their turns' artifacts; empty or
    /// absent before the run.
    pub work_dir: PathBuf,
    /// How long a host may take to connect before it is a failure.
    pub connect_timeout: Duration,
}

/// Why a run did not produce a report.
#[derive(Debug)]
pub enum Error {
    /// The run was asked for wrongly or cannot be started: nothing started.
    Usage(String),
    /// The tool failed outside the workload (or was interrupted); every
    /// process it started was stopped.
    Tool(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Usage(message) | Self::Tool(message)) = self;
        f.write_str(message)
    }
}

impl std::error::Error for Error {}

/// What WK-006 needs from a live server and does not get.
const HOSTED_TURNS_REFUSED: &str = "WK-006 cannot run against a live server: a hosted agent takes a turn only \
from the server it is signed in to, when a person writes in one of its conversations, so the turns have to \
come through the server's own conversation interface (the one its web application uses), which this tool does not call. That server must provide: a way \
to start a conversation on a given hosted agent and send it a message from outside its web application (for \
the capacity driver); a mock model on the hosted agents' model API that answers with the task's script \
(mock-responses.yaml) deterministically; and a way for the agent to leave the profile's hello.sh as the \
turn's artifact (a sandbox-hosted agent has no shell or file tool). WK-006 is verified only against the \
scripted server: make test/capacity/clients SELF_TEST=1";

/// Runs `plan`: launches its instances, holds them for `plan.seconds`, stops
/// every process it started (also when it fails or `stop` completes) and
/// reports. `hosted_turns` sends WK-006's turns ([`HostedTurns`]); without it
/// WK-006 is refused.
///
/// # Errors
///
/// [`Error::Usage`] before anything starts when the plan cannot be run, and
/// [`Error::Tool`] when the tool fails or `stop` completes: no report then,
/// as what was measured is not the run that was asked for.
pub async fn run(
    plan: &Plan,
    hosted_turns: Option<Arc<dyn HostedTurns>>,
    stop: impl Future<Output = ()> + Send,
) -> Result<Report, Error> {
    let specs = prepare(plan, hosted_turns)?;
    let instances = specs.len();
    let meters: Vec<Arc<Meter>> = (0..instances).map(|_| Meter::new()).collect();

    let (settled_tx, mut settled_rx) = mpsc::unbounded_channel();
    let (go_tx, go) = watch::channel(false);
    let (over_tx, over) = watch::channel(false);
    let (abort_tx, abort) = watch::channel(false);
    let (done_tx, mut done_rx) = mpsc::unbounded_channel();
    let control = Control {
        starting: Arc::new(Semaphore::new(STARTING_AT_ONCE)),
        settled: settled_tx,
        done: done_tx,
        go,
        over,
        abort,
    };
    let started_at = now();
    let mut tasks: Vec<_> = specs
        .into_iter()
        .zip(&meters)
        .map(|(spec, meter)| tokio::spawn(drive(spec, control.clone(), Arc::clone(meter))))
        .collect();
    drop(control);
    let mut stop = std::pin::pin!(stop);

    // Every instance connects (or is refused, or fails) before the hold begins.
    let mut settled = 0;
    let mut connected = 0;
    let mut interrupted = false;
    while settled < instances && !interrupted {
        tokio::select! {
            Some(is_connected) = settled_rx.recv() => {
                settled += 1;
                connected += usize::from(is_connected);
            }
            () = &mut stop => interrupted = true,
        }
    }
    if !interrupted {
        meter::sample_all(&meters);
        let _ = go_tx.send(true);
        let sampling = {
            let meters = meters.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(meter::EVERY).await;
                    meter::sample_all(&meters);
                }
            })
        };
        // With a turn limit the hold ends as soon as every connected
        // instance has run its turns: an event, not a length of time.
        let all_done = async {
            if plan.turns_per_instance.is_none() {
                return std::future::pending().await;
            }
            let mut done = 0;
            while done < connected {
                if done_rx.recv().await.is_none() {
                    return std::future::pending().await;
                }
                done += 1;
            }
        };
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(plan.seconds)) => {}
            () = all_done => {}
            () = &mut stop => interrupted = true,
        }
        sampling.abort();
        meter::sample_all(&meters);
        let _ = over_tx.send(true);
    }
    if interrupted {
        let _ = abort_tx.send(true);
    }

    let mut results: Vec<InstanceResult> = Vec::with_capacity(instances);
    let mut failure = None;
    for task in &mut tasks {
        let joined = tokio::select! {
            joined = &mut *task => joined,
            () = &mut stop, if !interrupted => {
                interrupted = true;
                let _ = abort_tx.send(true);
                task.await
            }
        };
        match joined {
            Ok(result) => results.push(result),
            Err(e) => {
                failure.get_or_insert(format!("an instance's supervisor failed: {e}"));
                let _ = abort_tx.send(true);
            }
        }
    }
    if interrupted {
        return Err(Error::Tool(
            "interrupted: every process it started was stopped and no result was written".into(),
        ));
    }
    if let Some(failure) = failure {
        return Err(Error::Tool(failure));
    }
    let totals = Totals::of(&results);
    Ok(Report {
        schema: 1,
        tool: "sven-capacity-clients",
        profile: plan.profile.id().to_string(),
        operation: plan.profile.operation().to_string(),
        server: plan.server.clone(),
        instances,
        seconds: plan.seconds,
        arrival_rate_per_minute: plan.pacing.per_minute(),
        turns_per_instance: plan.turns_per_instance,
        started_at,
        ended_at: now(),
        instance_results: results,
        totals,
    })
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Checks `plan` and makes the specs of its instances; nothing is started.
fn prepare(plan: &Plan, hosted_turns: Option<Arc<dyn HostedTurns>>) -> Result<Vec<Spec>, Error> {
    let usage = |message: String| Error::Usage(message);
    if plan.instances == 0 || plan.seconds == 0 {
        return Err(usage(
            "a run needs at least one instance and one second".into(),
        ));
    }
    crate::guard::check_server(&plan.server).map_err(usage)?;
    let kind = plan.profile.login_kind();
    let logins =
        crate::logins::select(&plan.logins, plan.instances, kind, &plan.server).map_err(usage)?;
    if !plan.sven.is_file() {
        return Err(usage(format!(
            "the sven to run, {}, is not a file",
            plan.sven.display()
        )));
    }
    if plan.turns_per_instance == Some(0) {
        return Err(usage("a turn limit is at least one turn".into()));
    }
    let runs_turns = matches!(plan.profile, Profile::Wk004 | Profile::Wk006);
    if !runs_turns && (plan.turns_per_instance.is_some() || plan.pacing != Pacing::Closed) {
        return Err(usage(format!(
            "{} runs no turns: an arrival rate or a turn limit is for WK-004 and WK-006",
            plan.profile.id()
        )));
    }
    let source = match plan.profile {
        Profile::Wk003 | Profile::Wk005 => Source::None,
        Profile::Wk004 => {
            let dir = plan
                .task
                .as_deref()
                .ok_or_else(|| usage("WK-004 runs a bench task: name it with --task".into()))?;
            let task = Task::load(dir).map_err(usage)?;
            Source::Local(Arc::new(LocalTurns {
                sven: plan.sven.clone(),
                task,
            }))
        }
        Profile::Wk006 => {
            Source::Hosted(hosted_turns.ok_or_else(|| usage(HOSTED_TURNS_REFUSED.into()))?)
        }
    };
    if std::fs::read_dir(&plan.work_dir).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(usage(format!(
            "the work directory {} is not empty: a run starts in a directory of its own",
            plan.work_dir.display()
        )));
    }
    let work_dir = std::path::absolute(&plan.work_dir).map_err(|e| {
        Error::Tool(format!(
            "the work directory {}: {e}",
            plan.work_dir.display()
        ))
    })?;
    std::fs::create_dir_all(&work_dir)
        .map_err(|e| Error::Tool(format!("{}: {e}", work_dir.display())))?;
    let specs = logins
        .into_iter()
        .enumerate()
        .map(|(n, login)| Spec {
            id: format!("i-{n}"),
            login,
            kind,
            sven: plan.sven.clone(),
            dir: work_dir.join(format!("i-{n}")),
            connect_timeout: plan.connect_timeout,
            turns: source.clone(),
            pacing: match plan.pacing {
                Pacing::Closed => InstancePacing::Closed,
                Pacing::Open { per_minute } => {
                    InstancePacing::Open(Schedule::of_instance(per_minute, plan.instances, n))
                }
            },
            turn_limit: plan.turns_per_instance,
        })
        .collect();
    Ok(specs)
}
