// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that keep working
// while the tools that started them come and go, for its clients. If your
// team needs expertise in agent hosting then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The host of a folder that outlives what started it (Unix).
//!
//! `sven rc --acp` does not run the host itself: it connects to the one
//! running for the folder on this machine, through a local socket only this
//! user can reach, and relays its standard input and output to it. When
//! there is none it starts one (`sven rc --serve-local`), detached, and then
//! connects. That host serves any number of clients at once (two editor
//! windows, a terminal). Started this way it belongs to the session that
//! started it, as everything a sven starts does (`sven_tools_exec::lineage`),
//! and ends with it. An editor that wants the folder's host to outlive its
//! own processes (VS Code ends an extension host with every process under
//! it) starts `sven rc --serve-local` itself, as a session of its own, before
//! it connects; a window that reloads then joins the same host again, an
//! answer in flight included. A host ends by itself once no client has
//! been connected for a while and nothing is answering, a client stops it
//! (`sven/host/stop`), it is told to (SIGTERM, SIGHUP, SIGINT), or its server
//! lets it go; it lets its server know as it goes, so the next host for the
//! folder attaches at once. One never signed in ends a few seconds after its
//! last client goes, or at once when a client stops it: a confined host
//! cannot read a sign-in saved after it started, so the client that made one
//! stops it and the next start reads it.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context as _;
use sha2::{Digest as _, Sha256};
use sven_acp::front::HostProgress;
use tokio::net::{UnixListener, UnixStream};

use super::remote::{start_host, HostPlan, Started};

/// How long a host that never signed in outlives its last client: a moment,
/// for a client that reconnects at once (a reloading window).
const IDLE_UNSIGNED: Duration = Duration::from_secs(5);
/// How long a running host outlives its last client when nothing is being
/// answered: long enough for a window that reloads, or an editor that
/// restarts its extensions, to come back to it.
const LAST_CLIENT_GRACE: Duration = Duration::from_secs(30);
/// How long `sven rc --acp` waits for the host it started to listen.
const STARTUP: Duration = Duration::from_secs(30);
/// How long a host that ends without running stays (it did not start, or a
/// client stopped it before it signed in), so its clients hear why.
const FAILED_LINGER: Duration = Duration::from_secs(2);

/// Where the hosts' socket directory is: the temporary directory as this
/// process first asks for it. A confined host gives itself a private
/// temporary directory once it has found its socket, and must go on serving
/// where its clients look.
fn hosts_dir() -> &'static Path {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(sven_roots::temp_dir)
}

/// The socket of the host of `folder`: in a directory only this user may
/// enter, named by the folder's path, so every client of one folder finds
/// the same host and no other user finds it at all.
pub(crate) fn endpoint(folder: &Path) -> anyhow::Result<PathBuf> {
    // SAFETY: getuid cannot fail and touches no memory.
    let uid = unsafe { libc::getuid() };
    let dir = hosts_dir().join(format!("sven-hosts-{uid}"));
    match std::fs::create_dir(&dir) {
        Ok(()) => std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| dir.display().to_string()),
    }
    // Someone else's directory, or one others may enter, is not ours to use.
    let meta = std::fs::symlink_metadata(&dir)?;
    use std::os::unix::fs::MetadataExt as _;
    anyhow::ensure!(
        meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0,
        "{} is not a private directory of this user",
        dir.display()
    );
    let digest = Sha256::digest(folder.as_os_str().as_encoded_bytes());
    let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    let socket = dir.join(format!("{name}.sock"));
    // Unix sockets have short paths (104 bytes on macOS).
    anyhow::ensure!(
        socket.as_os_str().len() < 100,
        "the socket path {} is too long for a local socket",
        socket.display()
    );
    Ok(socket)
}

