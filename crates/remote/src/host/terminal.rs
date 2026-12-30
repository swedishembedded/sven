// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Interactive terminals a server opens on this host: a shell in the folder
//! the host serves ([`ControlCommand::TerminalOpen`]).
//!
//! Handing a server a shell is the most a host can give it, so a host offers
//! terminals only when its owner asked for them (`sven rc --terminal`; a
//! hosted host never does) and says so in its capabilities. Each terminal is a task of
//! its own that owns the shell; the router only hands it commands and never
//! waits. The pseudo-terminal is blocking, so it is read and written on
//! threads that talk to the task through bounded channels: when the uploader
//! is full the task stops taking output, the shell then blocks writing to
//! the terminal, and nothing is dropped.
//!
//! Limits: [`MAX_TERMINALS`] open at once, thirty minutes without input
//! ([`IDLE`]) closes one, and input is at most [`MAX_INPUT_BYTES`] at a time.
//!
//! Swedish Embedded AB implements solutions for safe remote shells on
//! developers' machines for its clients. If your team needs expertise in
//! remote development tooling then you can procure our services by sending
//! an email to info@swedishembedded.com.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use sven_control::ControlEvent;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{sleep_until, Instant};

use super::upload::Upload;

/// Terminals open on one host at once.
const MAX_TERMINALS: usize = 4;
/// A terminal nobody typed into this long is closed.
const IDLE: Duration = Duration::from_secs(30 * 60);
/// Raw bytes one output event carries at most.
const MAX_OUTPUT_BYTES: usize = 16 * 1024;
/// The least time between two output events: output after a pause (the echo of
/// a key) goes out at once, what follows it this soon goes out together.
const COALESCE: Duration = Duration::from_millis(20);
/// How long a terminal whose shell ended is read for the output still on its
/// way (a process it left behind may hold the terminal open for ever).
const DRAIN: Duration = Duration::from_secs(1);
/// Decoded bytes one input command carries at most.
const MAX_INPUT_BYTES: usize = 64 * 1024;
const MAX_ID_CHARS: usize = 100;
const MAX_SIZE: u32 = 500;
/// Output events waiting for the uploader before the terminal stops reading.
const MAX_PENDING_EVENTS: usize = 8;
const COMMAND_QUEUE: usize = 64;

/// A pseudo-terminal with a shell on it, as a terminal task drives it.
pub(super) trait Pty: Send {
    /// Queues bytes for the shell; false when it cannot take them.
    fn write(&mut self, bytes: Vec<u8>) -> bool;
    fn resize(&mut self, cols: u16, rows: u16);
    /// Ends the shell. Dropping the terminal ends it too.
    fn kill(&mut self);
}

/// A started shell: its terminal, what it writes (the channel closes at the
/// end of its output) and its exit status once it ends (`None`: killed).
pub(super) struct Spawned {
    pub(super) pty: Box<dyn Pty>,
    pub(super) output: mpsc::Receiver<Vec<u8>>,
    pub(super) exit: oneshot::Receiver<Option<i32>>,
}

type Spawner = Arc<dyn Fn(u16, u16, &Path) -> std::io::Result<Spawned> + Send + Sync>;

enum Command {
    Input(Vec<u8>),
    Resize(u16, u16),
    Close,
}

/// The terminals of one host.
pub(super) struct Terminals {
    enabled: bool,
    spawner: Spawner,
    open: Mutex<HashMap<String, mpsc::Sender<Command>>>,
}

impl Default for Terminals {
    /// A host that offers no terminals.
    fn default() -> Self {
        Self::new(false)
    }
}

impl Terminals {
    /// `enabled`: the host runs terminals at all.
    pub(super) fn new(enabled: bool) -> Self {
        Self::with_spawner(enabled, Arc::new(spawn_shell))
    }

    fn with_spawner(enabled: bool, spawner: Spawner) -> Self {
        Self {
            enabled,
            spawner,
            open: Mutex::default(),
        }
    }

