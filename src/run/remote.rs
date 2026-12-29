// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven rc`: this machine's sessions, run for the remote-control server
//! `sven auth login` signed in to.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use sven_bootstrap::Config;

pub(super) fn signed_in() -> anyhow::Result<sven_remote::RemoteLogin> {
    sven_remote::login::load()?.ok_or_else(not_signed_in)
}

fn not_signed_in() -> anyhow::Error {
    anyhow::anyhow!(
        "not signed in to a remote-control server; run `sven auth login --server URL` first"
    )
}

/// `sven rc show`: prints the conversation's finished messages, and with
/// `follow` keeps syncing and printing until Ctrl-C.
pub(crate) async fn show_remote_conversation(
    conversation: uuid::Uuid,
    follow: bool,
) -> anyhow::Result<()> {
    use sven_remote::transcript::{Reader, FOLLOW_INTERVAL};

    let login = signed_in()?;
    let client = sven_remote::RemoteClient::new(&login.control_url, &login.token)?;
    let mut reader = Reader::new(conversation);
    // One listener for the whole run: a Ctrl-C that arrives while a sync is
    // in flight is otherwise caught by the handler and seen by no one.
    let interrupted = tokio::signal::ctrl_c();
    tokio::pin!(interrupted);
    loop {
        let lines = tokio::select! {
            lines = reader.read(&client) => lines?,
            _ = &mut interrupted => return Ok(()),
        };
        for line in lines {
            println!("{line}");
        }
        if !follow {
            return Ok(());
        }
        tokio::select! {
            () = tokio::time::sleep(FOLLOW_INTERVAL) => {}
            _ = &mut interrupted => return Ok(()),
        }
    }
}

/// `sven rc attach`: prints the conversation as it changes and sends each
/// line typed as its next message, until Ctrl-C or end of input.
pub(crate) async fn attach_remote_conversation(conversation: uuid::Uuid) -> anyhow::Result<()> {
    use sven_remote::transcript::{Reader, FOLLOW_INTERVAL};
    use tokio::io::AsyncBufReadExt as _;

    let login = signed_in()?;
    let client = sven_remote::RemoteClient::new(&login.control_url, &login.token)?;
    let mut reader = Reader::new(conversation);
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut poll = tokio::time::interval(FOLLOW_INTERVAL);
    println!("attached; type a message and press Enter, Ctrl-C to detach");
    // One listener for the whole run (see `show_remote_conversation`).
    let interrupted = tokio::signal::ctrl_c();
    tokio::pin!(interrupted);
    loop {
        tokio::select! {
            _ = poll.tick() => {
                for line in reader.read(&client).await? {
                    println!("{line}");
                }
            }
            line = lines.next_line() => {
                let Some(text) = line? else { return Ok(()) };
                if text.trim().is_empty() {
                    continue;
                }
                match client
                    .send_to_conversation(conversation, &text, &[], uuid::Uuid::new_v4())
                    .await
                {
                    Ok(_) => {}
                    Err(e) if e.downcast_ref::<sven_remote::Busy>().is_some() => {
                        println!("({e}; send it when the answer is done)");
                    }
                    Err(e) if e.downcast_ref::<sven_remote::Disconnected>().is_some() => {
                        println!("({e})");
                    }
                    Err(e) => return Err(e),
                }
            }
            _ = &mut interrupted => return Ok(()),
        }
    }
}

/// Conversation `conversation` of the signed-in server as the terminal
/// opens it (`sven rc attach --tui`, TUI-26): its title from the person's
/// conversations, or its id when it is not among the first of them.
#[cfg(feature = "tui")]
pub(crate) async fn server_conversation(
    conversation: uuid::Uuid,
) -> anyhow::Result<sven_tui::ServiceConversation> {
    let login = signed_in()?;
    let client = sven_remote::RemoteClient::new(&login.control_url, &login.token)?;
    let listed = client.person_conversations(None).await.ok();
    let found = listed.and_then(|page| {
        page.conversations
            .into_iter()
            .find(|c| c.id == conversation)
    });
    Ok(sven_tui::ServiceConversation {
        id: conversation.to_string(),
        title: found
            .as_ref()
            .map_or_else(|| conversation.to_string(), |c| c.title.clone()),
        updated_at: found
            .and_then(|c| chrono::DateTime::parse_from_rfc3339(&c.updated_at).ok())
            .map_or_else(chrono::Utc::now, |t| t.with_timezone(&chrono::Utc)),
        archived: false,
    })
}

