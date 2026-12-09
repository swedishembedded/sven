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
//! windows, a terminal) and keeps running when they go, until a client stops
//! it (`sven/host/stop`) or its server lets it go; one never signed in ends
//! a few seconds after its last client goes.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context as _;
use sha2::{Digest as _, Sha256};
use tokio::net::{UnixListener, UnixStream};

use super::remote::{start_host, HostPlan, Started};

/// How long a host that never signed in outlives its last client: a moment,
/// for a client that reconnects at once (a reloading window).
const IDLE_UNSIGNED: Duration = Duration::from_secs(5);
/// How long `sven rc --acp` waits for the host it started to listen.
const STARTUP: Duration = Duration::from_secs(30);

/// The socket of the host of `folder`: in a directory only this user may
/// enter, named by the folder's path, so every client of one folder finds
/// the same host and no other user finds it at all.
pub(crate) fn endpoint(folder: &Path) -> anyhow::Result<PathBuf> {
    // SAFETY: getuid cannot fail and touches no memory.
    let uid = unsafe { libc::getuid() };
    let dir = sven_roots::temp_dir().join(format!("sven-hosts-{uid}"));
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
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    // Either side closing ends the relay; the host keeps running.
    tokio::select! {
        result = tokio::io::copy(&mut stdin, &mut to_host) => { result?; }
        result = tokio::io::copy(&mut from_host, &mut stdout) => { result?; }
    }
    Ok(())
}

/// Starts `sven ... rc --serve-local` detached, in `folder` (the workspace
/// root, whatever directory the starter ran in): its own process group, no
/// terminal, its lines in a log beside the socket.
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

/// Keeps a started host: its link for the clients, its end for the loop.
fn keep(shared: &Shared, ends: &Ends, (link, ended): Started) -> sven_remote::HostLink {
    *shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(link.clone());
    let _ = ends.send(ended);
    link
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

    let shared: Shared = Arc::default();
    let (ends, mut ended_hosts) = tokio::sync::mpsc::unbounded_channel();
    if let Some(login) = login {
        keep(&shared, &ends, start_host(plan.clone(), login).await?);
    }
    let clients = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let runtime = tokio::runtime::Handle::current();
    let mut host_end: Option<tokio::sync::oneshot::Receiver<anyhow::Result<()>>> = None;
    let mut idle_since = tokio::time::Instant::now();
    let mut check = tokio::time::interval(Duration::from_secs(1));
    let result = loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                serve_client(stream, &plan, &shared, &ends, &clients, runtime.clone());
            }
            Some(end) = ended_hosts.recv() => host_end = Some(end),
            // The host ended (stopped by a client, or let go by its server):
            // so does this process.
            result = async { host_end.as_mut().expect("guarded").await }, if host_end.is_some() => {
                break result.unwrap_or(Ok(()));
            }
            _ = check.tick() => {
                let busy = clients.load(std::sync::atomic::Ordering::Acquire) > 0;
                if busy || running(&shared).is_some() {
                    idle_since = tokio::time::Instant::now();
                } else if idle_since.elapsed() >= IDLE_UNSIGNED {
                    break Ok(());
                }
            }
        }
    };
    let _ = std::fs::remove_file(&socket);
    result
}

/// Serves one client on a thread of its own (an ACP connection is not
/// `Send`); a host it signs in and starts runs on the process's runtime,
/// shared with every other client.
fn serve_client(
    stream: UnixStream,
    plan: &HostPlan,
    shared: &Shared,
    ends: &Ends,
    clients: &Arc<std::sync::atomic::AtomicUsize>,
    runtime: tokio::runtime::Handle,
) {
    let (plan, shared, ends, clients) = (
        plan.clone(),
        Arc::clone(shared),
        ends.clone(),
        Arc::clone(clients),
    );
    clients.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    std::thread::spawn(move || {
        let local = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        if let Ok(local) = local {
            let link = running(&shared);
            let joined = Arc::clone(&shared);
            let sign_in = sven_acp::front::SignIn {
                default_server: crate::cli::DEFAULT_SERVER.to_string(),
                machine_name: sven_remote::login::machine_name(),
                store: sven_acp::front::SignIn::saved(),
                running: Some(Box::new(move || running(&joined))),
                start: Box::new(move |login| {
                    let (plan, shared, ends, runtime) = (
                        plan.clone(),
                        Arc::clone(&shared),
                        ends.clone(),
                        runtime.clone(),
                    );
                    Box::pin(async move {
                        if let Some(link) = running(&shared) {
                            return Ok(link);
                        }
                        let host = runtime.spawn(start_host(plan, login)).await??;
                        Ok(keep(&shared, &ends, host))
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