    /// Opens terminal `id`, or answers that it did not open. Never waits.
    pub(super) fn open(
        self: &Arc<Self>,
        uploads: &mpsc::Sender<Upload>,
        working_dir: &Path,
        id: String,
        cols: u32,
        rows: u32,
    ) {
        if id.chars().count() > MAX_ID_CHARS {
            tracing::warn!("a terminal with an overlong id is dropped");
            return;
        }
        let refusal = if !self.enabled {
            Some("terminals are off on this host")
        } else {
            None
        };
        let commands = {
            let mut open = self.open.lock().expect("terminal table");
            if refusal.is_none() && open.contains_key(&id) {
                tracing::debug!("terminal {id} is already open");
                return;
            }
            if refusal.is_none() && open.len() >= MAX_TERMINALS {
                drop(open);
                return refuse(uploads, id, "too many terminals are open");
            }
            if refusal.is_some() {
                None
            } else {
                let (tx, rx) = mpsc::channel(COMMAND_QUEUE);
                open.insert(id.clone(), tx);
                Some(rx)
            }
        };
        let Some(commands) = commands else {
            return refuse(uploads, id, refusal.unwrap_or_default());
        };
        let task = Task {
            terminals: Arc::clone(self),
            uploads: uploads.clone(),
            working_dir: working_dir.to_path_buf(),
            id,
            size: (clamp(cols), clamp(rows)),
        };
        tokio::spawn(task.run(commands));
    }

    /// Bytes typed into terminal `id`; ignored when it is unknown, or the
    /// data is not base64 or too long.
    pub(super) fn input(&self, id: &str, data: &str) {
        // Four characters carry three bytes: refuse the huge before decoding.
        if data.len() > MAX_INPUT_BYTES.div_ceil(3) * 4 {
            tracing::debug!("terminal input over {MAX_INPUT_BYTES} bytes is ignored");
            return;
        }
        let Ok(bytes) = STANDARD.decode(data) else {
            tracing::debug!("terminal input that is not base64 is ignored");
            return;
        };
        if bytes.len() > MAX_INPUT_BYTES {
            tracing::debug!("terminal input over {MAX_INPUT_BYTES} bytes is ignored");
            return;
        }
        self.send(id, Command::Input(bytes));
    }

    pub(super) fn resize(&self, id: &str, cols: u32, rows: u32) {
        self.send(id, Command::Resize(clamp(cols), clamp(rows)));
    }

    pub(super) fn close(&self, id: &str) {
        self.send(id, Command::Close);
    }

    /// Ends every terminal without a word: the host is stopping.
    pub(super) fn shutdown(&self) {
        // A terminal whose commands end kills its shell.
        self.open.lock().expect("terminal table").clear();
    }

    fn send(&self, id: &str, command: Command) {
        let tx = self.open.lock().expect("terminal table").get(id).cloned();
        if let Some(tx) = tx {
            if tx.try_send(command).is_err() {
                tracing::warn!("terminal {id} is not keeping up; a command is dropped");
            }
        }
    }

    fn forget(&self, id: &str) {
        self.open.lock().expect("terminal table").remove(id);
    }
}

fn clamp(size: u32) -> u16 {
    size.clamp(1, MAX_SIZE) as u16
}

fn exited(id: String, code: Option<i32>, reason: Option<&str>) -> ControlEvent {
    ControlEvent::TerminalExited {
        terminal_id: id,
        code,
        reason: reason.map(str::to_string),
    }
}

fn refuse(uploads: &mpsc::Sender<Upload>, id: String, reason: &'static str) {
    let uploads = uploads.clone();
    tokio::spawn(async move {
        let event = exited(id, None, Some(reason));
        let _ = uploads.send(Upload::Event(Box::new(event))).await;
    });
}

struct Task {
    terminals: Arc<Terminals>,
    uploads: mpsc::Sender<Upload>,
    working_dir: PathBuf,
    id: String,
    size: (u16, u16),
}

/// How a terminal ended, as it is told.
struct End {
    code: Option<i32>,
    reason: Option<&'static str>,
}