/// The agent the terminal talks to for a conversation of the server: the
/// conversation as the server keeps it (`sven_remote::attach`).
#[cfg(feature = "tui")]
pub(crate) fn attached_agent(conversation: uuid::Uuid) -> anyhow::Result<sven_tui::AgentTask> {
    let login = signed_in()?;
    let client = sven_remote::RemoteClient::new(&login.control_url, &login.token)?;
    Ok(Box::new(move |requests, events, questions| {
        Box::pin(sven_remote::attach::remote_agent_task(
            client,
            conversation,
            requests,
            events,
            questions,
        ))
    }))
}

/// Passes a host's end through, after a line for a program that supervises
/// hosts (a capacity test) when the server refused to admit it:
/// `[sven:refused] <status>: <the server's reason>` on standard error.
pub(crate) fn announce_refusal(result: anyhow::Result<()>) -> anyhow::Result<()> {
    if let Err(error) = &result {
        if let Some(refusal) = sven_remote::admission_refusal(error) {
            eprintln!("[sven:refused] {}: {}", refusal.status, refusal.reason);
        }
    }
    result
}

/// A hosted host, confined and ready to run: what it read before the
/// confinement, and where it runs.
pub(crate) struct HostedStart {
    config: Config,
    login: sven_remote::login::RemoteLogin,
    place: HostedPlace,
}

/// Where a hosted host runs.
enum HostedPlace {
    /// Confined by the kernel to its own directory (`--sandbox DIR`).
    Sandbox(PathBuf),
    /// Inside a sandbox container (`--container`), reaching out only through
    /// the server's egress socket, when one is given.
    Container {
        egress: Option<PathBuf>,
        state: PathBuf,
    },
}

/// The most a hosted host reads of its sign-in.
const MAX_HOSTED_LOGIN: u64 = 64 * 1024;

/// A `sven rc` that runs a host, prepared before any thread starts.
pub(crate) enum RcStart {
    Hosted(HostedStart),
    Folder(super::remote_folder::FolderStart),
}

/// For `sven rc` that runs a host: reads what it needs and confines it
/// ([`confine_hosted`], `remote_folder::prepare`). `load_config` reads the
/// configuration of a host on a person's computer. Must run before any
/// thread is started. None for every other command.
///
/// # Errors
///
/// What it must read cannot be read, or the host cannot be confined.
pub(crate) fn prepare(
    cli: &crate::cli::Cli,
    load_config: impl FnOnce() -> anyhow::Result<Config>,
) -> anyhow::Result<Option<RcStart>> {
    let Some(crate::cli::Commands::Rc(args)) = &cli.command else {
        return Ok(None);
    };
    if args.hosted {
        return confine_hosted(cli, args).map(|start| Some(RcStart::Hosted(start)));
    }
    if args.action.is_some() {
        return Ok(None);
    }
    super::remote_folder::prepare(args, front(args), load_config()?)
        .map(|start| Some(RcStart::Folder(start)))
}

