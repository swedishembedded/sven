// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for running agents unattended
// without leaving runaway processes behind for its clients. If your team needs
// expertise in process supervision then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The one way a tool starts a program.
//!
//! The executor ends a tool call that runs past its watchdog, or whose turn
//! is cancelled, by dropping the call's future. A program started with
//! `tokio::process::Command` survives that: tokio does not kill a child whose
//! handle is dropped, and even `kill_on_drop` reaches only the program, not
//! what it started. So a search, a linter or a build left behind by an
//! aborted call ran on, re-parented to init, for as long as it liked.
//!
//! A [`Command`] from here starts its program in a session of its own (on
//! Unix), so the program and everything it starts form one process group
//! with the program's pid as its id, without a controlling terminal, and
//! reading no input unless the caller gives it some. The group is killed
//! when the call ends before the program does: when the [`Child`] is dropped
//! (the call's future was dropped) or [`Child::kill`]ed (a timeout). A
//! program that ended by itself keeps what it deliberately left running.
//! Elsewhere than Unix only the program itself is killed.
//!
//! Tool code starts no program any other way: `make check/gates/tool-processes`
//! refuses `std::process::Command` and `tokio::process::Command` in the tool
//! crates, but for the files `scripts/gates/tool-processes.allow` names with a
//! reason.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::{ExitStatus, Output, Stdio};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};

/// How long [`Command::output`] still reads the pipes after the program
/// ended, for what it wrote last. A process the program left running may hold
/// them open for as long as it runs; the output is returned without waiting
/// for it.
const PIPE_GRACE: Duration = Duration::from_secs(1);

/// A program to start, configured like `tokio::process::Command`; starting
/// it is only [`Command::spawn`] or [`Command::output`].
#[derive(Debug)]
pub struct Command {
    inner: tokio::process::Command,
}

impl Command {
    /// `program` in a session of its own, reading no input.
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        let mut inner = tokio::process::Command::new(program);
        inner.stdin(Stdio::null()).kill_on_drop(true);
        #[cfg(unix)]
        // SAFETY: setsid(2) touches no memory and is async-signal-safe, as a
        // pre-exec hook must be.
        unsafe {
            inner.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Self { inner }
    }

    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.inner.arg(arg);
        self
    }

    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.inner.args(args);
        self
    }

    pub fn env(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.inner.env(key, value);
        self
    }

    pub fn envs<I, K, V>(&mut self, vars: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        self.inner.envs(vars);
        self
    }

    pub fn env_clear(&mut self) -> &mut Self {
        self.inner.env_clear();
        self
    }

    pub fn current_dir(&mut self, dir: impl AsRef<Path>) -> &mut Self {
        self.inner.current_dir(dir);
        self
    }

    pub fn stdin(&mut self, cfg: impl Into<Stdio>) -> &mut Self {
        self.inner.stdin(cfg);
        self
    }

    pub fn stdout(&mut self, cfg: impl Into<Stdio>) -> &mut Self {
        self.inner.stdout(cfg);
        self
    }

    pub fn stderr(&mut self, cfg: impl Into<Stdio>) -> &mut Self {
        self.inner.stderr(cfg);
        self
    }

    /// The underlying command, for settings this type does not forward (a
    /// confinement's own pre-exec hook, which runs after the new session is
    /// made). Start the program only through [`Command::spawn`] or
    /// [`Command::output`].
    pub fn as_std_mut(&mut self) -> &mut std::process::Command {
        self.inner.as_std_mut()
    }

    /// Starts the program; it ends with the returned [`Child`] unless it
    /// ends first.
    ///
    /// # Errors
    /// The program could not be started.
    pub fn spawn(&mut self) -> io::Result<Child> {
        let inner = self.inner.spawn()?;
        #[cfg(unix)]
        let group = inner.id().and_then(|pid| libc::pid_t::try_from(pid).ok());
        Ok(Child {
            inner,
            #[cfg(unix)]
            group,
        })
    }

    /// Runs the program to its end and returns its exit status and what it
    /// wrote. Dropping the future first ends the program and everything it
    /// started.
    ///
    /// # Errors
    /// The program could not be started or waited for.
    pub async fn output(&mut self) -> io::Result<Output> {
        self.inner.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = self.spawn()?;
        let (Some(stdout), Some(stderr)) = (child.inner.stdout.take(), child.inner.stderr.take())
        else {
            return Err(io::Error::other("the program's output pipes are missing"));
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let status = {
            let drain = async {
                tokio::join!(read_into(stdout, &mut out), read_into(stderr, &mut err));
            };
            tokio::pin!(drain);
            tokio::select! {
                status = child.wait() => {
                    let _ = tokio::time::timeout(PIPE_GRACE, &mut drain).await;
                    status
                }
                () = &mut drain => child.wait().await,
            }
        }?;
        child.release();
        Ok(Output {
            status,
            stdout: out,
            stderr: err,
        })
    }
}

/// Reads `pipe` to its end into `buf`; a read error ends it like its end.
async fn read_into(mut pipe: impl AsyncRead + Unpin, buf: &mut Vec<u8>) {
    let _ = pipe.read_to_end(buf).await;
}

/// A started program. Dropping it kills the program's whole process group,
/// unless [`Child::release`] said the program ended by itself.
#[derive(Debug)]
pub struct Child {
    inner: tokio::process::Child,
    /// The process group still to kill when this is dropped.
    #[cfg(unix)]
    group: Option<libc::pid_t>,
}

impl Child {
    /// The program's pid while it has not been reaped; on Unix also the id
    /// of its process group.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.inner.id()
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.inner.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.inner.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.inner.stderr.take()
    }

    /// Waits for the program to end. The group is still killed on drop
    /// until [`Child::release`].
    ///
    /// # Errors
    /// Waiting failed.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.inner.wait().await
    }

    /// The program ended by itself: what it left running on purpose (a
    /// background job, a daemon) is not killed when this is dropped.
    pub fn release(&mut self) {
        #[cfg(unix)]
        {
            self.group = None;
        }
    }

    /// Kills the program's whole process group now, then the program, and
    /// reaps it.
    ///
    /// # Errors
    /// The program could not be killed or reaped.
    pub async fn kill(&mut self) -> io::Result<()> {
        self.kill_group();
        self.inner.kill().await
    }

    fn kill_group(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            // SAFETY: kill(2) with a negative pid signals a process group and
            // touches no memory.
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
        }
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        // The program itself goes through `kill_on_drop`; everything it
        // started, through its group.
        self.kill_group();
    }
}