impl Task {
    async fn run(self, mut commands: mpsc::Receiver<Command>) {
        let spawner = Arc::clone(&self.terminals.spawner);
        let (dir, (cols, rows)) = (self.working_dir.clone(), self.size);
        let started = tokio::task::spawn_blocking(move || spawner(cols, rows, &dir)).await;
        let spawned = match started {
            Ok(Ok(spawned)) => spawned,
            Ok(Err(e)) => {
                tracing::warn!("a terminal's shell did not start: {e}");
                return self
                    .finish(End {
                        code: None,
                        reason: Some("the shell could not be started"),
                    })
                    .await;
            }
            Err(_) => {
                return self
                    .finish(End {
                        code: None,
                        reason: Some("the shell could not be started"),
                    })
                    .await;
            }
        };
        let Spawned {
            mut pty,
            mut output,
            exit,
        } = spawned;
        let mut exit = Some(exit);
        let mut output_open = true;
        let mut seq = 1u64;
        let mut buffered: Vec<u8> = Vec::new();
        let mut flush_at: Option<Instant> = None;
        let mut flushed_at: Option<Instant> = None;
        let mut pending: VecDeque<ControlEvent> = VecDeque::new();
        let mut idle_at = Instant::now() + IDLE;
        let mut drain_at: Option<Instant> = None;
        let mut end: Option<End> = None;
        let mut take_events = |buffered: &mut Vec<u8>, all: bool, pending: &mut VecDeque<_>| {
            while buffered.len() >= MAX_OUTPUT_BYTES || (all && !buffered.is_empty()) {
                let rest = buffered.split_off(buffered.len().min(MAX_OUTPUT_BYTES));
                let chunk = std::mem::replace(buffered, rest);
                pending.push_back(ControlEvent::TerminalOutput {
                    terminal_id: self.id.clone(),
                    seq,
                    data: STANDARD.encode(chunk),
                });
                seq += 1;
            }
        };
        loop {
            if !output_open {
                take_events(&mut buffered, true, &mut pending);
                if end.is_some() && pending.is_empty() {
                    break;
                }
            }
            tokio::select! {
                biased;
                permit = self.uploads.reserve(), if !pending.is_empty() => {
                    let Ok(permit) = permit else { break };
                    let event = pending.pop_front().expect("pending is not empty");
                    permit.send(Upload::Event(Box::new(event)));
                }
                command = commands.recv(), if end.is_none() => match command {
                    // The host is stopping: no one is left to tell.
                    None => {
                        pty.kill();
                        return;
                    }
                    Some(Command::Input(bytes)) => {
                        idle_at = Instant::now() + IDLE;
                        if !pty.write(bytes) {
                            tracing::warn!("terminal {} is not taking input", self.id);
                        }
                    }
                    Some(Command::Resize(cols, rows)) => pty.resize(cols, rows),
                    Some(Command::Close) => {
                        pty.kill();
                        end = Some(End { code: None, reason: Some("closed by the server") });
                        drain_at = Some(Instant::now() + DRAIN);
                    }
                },
                () = sleep_until(idle_at), if end.is_none() => {
                    pty.kill();
                    end = Some(End { code: None, reason: Some("closed after 30 minutes without input") });
                    drain_at = Some(Instant::now() + DRAIN);
                }
                chunk = output.recv(), if output_open && pending.len() < MAX_PENDING_EVENTS => match chunk {
                    Some(bytes) => {
                        buffered.extend_from_slice(&bytes);
                        let now = Instant::now();
                        let due = flushed_at.map_or(now, |at| at + COALESCE);
                        take_events(&mut buffered, due <= now, &mut pending);
                        if due <= now {
                            flushed_at = Some(now);
                        } else {
                            flush_at.get_or_insert(due);
                        }
                    }
                    None => output_open = false,
                },
                () = async { sleep_until(flush_at.expect("set")).await }, if flush_at.is_some() => {
                    flush_at = None;
                    flushed_at = Some(Instant::now());
                    take_events(&mut buffered, true, &mut pending);
                }
                code = async { exit.as_mut().expect("set").await }, if exit.is_some() => {
                    exit = None;
                    end.get_or_insert(End { code: code.unwrap_or(None), reason: None });
                    drain_at.get_or_insert(Instant::now() + DRAIN);
                }
                () = async { sleep_until(drain_at.expect("set")).await }, if drain_at.is_some() && output_open => {
                    output_open = false;
                }
            }
        }
        drop(pty);
        self.finish(end.expect("ended")).await;
    }