/// For `sven rc --hosted`: reads the configuration and the sign-in, then
/// either confines this process to `--sandbox DIR` (`sven_remote::sandbox`)
/// or, in a sandbox container (`--container`), points it and everything it
/// runs at the egress proxy. Must run before any thread is started.
fn confine_hosted(cli: &crate::cli::Cli, args: &crate::cli::RcArgs) -> anyhow::Result<HostedStart> {
    // Only the file `--config` names: the host's home and working directory
    // are where a tenant's own files are, so no layer is looked for there.
    let mut config = sven_frontend::Settings::load_explicit(cli.config.as_deref())?.runtime;
    // The server that starts it writes the sign-in to its standard input,
    // so the key is never in a file anything it runs could read.
    let mut login = String::new();
    std::io::Read::read_to_string(
        &mut std::io::Read::take(std::io::stdin(), MAX_HOSTED_LOGIN),
        &mut login,
    )
    .context("reading the sign-in from standard input")?;
    let login = sven_remote::login::parse(&login, "the sign-in on standard input")?;
    let place = match (&args.sandbox, args.container) {
        (Some(sandbox), false) => {
            let sandbox = sandbox
                .canonicalize()
                .with_context(|| format!("the sandbox {}", sandbox.display()))?;
            sven_remote::restrict_to_hosted(&mut config);
            sven_remote::sandbox::confine(&sandbox, &login.server_ports()?)?;
            HostedPlace::Sandbox(sandbox)
        }
        (None, true) => {
            sven_remote::container::restrict_to_container(&mut config);
            if args.egress_socket.is_some() {
                let proxy = sven_remote::container::proxy_url();
                for name in [
                    "HTTP_PROXY",
                    "HTTPS_PROXY",
                    "http_proxy",
                    "https_proxy",
                    "ALL_PROXY",
                ] {
                    // SAFETY: no other thread exists yet (this runs before
                    // the runtime starts), so nothing reads the environment
                    // while it changes.
                    unsafe { std::env::set_var(name, &proxy) };
                }
                for name in ["NO_PROXY", "no_proxy"] {
                    // SAFETY: as above.
                    unsafe { std::env::remove_var(name) };
                }
            }
            let state = args
                .state
                .clone()
                .context("a hosted container host needs --state, where it keeps its sessions")?;
            HostedPlace::Container {
                egress: args.egress_socket.clone(),
                state,
            }
        }
        _ => anyhow::bail!("a hosted host runs either in --sandbox DIR or in a --container"),
    };
    Ok(HostedStart {
        config,
        login,
        place,
    })
}

/// Runs a hosted host prepared by [`confine_hosted`].
pub(crate) async fn run_hosted_host(start: HostedStart) -> anyhow::Result<()> {
    let HostedStart {
        config,
        login,
        place,
    } = start;
    // A sandbox serves every conversation of its person; a container one.
    let shared_workdir = matches!(place, HostedPlace::Sandbox(_));
    let (working_dir, kept) = match place {
        HostedPlace::Sandbox(sandbox) => (sandbox.join("work"), sandbox.join("sessions")),
        HostedPlace::Container { egress, state } => {
            if let Some(socket) = egress {
                let listener = tokio::net::TcpListener::bind((
                    "127.0.0.1",
                    sven_remote::container::EGRESS_PORT,
                ))
                .await
                .context("listening for the egress relay")?;
                tokio::spawn(async move {
                    if let Err(e) = sven_remote::container::relay(listener, &socket).await {
                        tracing::error!("the egress relay stopped: {e:#}");
                    }
                });
            }
            (
                PathBuf::from(sven_remote::container::WORKSPACE),
                state.join("sessions"),
            )
        }
    };
    std::fs::create_dir_all(&working_dir).with_context(|| format!("{}", working_dir.display()))?;
    sven_remote::run_host(sven_remote::HostOptions {
        config: Arc::new(config),
        working_dir,
        login,
        sessions: sven_remote::SessionStore::new(kept),
        hosted: true,
        wide_access: false,
        shared_workdir,
        share_reach: sven_remote::ShareReach::WorkingDirectory,
        // A hosted host's sessions get only what never reaches past its
        // sandbox or container: no shell and no loopback relay for the web.
        terminal: false,
        preview: false,
        // The runner of a server's own hosts reports their usage.
        report_usage: false,
        client: sven_control::presence::ClientKind::of(
            sven_control::presence::Surface::RemoteHost {
                hosted: true,
                provisioned: true,
            },
        ),
        link: None,
    })
    .await
}

/// Whether a folder host reports its machine's load to the server: a person's
/// own computer does, a container the server provisioned (`--login-file`) is
/// measured by its runner.
fn reports_usage(args: &crate::cli::RcArgs) -> bool {
    args.login_file.is_none()
}

