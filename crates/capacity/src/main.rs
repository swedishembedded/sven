// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! `sven-capacity-clients`: launches N sven instances of a capacity profile
//! against a remote-control server, holds them, and writes the result as JSON.
//! Exit status: 0 the result was written (whatever the instances did), 1 the
//! tool failed outside the workload (or was interrupted), 2 the run was
//! refused before anything started.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use std::sync::Arc;

use sven_capacity::{
    run, write_atomic, ChatTurns, Error, HostedTurns, IrisMcp, Pacing, Plan, Profile, Task,
};

/// Launch N sven instances of a capacity profile and hold them.
#[derive(Parser)]
#[command(name = "sven-capacity-clients", version)]
struct Args {
    /// WK-003, WK-004, WK-005, WK-007, WK-008, WK-009 or WK-010.
    #[arg(long, value_parser = Profile::parse)]
    profile: Profile,
    /// How many instances to launch.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=100_000))]
    instances: u64,
    /// How long to hold them, from the moment all are connected (the most,
    /// with --turns).
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    seconds: u64,
    /// Open loop (profiles with turns): start turns at this many a minute across
    /// the run, on schedule whatever their latency. Closed loop without it.
    #[arg(long)]
    rate_per_minute: Option<f64>,
    /// Profiles with turns: each instance runs this many turns; the hold ends once
    /// every connected instance has run them, or after --seconds.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=1_000_000))]
    turns: Option<u64>,
    /// The remote-control server to load. Never one of the company's.
    /// Needed by WK-003, WK-004 and WK-005; WK-007 .. WK-010 run headless.
    #[arg(long)]
    server: Option<String>,
    /// A directory with one sign-in YAML file per instance (with --server).
    #[arg(long)]
    logins: Option<PathBuf>,
    /// Where the JSON result is written.
    #[arg(long)]
    out: PathBuf,
    /// The bench task WK-003 runs and whose instruction WK-005 sends
    /// (tasks/smoke/hello-world), or the capacity fixture WK-007 .. WK-010
    /// run (capacity/fixtures/<name> of the bench repository).
    #[arg(long)]
    task: Option<PathBuf>,
    /// WK-008: the MCP endpoint of the isolated iris its turns consult.
    #[arg(long, requires = "iris_key_file")]
    iris_mcp: Option<String>,
    /// WK-008: a file holding one API key of the iris' seeded dataset.
    #[arg(long, requires = "iris_mcp")]
    iris_key_file: Option<PathBuf>,
    /// WK-005 against a live server: one JSON file per instance, named as its
    /// sign-in, saying how its person sends a message through the server's
    /// chat interface (docs/reference/telemetry.md, Capacity verification).
    #[arg(long)]
    conversations: Option<PathBuf>,
    /// The sven to run; the one beside this program by default.
    #[arg(long)]
    sven: Option<PathBuf>,
    /// Where the instances live and leave their turns' artifacts; `<out>.work`
    /// by default. Must be empty or absent.
    #[arg(long)]
    work_dir: Option<PathBuf>,
    /// How long a host may take to connect.
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..))]
    connect_timeout_seconds: u64,
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    let sven = args.sven.unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("sven")))
            .unwrap_or_else(|| PathBuf::from("sven"))
    });
    let work_dir = args.work_dir.unwrap_or_else(|| {
        let mut name = args.out.as_os_str().to_os_string();
        name.push(".work");
        PathBuf::from(name)
    });
    let pacing = match args.rate_per_minute.map(Pacing::open) {
        None => Pacing::Closed,
        Some(Ok(pacing)) => pacing,
        Some(Err(e)) => return fail(&e, 2),
    };
    let plan = Plan {
        profile: args.profile,
        instances: usize::try_from(args.instances).unwrap_or(usize::MAX),
        seconds: args.seconds,
        pacing,
        turns_per_instance: args.turns.map(|n| usize::try_from(n).unwrap_or(usize::MAX)),
        server: args.server,
        logins: args.logins,
        task: args.task,
        iris: args
            .iris_mcp
            .zip(args.iris_key_file)
            .map(|(url, key_file)| IrisMcp { url, key_file }),
        sven,
        work_dir,
        connect_timeout: Duration::from_secs(args.connect_timeout_seconds),
    };
    // Hosted turns go through the server's chat interface, when the run is
    // told how each instance's person reaches it.
    let hosted_turns: Option<Arc<dyn HostedTurns>> = match (&args.conversations, plan.profile) {
        (None, _) => None,
        (Some(dir), Profile::Wk005) => {
            let (Some(server), Some(task)) = (plan.server.as_deref(), plan.task.as_deref()) else {
                return fail(
                    "WK-005 sends a bench task's instruction to a server: name them with --server and --task",
                    2,
                );
            };
            let prompt = match Task::load(task) {
                Ok(task) => task.prompt,
                Err(e) => return fail(&e, 2),
            };
            match ChatTurns::load(dir, server, prompt, plan.work_dir.join("answers")) {
                Ok(turns) => Some(Arc::new(turns)),
                Err(e) => return fail(&e, 2),
            }
        }
        (Some(_), profile) => {
            return fail(
                &format!("--conversations is for WK-005, not {}", profile.id()),
                2,
            )
        }
    };
    match run(&plan, hosted_turns, interrupted()).await {
        Ok(report) => match write_atomic(&args.out, &report) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&format!("writing {}: {e}", args.out.display()), 1),
        },
        Err(Error::Usage(message)) => fail(&message, 2),
        Err(Error::Tool(message)) => fail(&message, 1),
    }
}

fn fail(message: &str, code: u8) -> ExitCode {
    eprintln!("sven-capacity-clients: {message}");
    ExitCode::from(code)
}

/// Completes when the tool is interrupted (SIGINT or SIGTERM).
async fn interrupted() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut term), Ok(mut int)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