    /// Frees the terminal's place and tells the server it ended.
    async fn finish(self, end: End) {
        self.terminals.forget(&self.id);
        let event = exited(self.id, end.code, end.reason);
        let _ = self.uploads.send(Upload::Event(Box::new(event))).await;
    }
}

/// The shell command of a terminal in `dir`: the account's login shell
/// (portable-pty starts the passwd entry's shell, else `/bin/sh`, as a login
/// shell on unix; on Windows `%COMSPEC%`, else `cmd.exe`).
///
/// A person opening a terminal from the browser is not the one who started
/// this host, and the host's own environment may hold keys and tokens, so on
/// unix the shell starts with an empty one plus what any shell needs; its
/// login profile restores the person's own `PATH` and the like. Windows keeps
/// the inherited environment: its shells have no login profile to restore it.
fn shell_command(dir: &Path) -> portable_pty::CommandBuilder {
    let mut command = portable_pty::CommandBuilder::new_default_prog();
    command.cwd(dir);
    #[cfg(unix)]
    {
        command.env_clear();
        for (name, value) in login_environment() {
            command.env(name, value);
        }
    }
    command.env("TERM", "xterm-256color");
    command
}

/// What a login shell needs before its profile runs, from the passwd entry
/// rather than the host's environment. `SHELL` is left to portable-pty,
/// which sets it to the shell it starts.
#[cfg(unix)]
fn login_environment() -> Vec<(&'static str, String)> {
    let mut environment = vec![
        ("PATH", "/usr/local/bin:/usr/bin:/bin".to_string()),
        ("LANG", "C.UTF-8".to_string()),
    ];
    if let Some((name, home)) = passwd_entry() {
        environment.push(("USER", name.clone()));
        environment.push(("LOGNAME", name));
        environment.push(("HOME", home));
    }
    environment
}

/// The account this host runs as: its name and home directory.
#[cfg(unix)]
fn passwd_entry() -> Option<(String, String)> {
    use std::ffi::CStr;
    // SAFETY: getpwuid_r fills `entry` and `buffer`, which outlive the
    // strings copied out of them before returning.
    unsafe {
        let mut entry: libc::passwd = std::mem::zeroed();
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        let mut buffer = vec![0 as libc::c_char; 16 * 1024];
        let status = libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        );
        if status != 0 || found.is_null() {
            return None;
        }
        let text = |field: *const libc::c_char| {
            (!field.is_null()).then(|| CStr::from_ptr(field).to_string_lossy().into_owned())
        };
        Some((text(entry.pw_name)?, text(entry.pw_dir)?))
    }
}