/// Runs the host of a folder on a person's computer, prepared by
/// `remote_folder::prepare`.
pub(crate) async fn run_remote_host(
    args: &crate::cli::RcArgs,
    start: super::remote_folder::FolderStart,
) -> anyhow::Result<()> {
    use super::remote_folder::FolderLogin;
    let front = front(args);
    let login_file = args.login_file.as_deref();
    if front != Front::None {
        // Standard output carries the protocol from here on.
        sven_remote::console::use_stderr();
    }
    if let Some(confinement) = start.confinement {
        let line = super::remote_folder::confinement_line(&start.working_dir, confinement);
        if confinement == sven_remote::sandbox::folder::FolderConfinement::Unconfined {
            tracing::warn!("{line}");
        }
        sven_remote::console::say_line(&line);
    }
    let login = match start.login {
        FolderLogin::StartCredential(file) => {
            Some(sven_remote::start::exchange_start_credential(&file).await?)
        }
        FolderLogin::Saved(login) => login,
    };
    let sessions = sven_remote::sessions::default_dir()
        .ok_or_else(|| anyhow::anyhow!("no data directory for this user to keep sessions in"))?;
    let plan = HostPlan {
        config: Arc::new(start.config),
        working_dir: start.working_dir,
        sessions,
        wide_access: args.wide_access,
        terminal: args.offers_terminals(),
        preview: args.preview,
        confinement: start.confinement,
        // A container the server provisioned (`--login-file`) holds open
        // tooling and the person's work only: any of its files may be shared.
        share_reach: login_file.map_or(
            sven_remote::ShareReach::WorkingDirectory,
            sven_remote::ShareReach::provisioned,
        ),
        report_usage: reports_usage(args),
        client: sven_control::presence::ClientKind::of(
            sven_control::presence::Surface::RemoteHost {
                hosted: false,
                provisioned: login_file.is_some(),
            },
        ),
    };
    match front {
        Front::None => {
            let login = login.ok_or_else(not_signed_in)?;
            sven_remote::run_host(plan.options(login, None)).await
        }
        // The host outlives the editor that asks for it: started once,
        // shared by every client of the folder.
        #[cfg(unix)]
        Front::Acp if login_file.is_none() => {
            super::remote_local::relay(&plan.working_dir, daemon_args(&plan.working_dir)).await
        }
        #[cfg(unix)]
        Front::ServeLocal => super::remote_local::serve(plan, login).await,
        #[cfg(unix)]
        Front::Endpoint => {
            println!(
                "{}",
                super::remote_local::endpoint(&plan.working_dir)?.display()
            );
            Ok(())
        }
        #[cfg(not(unix))]
        Front::ServeLocal | Front::Endpoint => {
            anyhow::bail!("a shared host needs a local socket (Unix)")
        }
        Front::Acp => supervised_over_acp(plan, login, login_file.is_none()).await,
    }
}

/// What `args` serves besides its server.
pub(crate) fn front(args: &crate::cli::RcArgs) -> Front {
    if args.endpoint {
        Front::Endpoint
    } else if args.serve_local {
        Front::ServeLocal
    } else if args.acp {
        Front::Acp
    } else {
        Front::None
    }
}

/// What `sven rc` serves besides its server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Front {
    None,
    /// ACP on standard input and output, for the program that started it.
    Acp,
    /// ACP on the folder's local socket, for every client (`--serve-local`).
    ServeLocal,
    /// Only the path of that socket, printed (`--endpoint`).
    Endpoint,
}

/// This process's arguments with `--acp` turned into `--serve-local` and
/// the working directory named: how the folder's host is started.
#[cfg(unix)]
fn daemon_args(working_dir: &std::path::Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = std::env::args_os()
        .skip(1)
        .map(|a| {
            if a == "--acp" {
                "--serve-local".into()
            } else {
                a
            }
        })
        .collect();
    if !args.iter().any(|a| a == "--working-dir") {
        args.push("--working-dir".into());
        args.push(working_dir.into());
    }
    args
}

/// What a host of this process runs with, whichever sign-in it gets.
#[derive(Clone)]
pub(crate) struct HostPlan {
    config: Arc<Config>,
    pub(crate) working_dir: PathBuf,
    sessions: PathBuf,
    wide_access: bool,
    terminal: bool,
    preview: bool,
    /// How its sessions run (ADR 0008); `None` where it runs none.
    #[cfg_attr(not(unix), allow(dead_code))] // read by `remote_local.rs`, on Unix alone
    pub(crate) confinement: Option<sven_remote::sandbox::folder::FolderConfinement>,
    share_reach: sven_remote::ShareReach,
    /// The host reports its machine's load: a person's own computer does, a
    /// container the server provisioned (`--login-file`) is measured by its
    /// runner.
    report_usage: bool,
    /// A person's computer, or an environment the server provisioned.
    client: sven_control::presence::ClientKind,
}

impl HostPlan {
    /// Whether the kernel holds this host to its folder: its sign-in file,
    /// outside the folder, is then out of its reach.
    #[cfg(unix)]
    pub(crate) fn confined(&self) -> bool {
        self.confinement == Some(sven_remote::sandbox::folder::FolderConfinement::Confined)
    }