/// `sven rc --acp`: relays standard input and output to the folder's host,
/// starting it when there is none.
pub(crate) async fn relay(
    folder: &Path,
    daemon_args: Vec<std::ffi::OsString>,
) -> anyhow::Result<()> {
    let socket = endpoint(folder)?;
    let stream = match UnixStream::connect(&socket).await {
        Ok(stream) => stream,
        Err(_) => {
            start_daemon(&socket, folder, daemon_args)?;
            wait_for(&socket).await?
        }
    };
    let (mut from_host, mut to_host) = stream.into_split();
    // This relay is one editor's connection: the person at it is present,
    // told with the computer's sign-in (one made later in the editor counts
    // from the editor's next start).
    let presence = sven_remote::presence::start_signed_in(sven_control::presence::ClientKind::of(
        sven_control::presence::Surface::EditorRelay,
    ));
    let mut stdin = sven_remote::presence::ActivityReader::new(
        tokio::io::stdin(),
        presence
            .as_ref()
            .map(sven_remote::presence::Presence::activity),
    );
    let mut stdout = tokio::io::stdout();
    // Either side closing ends the relay; the host keeps running.
    let relayed = tokio::select! {
        result = tokio::io::copy(&mut stdin, &mut to_host) => result.map(drop),
        result = tokio::io::copy(&mut from_host, &mut stdout) => result.map(drop),
    };
    if let Some(presence) = presence {
        presence.end().await;
    }
    Ok(relayed?)
}