/// The shell of this machine, on a pseudo-terminal in `dir`.
fn spawn_shell(cols: u16, rows: u16, dir: &Path) -> std::io::Result<Spawned> {
    use portable_pty::{native_pty_system, PtySize};
    let other = |e: anyhow::Error| std::io::Error::other(e.to_string());
    let pair = native_pty_system()
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(other)?;
    let mut child = pair
        .slave
        .spawn_command(shell_command(dir))
        .map_err(other)?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(other)?;
    let mut writer = pair.master.take_writer().map_err(other)?;
    let killer = child.clone_killer();

    let (output_tx, output) = mpsc::channel::<Vec<u8>>(16);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        // Ends when the shell and everything holding its terminal are gone.
        while let Ok(n @ 1..) = reader.read(&mut chunk) {
            if output_tx.blocking_send(chunk[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let (input, mut typed) = mpsc::channel::<Vec<u8>>(COMMAND_QUEUE);
    std::thread::spawn(move || {
        while let Some(bytes) = typed.blocking_recv() {
            if writer
                .write_all(&bytes)
                .and_then(|()| writer.flush())
                .is_err()
            {
                break;
            }
        }
    });
    let (exit_tx, exit) = oneshot::channel();
    std::thread::spawn(move || {
        let code = child
            .wait()
            .ok()
            .filter(|status| status.signal().is_none())
            .map(|status| status.exit_code() as i32);
        let _ = exit_tx.send(code);
    });
    Ok(Spawned {
        pty: Box::new(ShellPty {
            master: pair.master,
            input,
            killer,
        }),
        output,
        exit,
    })
}

struct ShellPty {
    master: Box<dyn portable_pty::MasterPty + Send>,
    input: mpsc::Sender<Vec<u8>>,
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
}

impl Pty for ShellPty {
    fn write(&mut self, bytes: Vec<u8>) -> bool {
        self.input.try_send(bytes).is_ok()
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        let size = portable_pty::PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        if let Err(e) = self.master.resize(size) {
            tracing::debug!("a terminal could not be resized: {e}");
        }
    }

    fn kill(&mut self) {
        let _ = self.killer.kill();
    }
}

impl Drop for ShellPty {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell that is only channels: what the host wrote to it, whether it
    /// was killed, and the ends the test drives.
    struct FakeShell {
        typed: Arc<Mutex<Vec<u8>>>,
        killed: Arc<Mutex<bool>>,
        output: mpsc::Sender<Vec<u8>>,
        exit: oneshot::Sender<Option<i32>>,
    }

    struct FakePty {
        typed: Arc<Mutex<Vec<u8>>>,
        killed: Arc<Mutex<bool>>,
    }

    impl Pty for FakePty {
        fn write(&mut self, bytes: Vec<u8>) -> bool {
            self.typed.lock().unwrap().extend(bytes);
            true
        }
        fn resize(&mut self, _: u16, _: u16) {}
        fn kill(&mut self) {
            *self.killed.lock().unwrap() = true;
        }
    }

    /// Terminals whose shells are fakes, and the fakes as they start.
    fn fake_terminals(enabled: bool) -> (Arc<Terminals>, mpsc::UnboundedReceiver<FakeShell>) {
        let (started, shells) = mpsc::unbounded_channel();
        let spawner: Spawner = Arc::new(move |_, _, _| {
            let typed = Arc::new(Mutex::new(Vec::new()));
            let killed = Arc::new(Mutex::new(false));
            let (output_tx, output) = mpsc::channel(16);
            let (exit_tx, exit) = oneshot::channel();
            let _ = started.send(FakeShell {
                typed: Arc::clone(&typed),
                killed: Arc::clone(&killed),
                output: output_tx,
                exit: exit_tx,
            });
            Ok(Spawned {
                pty: Box::new(FakePty { typed, killed }),
                output,
                exit,
            })
        });
        (Arc::new(Terminals::with_spawner(enabled, spawner)), shells)
    }

    fn uploads() -> (mpsc::Sender<Upload>, mpsc::Receiver<Upload>) {
        mpsc::channel(64)
    }

    async fn next(uploaded: &mut mpsc::Receiver<Upload>) -> ControlEvent {
        match uploaded.recv().await {
            Some(Upload::Event(event)) => *event,
            _ => panic!("an uploaded event"),
        }
    }

    fn reason_of(event: ControlEvent) -> (String, Option<i32>, Option<String>) {
        match event {
            ControlEvent::TerminalExited {
                terminal_id,
                code,
                reason,
            } => (terminal_id, code, reason),
            other => panic!("expected an exit, got {other:?}"),
        }
    }

    /// Not a variable of the host's environment (its tokens, keys) reaches a
    /// shell a person opens in the browser.
    #[cfg(unix)]
    #[test]
    fn a_shell_starts_with_a_cleared_environment() {
        let command = shell_command(Path::new("."));
        let names: std::collections::BTreeSet<&str> = command
            .iter_full_env_as_str()
            .map(|(name, _)| name)
            .collect();
        let allowed: std::collections::BTreeSet<&str> =
            ["TERM", "PATH", "LANG", "HOME", "USER", "LOGNAME"].into();
        assert!(names.is_subset(&allowed), "{names:?}");
        assert!(["TERM", "PATH", "LANG"].iter().all(|n| names.contains(n)));
        assert_eq!(command.get_env("TERM").unwrap(), "xterm-256color");
        assert!(command.is_default_prog(), "the account's login shell");
    }

    #[tokio::test]
    async fn an_off_host_answers_every_open_with_an_exit_and_starts_nothing() {
        let (terminals, mut shells) = fake_terminals(false);
        let (tx, mut uploaded) = uploads();
        terminals.open(&tx, Path::new("."), "t1".into(), 80, 24);
        assert_eq!(
            reason_of(next(&mut uploaded).await),
            (
                "t1".into(),
                None,
                Some("terminals are off on this host".into())
            )
        );
        assert!(shells.try_recv().is_err());
    }

    #[tokio::test]
    async fn the_fifth_open_terminal_is_refused() {
        let (terminals, _shells) = fake_terminals(true);
        let (tx, mut uploaded) = uploads();
        for n in 0..=MAX_TERMINALS {
            terminals.open(&tx, Path::new("."), format!("t{n}"), 80, 24);
        }
        assert_eq!(
            reason_of(next(&mut uploaded).await),
            (
                format!("t{MAX_TERMINALS}"),
                None,
                Some("too many terminals are open".into())
            )
        );
    }

    #[tokio::test]
    async fn input_reaches_the_shell_output_is_numbered_and_close_ends_it_once() {
        let (terminals, mut shells) = fake_terminals(true);
        let (tx, mut uploaded) = uploads();
        terminals.open(&tx, Path::new("."), "t1".into(), 80, 24);
        let shell = shells.recv().await.unwrap();
        terminals.input("nope", &STANDARD.encode("ignored"));
        terminals.input("t1", "not base64!");
        terminals.input("t1", &STANDARD.encode(vec![b'x'; MAX_INPUT_BYTES + 1]));
        terminals.input("t1", &STANDARD.encode("ls\n"));
        // Output over the event size splits; the numbers never skip.
        shell
            .output
            .send(vec![b'a'; MAX_OUTPUT_BYTES + 5])
            .await
            .unwrap();
        let mut sizes = Vec::new();
        for want in 1..=2u64 {
            let ControlEvent::TerminalOutput { seq, data, .. } = next(&mut uploaded).await else {
                panic!("output")
            };
            assert_eq!(seq, want);
            sizes.push(STANDARD.decode(data).unwrap().len());
        }
        assert_eq!(sizes, [MAX_OUTPUT_BYTES, 5]);
        assert_eq!(shell.typed.lock().unwrap().as_slice(), b"ls\n");

        terminals.close("t1");
        assert_eq!(
            reason_of(next(&mut uploaded).await),
            ("t1".into(), None, Some("closed by the server".into()))
        );
        assert!(*shell.killed.lock().unwrap());
        // A closed id is free again and nothing else was said.
        terminals.open(&tx, Path::new("."), "t1".into(), 80, 24);
        assert!(shells.recv().await.is_some());
        assert!(uploaded.try_recv().is_err());
    }

    /// The echo of a key is not held back; output right after it is gathered.
    #[tokio::test(start_paused = true)]
    async fn output_after_a_pause_goes_at_once_and_a_burst_goes_together() {
        let (terminals, mut shells) = fake_terminals(true);
        let (tx, mut uploaded) = uploads();
        terminals.open(&tx, Path::new("."), "t1".into(), 80, 24);
        let shell = shells.recv().await.unwrap();
        let mut output = async || match next(&mut uploaded).await {
            ControlEvent::TerminalOutput { data, .. } => STANDARD.decode(data).unwrap(),
            other => panic!("expected output, got {other:?}"),
        };
        for key in [b"l", b"s"] {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let typed = Instant::now();
            shell.output.send(key.to_vec()).await.unwrap();
            assert_eq!(output().await, key);
            assert_eq!(typed.elapsed(), Duration::ZERO);
        }
        shell.output.send(b"one ".to_vec()).await.unwrap();
        shell.output.send(b"two".to_vec()).await.unwrap();
        assert_eq!(output().await, b"one two");
    }

    #[tokio::test]
    async fn a_shell_that_ends_is_reported_with_its_code_after_its_output() {
        let (terminals, mut shells) = fake_terminals(true);
        let (tx, mut uploaded) = uploads();
        terminals.open(&tx, Path::new("."), "t1".into(), 80, 24);
        let shell = shells.recv().await.unwrap();
        shell.output.send(b"bye".to_vec()).await.unwrap();
        shell.exit.send(Some(3)).unwrap();
        drop(shell.output);
        assert!(matches!(
            next(&mut uploaded).await,
            ControlEvent::TerminalOutput { seq: 1, .. }
        ));
        assert_eq!(
            reason_of(next(&mut uploaded).await),
            ("t1".into(), Some(3), None)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_terminal_nobody_types_into_is_closed_after_thirty_minutes() {
        let (terminals, mut shells) = fake_terminals(true);
        let (tx, mut uploaded) = uploads();
        terminals.open(&tx, Path::new("."), "t1".into(), 80, 24);
        let shell = shells.recv().await.unwrap();
        tokio::time::sleep(IDLE - Duration::from_secs(1)).await;
        // Typing starts the wait over.
        terminals.input("t1", &STANDARD.encode("x"));
        tokio::time::sleep(IDLE - Duration::from_secs(1)).await;
        assert!(!*shell.killed.lock().unwrap());
        assert_eq!(
            reason_of(next(&mut uploaded).await),
            (
                "t1".into(),
                None,
                Some("closed after 30 minutes without input".into())
            )
        );
        assert!(*shell.killed.lock().unwrap());
    }

    #[tokio::test]
    async fn a_stopping_host_kills_its_shells_without_a_word() {
        let (terminals, mut shells) = fake_terminals(true);
        let (tx, mut uploaded) = uploads();
        terminals.open(&tx, Path::new("."), "t1".into(), 80, 24);
        let shell = shells.recv().await.unwrap();
        terminals.shutdown();
        drop(tx);
        assert!(uploaded.recv().await.is_none());
        assert!(*shell.killed.lock().unwrap());
    }

    /// A real shell: what is typed is run, and its output arrives in order.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_real_shell_runs_what_is_typed() {
        let terminals = Arc::new(Terminals::new(true));
        let (tx, mut uploaded) = uploads();
        let dir = tempfile::tempdir().unwrap();
        terminals.open(&tx, dir.path(), "t1".into(), 80, 24);
        terminals.input("t1", &STANDARD.encode("echo sven-$((40+2))\n"));
        let seen = tokio::time::timeout(Duration::from_secs(60), async {
            let (mut text, mut last) = (Vec::new(), 0);
            loop {
                let ControlEvent::TerminalOutput { seq, data, .. } = next(&mut uploaded).await
                else {
                    panic!("output")
                };
                assert_eq!(seq, last + 1);
                last = seq;
                text.extend(STANDARD.decode(data).unwrap());
                // The typed line is echoed too: wait for the computed answer.
                if String::from_utf8_lossy(&text).contains("sven-42") {
                    return text;
                }
            }
        })
        .await
        .expect("the shell answered");
        assert!(!seen.is_empty());
        terminals.close("t1");
        let exits = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                if let ControlEvent::TerminalExited { reason, .. } = next(&mut uploaded).await {
                    return reason;
                }
            }
        })
        .await
        .expect("the terminal ended");
        assert_eq!(exits.as_deref(), Some("closed by the server"));
        drop(tx);
        // Exactly one exit was told.
        while let Some(upload) = uploaded.recv().await {
            assert!(!matches!(
                upload,
                Upload::Event(e) if matches!(*e, ControlEvent::TerminalExited { .. })
            ));
        }
    }
}