    fn options(
        &self,
        login: sven_remote::RemoteLogin,
        link: Option<tokio::sync::oneshot::Sender<sven_remote::HostLink>>,
    ) -> sven_remote::HostOptions {
        sven_remote::HostOptions {
            config: Arc::clone(&self.config),
            working_dir: self.working_dir.clone(),
            login,
            sessions: sven_remote::SessionStore::new(&self.sessions),
            hosted: false,
            wide_access: self.wide_access,
            shared_workdir: false,
            share_reach: self.share_reach.clone(),
            terminal: self.terminal,
            preview: self.preview,
            report_usage: self.report_usage,
            client: self.client,
            link,
        }
    }
}

/// A host started for the ACP front: its link, and its end.
pub(crate) type Started = (
    sven_remote::HostLink,
    tokio::sync::oneshot::Receiver<anyhow::Result<()>>,
);

/// Starts a host with `login` and waits until it is attached.
pub(crate) async fn start_host(
    plan: HostPlan,
    login: sven_remote::RemoteLogin,
) -> anyhow::Result<Started> {
    let (hand, link) = tokio::sync::oneshot::channel();
    let (ended_tx, mut ended) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _ = ended_tx.send(sven_remote::run_host(plan.options(login, Some(hand))).await);
    });
    tokio::select! {
        link = link => Ok((link?, ended)),
        result = &mut ended => Err(result
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the host stopped")))
            .err()
            .unwrap_or_else(|| anyhow::anyhow!("the host stopped before it was ready"))),
    }
}

/// Serves the ACP front on standard input and output: with a host at once
/// when signed in, otherwise one the client's `authenticate` signs in and
/// starts (`can_sign_in`: not for a host given a start credential). The
/// front's end stops the host.
async fn supervised_over_acp(
    plan: HostPlan,
    login: Option<sven_remote::RemoteLogin>,
    can_sign_in: bool,
) -> anyhow::Result<()> {
    let started: std::rc::Rc<std::cell::RefCell<Vec<Started>>> = std::rc::Rc::default();
    let link = match login {
        Some(login) => {
            let host = start_host(plan.clone(), login).await?;
            let link = host.0.clone();
            started.borrow_mut().push(host);
            Some(link)
        }
        None if can_sign_in => None,
        None => return Err(not_signed_in()),
    };
    let sign_in = can_sign_in.then(|| {
        let kept = std::rc::Rc::clone(&started);
        sven_acp::front::SignIn {
            default_server: crate::cli::DEFAULT_SERVER.to_string(),
            machine_name: sven_remote::login::machine_name(),
            store: sven_acp::front::SignIn::saved(),
            running: None,
            progress: None,
            stop: None,
            start: Box::new(move |login| {
                let plan = plan.clone();
                let kept = std::rc::Rc::clone(&kept);
                Box::pin(async move {
                    let host = start_host(plan, login).await?;
                    let link = host.0.clone();
                    kept.borrow_mut().push(host);
                    Ok(link)
                })
            }),
        }
    });
    // The front and the hosts it starts share this thread (ACP is not
    // `Send`); the hosts themselves run on the runtime.
    let local = tokio::task::LocalSet::new();
    let result = local
        .run_until(sven_acp::front::serve_host_front_stdio(link, sign_in))
        .await;
    let hosts = std::mem::take(&mut *started.borrow_mut());
    for (link, ended) in hosts {
        link.stop();
        // Each host says goodbye to its server before the process ends.
        if let Ok(Err(e)) = ended.await {
            tracing::warn!("the host stopped with: {e:#}");
        }
    }
    result
}

#[cfg(all(test, feature = "network"))]
mod tests {
    use clap::Parser as _;

    use crate::cli::{Cli, Commands};

    fn reports(args: &[&str]) -> bool {
        let cli = Cli::try_parse_from(std::iter::once("sven").chain(args.iter().copied()))
            .expect("the arguments parse");
        let Some(Commands::Rc(rc)) = cli.command else {
            panic!("{args:?} is not `rc`");
        };
        super::reports_usage(&rc)
    }

    #[test]
    fn a_host_on_a_persons_computer_reports_its_load_and_a_provisioned_container_does_not() {
        assert!(reports(&["rc"]));
        assert!(!reports(&["rc", "--login-file", "/run/login.yaml"]));
    }
}