/// Starts `sven ... rc --serve-local` detached, in `folder` (the workspace
/// root, whatever directory the starter ran in): its own process group, no
/// terminal, its lines in a log beside the socket. It stays this session's,
/// and ends with it (see the module's notes).
fn start_daemon(socket: &Path, folder: &Path, args: Vec<std::ffi::OsString>) -> anyhow::Result<()> {
    use std::os::unix::process::CommandExt as _;
    let log = socket.with_extension("log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .with_context(|| log.display().to_string())?;
    let exe = std::env::current_exe().context("this program's path")?;
    std::process::Command::new(exe)
        .args(args)
        .current_dir(folder)
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .context("starting the host")?;
    Ok(())
}

async fn wait_for(socket: &Path) -> anyhow::Result<UnixStream> {
    let deadline = tokio::time::Instant::now() + STARTUP;
    loop {
        match UnixStream::connect(socket).await {
            Ok(stream) => return Ok(stream),
            Err(e) if tokio::time::Instant::now() >= deadline => {
                return Err(e).context(format!(
                    "the host did not start; its log is {}",
                    socket.with_extension("log").display()
                ))
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// The host every client of this process shares, once one runs.
type Shared = Arc<Mutex<Option<sven_remote::HostLink>>>;
/// Where a started host's end is handed to the process's main loop.
type Ends = tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Receiver<anyhow::Result<()>>>;

fn running(shared: &Shared) -> Option<sven_remote::HostLink> {
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// The conversations of the host that are answering (running, or waiting
/// for a decision on a call): the host does not end under them.
type Answering = Arc<Mutex<std::collections::HashSet<uuid::Uuid>>>;

/// What the process keeps of its host, shared by its loop and its clients.
#[derive(Clone)]
struct Hosting {
    /// The host, once one runs.
    shared: Shared,
    /// Which of its conversations are answering.
    answering: Answering,
    /// A client's `sven/host/stop` when it has no host to stop: the loop
    /// stops the process.
    stop: tokio::sync::mpsc::UnboundedSender<()>,
}

/// Keeps a started host: its link for the clients, its end for the loop,
/// and which of its conversations are answering.
fn keep(hosting: &Hosting, ends: &Ends, (link, ended): Started) -> sven_remote::HostLink {
    *hosting
        .shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(link.clone());
    let _ = ends.send(ended);
    let mut observed = link.observe();
    let answering = Arc::clone(&hosting.answering);
    tokio::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match observed.recv().await {
                Ok(sven_remote::Observed::Event(sven_control::ControlEvent::SessionState {
                    session_id,
                    state,
                })) => {
                    let mut answering = answering
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    match state {
                        sven_control::SessionState::Running
                        | sven_control::SessionState::AwaitingApproval => {
                            answering.insert(session_id);
                        }
                        _ => {
                            answering.remove(&session_id);
                        }
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            }
        }
    });
    link
}

/// Starts the host for `login` in the background, telling every client how
/// it goes through `progress`. One that does not start ends this process
/// shortly after its clients heard why, so the next client starts afresh.
fn begin(
    plan: &HostPlan,
    login: sven_remote::RemoteLogin,
    hosting: &Hosting,
    ends: &Ends,
    progress: &Arc<tokio::sync::watch::Sender<HostProgress>>,
) {
    progress.send_replace(HostProgress::Starting);
    let (plan, hosting, ends, progress) = (
        plan.clone(),
        hosting.clone(),
        ends.clone(),
        Arc::clone(progress),
    );
    tokio::spawn(async move {
        match start_host(plan, login).await {
            Ok(started) => {
                let link = keep(&hosting, &ends, started);
                progress.send_replace(HostProgress::Started(Box::new(link)));
            }
            Err(e) => {
                tracing::error!("the host did not start: {e:#}");
                let reason = format!("{e:#}");
                progress.send_replace(if e.downcast_ref::<sven_remote::TokenRefused>().is_some() {
                    HostProgress::Refused(reason)
                } else {
                    HostProgress::Failed(reason)
                });
                tokio::time::sleep(FAILED_LINGER).await;
                let (end, ended) = tokio::sync::oneshot::channel();
                let _ = end.send(Err(e));
                let _ = ends.send(ended);
            }
        }
    });
}

/// `sven rc --serve-local`: the host of `plan`'s folder, serving the ACP
/// front to every client that connects to its socket.
pub(crate) async fn serve(
    plan: HostPlan,
    login: Option<sven_remote::RemoteLogin>,
) -> anyhow::Result<()> {
    let socket = endpoint(&plan.working_dir)?;
    // A socket nobody answers on is left over from a host that ended.
    if UnixStream::connect(&socket).await.is_ok() {
        anyhow::bail!("a host already serves {}", plan.working_dir.display());
    }
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).with_context(|| socket.display().to_string())?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;

    // A client's `sven/host/stop` when it has no host to stop, from its thread.
    let (stop, mut stop_requests) = tokio::sync::mpsc::unbounded_channel::<()>();
    let hosting = Hosting {
        shared: Shared::default(),
        answering: Answering::default(),
        stop,
    };
    let (ends, mut ended_hosts) = tokio::sync::mpsc::unbounded_channel();
    // Signed in: the host connects to its server in the background, so a
    // client is answered at once (told it is connecting) and never waits on
    // the server for its hello.
    let (progress, watching) = tokio::sync::watch::channel(HostProgress::Idle);
    let progress = Arc::new(progress);
    if let Some(login) = login {
        begin(&plan, login, &hosting, &ends, &progress);
    }
    let clients = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let runtime = tokio::runtime::Handle::current();
    let mut host_end: Option<tokio::sync::oneshot::Receiver<anyhow::Result<()>>> = None;
    let mut idle_since = tokio::time::Instant::now();
    let mut check = tokio::time::interval(Duration::from_secs(1));
    // Told to stop: the host lets its server know, then this process ends.
    use tokio::signal::unix::{signal, SignalKind};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut stopping = false;
    // Stopped with no host running: the socket is gone, so the next start
    // makes a fresh host, and this process stays only until its clients have
    // heard the answer.
    let mut closed_at: Option<tokio::time::Instant> = None;
    let result = loop {
        tokio::select! {
            _ = terminate.recv() => match running(&hosting.shared) {
                Some(link) => { link.stop(); stopping = true; }
                None => break Ok(()),
            },
            _ = hangup.recv() => match running(&hosting.shared) {
                Some(link) => { link.stop(); stopping = true; }
                None => break Ok(()),
            },
            _ = interrupt.recv() => match running(&hosting.shared) {
                Some(link) => { link.stop(); stopping = true; }
                None => break Ok(()),
            },
            Some(()) = stop_requests.recv() => match running(&hosting.shared) {
                Some(link) => { link.stop(); stopping = true; }
                None => {
                    let _ = std::fs::remove_file(&socket);
                    closed_at.get_or_insert_with(tokio::time::Instant::now);
                }
            },
            accepted = listener.accept(), if closed_at.is_none() => {
                let (stream, _) = accepted?;
                // Not signed in when it started: a sign-in made since
                // (`sven auth login`, here or by an editor) starts the host
                // for this client and every other.
                // A confined host cannot read the saved sign-in: only the
                // client's own sign-in starts it.
                if !plan.confined() && running(&hosting.shared).is_none() && matches!(*watching.borrow(), HostProgress::Idle) {
                    match sven_remote::login::load() {
                        Ok(Some(login)) => begin(&plan, login, &hosting, &ends, &progress),
                        Ok(None) => {}
                        Err(e) => tracing::warn!("the saved sign-in cannot be read: {e:#}"),
                    }
                }
                serve_client(stream, &plan, &hosting, &ends, &clients, &watching, runtime.clone());
            }
            Some(end) = ended_hosts.recv() => host_end = Some(end),
            // The host ended (stopped by a client, or let go by its server):
            // so does this process.
            result = async { host_end.as_mut().expect("guarded").await }, if host_end.is_some() => {
                break result.unwrap_or(Ok(()));
            }
            _ = check.tick() => {
                if let Some(at) = closed_at {
                    if clients.load(std::sync::atomic::Ordering::Acquire) == 0 || at.elapsed() >= FAILED_LINGER {
                        break Ok(());
                    }
                    continue;
                }
                let busy = clients.load(std::sync::atomic::Ordering::Acquire) > 0
                    || matches!(*watching.borrow(), HostProgress::Starting)
                    || !hosting.answering.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty();
                match running(&hosting.shared) {
                    _ if busy => idle_since = tokio::time::Instant::now(),
                    // No client for a while and nothing answering: the host
                    // goes (letting its server know), and so does this process.
                    Some(link) if !stopping && idle_since.elapsed() >= LAST_CLIENT_GRACE => {
                        tracing::info!("no client for {} s and nothing answering: stopping", LAST_CLIENT_GRACE.as_secs());
                        link.stop();
                        stopping = true;
                    }
                    Some(_) => {}
                    None if idle_since.elapsed() >= IDLE_UNSIGNED => break Ok(()),
                    None => {}
                }
            }
        }
    };
    // Closed early, the path may already be the next host's socket.
    if closed_at.is_none() {
        let _ = std::fs::remove_file(&socket);
    }
    result
}

/// Where a confined host keeps a client's sign-in: in memory only, since the
/// sign-in file is outside its folder (ADR 0008). Said once per sign-in.
fn kept_in_memory() -> sven_acp::front::StoreLogin {
    Box::new(|_| {
        sven_remote::console::say_line(
            "Signed in for this host only: it is confined to its folder, so the sign-in is not \
             saved. Run `sven auth login` to keep it for other sven commands.",
        );
        Ok(())
    })
}

/// Serves one client on a thread of its own (an ACP connection is not
/// `Send`); a host it signs in and starts runs on the process's runtime,
/// shared with every other client.
fn serve_client(
    stream: UnixStream,
    plan: &HostPlan,
    hosting: &Hosting,
    ends: &Ends,
    clients: &Arc<std::sync::atomic::AtomicUsize>,
    progress: &tokio::sync::watch::Receiver<HostProgress>,
    runtime: tokio::runtime::Handle,
) {
    let (plan, hosting, ends, clients, progress) = (
        plan.clone(),
        hosting.clone(),
        ends.clone(),
        Arc::clone(clients),
        progress.clone(),
    );
    clients.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    std::thread::spawn(move || {
        let local = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        if let Ok(local) = local {
            let link = running(&hosting.shared);
            let joined = Arc::clone(&hosting.shared);
            let sign_in = sven_acp::front::SignIn {
                default_server: crate::cli::DEFAULT_SERVER.to_string(),
                machine_name: sven_remote::login::machine_name(),
                store: if plan.confined() {
                    kept_in_memory()
                } else {
                    sven_acp::front::SignIn::saved()
                },
                running: Some(Box::new(move || running(&joined))),
                progress: Some(progress),
                stop: Some({
                    let stop = hosting.stop.clone();
                    Box::new(move || {
                        let _ = stop.send(());
                    })
                }),
                start: Box::new(move |login| {
                    let (plan, hosting, ends, runtime) =
                        (plan.clone(), hosting.clone(), ends.clone(), runtime.clone());
                    Box::pin(async move {
                        if let Some(link) = running(&hosting.shared) {
                            return Ok(link);
                        }
                        let host = runtime.spawn(start_host(plan, login)).await??;
                        // Kept on the process's runtime: this client's ends
                        // with it, and what watches the host must not.
                        Ok(runtime
                            .spawn(async move { keep(&hosting, &ends, host) })
                            .await?)
                    })
                }),
            };
            let (read, write) = stream.into_split();
            let served = local.block_on(sven_acp::front::serve_host_front_io(
                link,
                Some(sign_in),
                read,
                write,
            ));
            if let Err(e) = served {
                tracing::debug!("a client went: {e:#}");
            }
        }
        clients.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    });
}
