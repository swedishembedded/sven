// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What the tool asks of the operating system to leave nothing running: each
//! instance's processes form a group of their own that is stopped as one, and
//! die with the tool even if it is killed. Unix only; elsewhere the tool
//! starts nothing (`sven rc` confines itself with Linux's kernel).
//!
//! And what each process the tool started used in all, read as it ends
//! ([`Started`]): the kernel's own accounting of the process and of every
//! descendant it reaped, however briefly any of them ran.

use std::process::ExitStatus;

use tokio::process::{Child, Command};

/// Puts the child in a process group of its own and has the kernel kill it
/// when this process ends however it ends.
#[cfg(unix)]
pub fn contain(command: &mut Command) {
    command.process_group(0).kill_on_drop(true);
    // SAFETY: the closure runs between fork and exec and only calls prctl,
    // which is async-signal-safe and touches no memory of this process.
    unsafe {
        command.pre_exec(|| {
            #[cfg(target_os = "linux")]
            {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
pub fn contain(command: &mut Command) {
    command.kill_on_drop(true);
}

/// Asks every process of the group led by `leader` to end.
#[cfg(unix)]
pub fn terminate_group(leader: u32) {
    signal_group(leader, libc::SIGTERM);
}

/// Ends every process of the group led by `leader`, whatever it is doing.
#[cfg(unix)]
pub fn kill_group(leader: u32) {
    signal_group(leader, libc::SIGKILL);
}

#[cfg(unix)]
fn signal_group(leader: u32, signal: libc::c_int) {
    // Process 0 stands for "none" and kill(0) would signal this process's own
    // group, 1 is init: neither is ever a group this tool made.
    let Ok(pid) = libc::pid_t::try_from(leader) else {
        return;
    };
    if pid <= 1 {
        return;
    }
    // SAFETY: signalling a process group is a plain system call; the group
    // was made by this process for its own child.
    unsafe { libc::kill(-pid, signal) };
}

#[cfg(not(unix))]
pub fn terminate_group(_leader: u32) {}

#[cfg(not(unix))]
pub fn kill_group(_leader: u32) {}

/// What a process used in all by the time it ended: its own time and memory
/// and those of every descendant that was reaped inside its tree (the
/// kernel's `RUSAGE_BOTH` of the ended process, as `wait4` reports it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExitUsage {
    /// User and system CPU time.
    pub cpu_seconds: f64,
    /// The peak resident set of its largest process (the kernel keeps the
    /// largest of a tree, not a sum).
    pub largest_process_bytes: u64,
}

/// A process this tool started, waited for through its exit accounting:
/// [`Started::wait`] reads what it used just before it is reaped, the only
/// moment the kernel still holds the figures.
pub struct Started {
    child: Child,
    exit: ExitWatch,
    usage: Option<Result<ExitUsage, &'static str>>,
}

impl Started {
    /// Watches `child` from now on; to be called before anything waits on it.
    #[must_use]
    pub fn new(child: Child) -> Self {
        let exit = ExitWatch::of(&child);
        Self {
            child,
            exit,
            usage: None,
        }
    }

    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    /// Waits for the process to end, reads its usage, then reaps it. Safe to
    /// cancel and call again: the usage is read once.
    pub async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        if self.usage.is_none() {
            self.usage = Some(self.exit.usage().await);
        }
        self.child.wait().await
    }

    /// What the ended process used, once: `None` before it ended or after it
    /// was taken; an error says why it could not be read.
    pub fn take_usage(&mut self) -> Option<Result<ExitUsage, &'static str>> {
        self.usage.take()
    }
}

/// The end of one child, watched through a pidfd: readable once the process
/// is a zombie, never confused with a later process of the same pid.
struct ExitWatch {
    #[cfg(target_os = "linux")]
    pidfd: Result<tokio::io::unix::AsyncFd<std::os::fd::OwnedFd>, &'static str>,
}

#[cfg(target_os = "linux")]
impl ExitWatch {
    fn of(child: &Child) -> Self {
        let pidfd = child.id().ok_or("already_reaped").and_then(|pid| {
            // SAFETY: pidfd_open takes a pid and flags and returns a new fd
            // or -1; no memory of this process is passed.
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
            let fd = libc::c_int::try_from(fd)
                .ok()
                .filter(|fd| *fd >= 0)
                .ok_or("pidfd_unavailable")?;
            // SAFETY: the kernel just returned this fd, owned by nothing else.
            let owned =
                unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) };
            // SAFETY: the OwnedFd is moved in, stays open and is the same fd
            // for as long as the AsyncFd holds it.
            unsafe {
                tokio::io::unix::AsyncFd::register_with_interest(
                    owned,
                    tokio::io::Interest::READABLE,
                )
            }
            .map_err(|_| "pidfd_unavailable")
        });
        Self { pidfd }
    }

    /// Completes once the process has ended, with what it used. Never reaps
    /// it (`WNOWAIT`): the child's owner still collects its exit status.
    async fn usage(&self) -> Result<ExitUsage, &'static str> {
        use std::os::fd::AsRawFd as _;
        let pidfd = self.pidfd.as_ref().map_err(|reason| *reason)?;
        loop {
            let mut ready = pidfd.readable().await.map_err(|_| "unreadable")?;
            // SAFETY: zeroed siginfo and rusage are valid values of these
            // plain C structs, and the kernel writes only within them.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
            // The raw waitid takes a fifth argument the C library's does
            // not: the rusage of the waited process and its reaped children.
            // SAFETY: both pointers are to live locals of the right types.
            let waited = unsafe {
                libc::syscall(
                    libc::SYS_waitid,
                    libc::P_PIDFD,
                    pidfd.get_ref().as_raw_fd(),
                    &mut info as *mut libc::siginfo_t,
                    libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
                    &mut usage as *mut libc::rusage,
                )
            };
            if waited != 0 {
                return Err("unreadable");
            }
            // SAFETY: si_pid is set by a successful waitid (0 when nothing ended).
            if unsafe { info.si_pid() } == 0 {
                ready.clear_ready();
                continue;
            }
            let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
            return Ok(ExitUsage {
                cpu_seconds: seconds(usage.ru_utime) + seconds(usage.ru_stime),
                // Linux reports it in KiB.
                largest_process_bytes: u64::try_from(usage.ru_maxrss).unwrap_or(0) * 1024,
            });
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl ExitWatch {
    fn of(_child: &Child) -> Self {
        Self {}
    }

    async fn usage(&self) -> Result<ExitUsage, &'static str> {
        Err("unsupported_platform")
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// The time of a child the process reaped is in what it used, and its
    /// exit status is still its owner's to collect.
    #[tokio::test]
    async fn an_ended_process_reports_its_reaped_childrens_time_and_keeps_its_status() {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "(i=0; while [ $i -lt 400000 ]; do i=$((i+1)); done); exit 3",
        ]);
        contain(&mut command);
        let mut started = Started::new(command.spawn().expect("sh starts"));
        let status = started.wait().await.expect("the shell is reaped");
        assert_eq!(status.code(), Some(3));
        let usage = started
            .take_usage()
            .expect("the usage was read")
            .expect("the usage is available");
        assert!(usage.cpu_seconds >= 0.05, "{usage:?}");
        assert!(usage.largest_process_bytes > 0, "{usage:?}");
        assert_eq!(started.take_usage(), None, "taken once");
    }
}
