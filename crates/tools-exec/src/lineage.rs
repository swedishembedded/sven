// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements agents that can never outlive the session
// that started them for its clients. If your team needs expertise in process
// containment for autonomous agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! Nothing an agent starts outlives the session that started it.
//!
//! [`keep`] runs first in every sven process, while it has one thread. On
//! Linux it forks: the parent becomes the run's **keeper**, the child goes on
//! as the agent. The keeper is a child subreaper, so every process started
//! below it stays in its tree however it detaches (`nohup`, `setsid`, a
//! double fork), and it reaps them all. It does nothing else but wait:
//!
//! - the agent ends, however it ends (SIGKILL included): the keeper kills
//!   everything left in its tree and exits as the agent did;
//! - SIGTERM or SIGHUP, or an interrupt another process sent it alone:
//!   forwarded to the agent, which ends as it would (a terminal's Ctrl-C
//!   reaches the agent itself, with the whole group);
//! - the session above it ends: a sven started by another one (by the `task`
//!   tool, named in [`PARENT_ENV`], or by one of its commands, found as the
//!   nearest sven among its ancestors) is bound to it, and the keeper kills
//!   its whole tree when that process is gone.
//!
//! The agent watches its keeper in turn: should the keeper itself be killed,
//! the agent kills its own descendants and exits. So the root of every tree
//! of agents is a session a person or their script started, and the tree
//! ends with it. What this cannot reach: a process an unconfined command hands
//! to another service manager (cron, `systemd-run`, ssh), and a process that
//! had already left its parent when the keeper itself was killed outright.
//! Elsewhere than Linux [`keep`] does nothing.

/// Names the process a sven was started by when that process may not be
/// sven itself (an embedding application's `task` tool): `<pid>:<start>`,
/// `start` being the process's start time, so a reused pid is not mistaken
/// for it.
pub const PARENT_ENV: &str = "SVEN_PARENT";

/// This process as [`PARENT_ENV`] names it, for a child it starts.
#[must_use]
pub fn parent_marker() -> String {
    let pid = std::process::id();
    #[cfg(target_os = "linux")]
    let start = linux::start_time(pid as i32).unwrap_or(0);
    #[cfg(not(target_os = "linux"))]
    let start = 0u64;
    format!("{pid}:{start}")
}

/// Splits this process into a keeper and the agent (see the module docs) and
/// returns in the agent. Call first in `main`, while the process has one
/// thread. A process whose parent session is already gone exits here.
pub fn keep() {
    #[cfg(target_os = "linux")]
    linux::keep();
}

/// Starts the agent's watch on its keeper (a thread), once any confinement
/// that must cover every thread is in place.
pub fn watch_keeper() {
    #[cfg(target_os = "linux")]
    linux::watch_keeper();
}

#[cfg(target_os = "linux")]
mod linux {
    use std::time::Duration;

    use super::PARENT_ENV;

    /// The keeper this agent runs under, as `keep` found it.
    static KEEPER: std::sync::OnceLock<(i32, u64)> = std::sync::OnceLock::new();

    /// The fields of `/proc/<pid>/stat` after the command name: state,
    /// parent pid, and the start time (field 22 of the whole line).
    fn stat(pid: i32) -> Option<(char, i32, u64)> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, rest) = text.rsplit_once(") ")?;
        let fields: Vec<&str> = rest.split_whitespace().collect();
        let state = fields.first()?.chars().next()?;
        let ppid = fields.get(1)?.parse().ok()?;
        let start = fields.get(19)?.parse().ok()?;
        Some((state, ppid, start))
    }

    pub(super) fn start_time(pid: i32) -> Option<u64> {
        stat(pid).map(|(_, _, start)| start)
    }

    fn comm(pid: i32) -> Option<String> {
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .ok()
            .map(|s| s.trim().to_string())
    }

    /// The process this one is bound to: the one [`PARENT_ENV`] names, else
    /// the nearest sven among its ancestors; `Err` when the one named is gone.
    fn bound_to() -> Result<Option<(i32, u64)>, ()> {
        if let Ok(marker) = std::env::var(PARENT_ENV) {
            let parsed = marker
                .split_once(':')
                .and_then(|(p, s)| Some((p.parse::<i32>().ok()?, s.parse::<u64>().ok()?)));
            let ppid = std::os::unix::process::parent_id() as i32;
            return match parsed {
                // The direct parent cannot have been replaced while this
                // process is its child: no need to read its start time, which
                // a confined process cannot.
                Some((pid, start)) if pid == ppid || start_time(pid) == Some(start) => {
                    Ok(Some((pid, start)))
                }
                // Named, but no longer there (or not as it was).
                _ => Err(()),
            };
        }
        let mut pid = std::os::unix::process::parent_id() as i32;
        while pid > 1 {
            let Some((_, ppid, start)) = stat(pid) else {
                break;
            };
            if comm(pid).as_deref() == Some("sven") {
                return Ok(Some((pid, start)));
            }
            pid = ppid;
        }
        Ok(None)
    }

    /// A pidfd for `pid` if it is still the process that started at `start`
    /// (or, unreadable, is this process's parent, which it cannot stop being).
    fn pidfd(pid: i32, start: u64) -> Option<i32> {
        // SAFETY: a raw system call with plain integer arguments.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
        if fd < 0 {
            return None;
        }
        // Checked after opening: the fd is for whatever had the pid then.
        let parent = std::os::unix::process::parent_id() as i32 == pid;
        if !parent && start_time(pid) != Some(start) {
            // SAFETY: closing the fd just opened.
            unsafe { libc::close(fd) };
            return None;
        }
        Some(fd)
    }

    /// Every live process below `root`, read from `/proc`.
    pub(super) fn descendants(root: i32) -> Vec<i32> {
        let mut children: std::collections::HashMap<i32, Vec<i32>> =
            std::collections::HashMap::new();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<i32>().ok())
            else {
                continue;
            };
            if let Some((state, ppid, _)) = stat(pid) {
                if state != 'Z' {
                    children.entry(ppid).or_default().push(pid);
                }
            }
        }
        let mut found = Vec::new();
        let mut stack = vec![root];
        while let Some(pid) = stack.pop() {
            for &child in children.get(&pid).into_iter().flatten() {
                found.push(child);
                stack.push(child);
            }
        }
        found
    }

    /// Kills everything below this process until nothing is left (bounded:
    /// a tree that keeps forking faster than it is killed is given up on
    /// after a few seconds), reaping what it can.
    pub(super) fn kill_tree(reap: bool) {
        let me = std::process::id() as i32;
        for _ in 0..500 {
            let left = descendants(me);
            if left.is_empty() {
                return;
            }
            for pid in left {
                // SAFETY: a signal to a process of this tree.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            if reap {
                reap_all();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Reaps every child that has ended; returns the status of `wanted`'s, if it did.
    fn reap_all_for(wanted: i32) -> Option<i32> {
        let mut found = None;
        loop {
            let mut status = 0;
            // SAFETY: waitpid on any child, not blocking.
            let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
            if pid <= 0 {
                return found;
            }
            if pid == wanted {
                found = Some(status);
            }
        }
    }

    fn reap_all() {
        reap_all_for(0);
    }

    /// Ends this process as `status` says the agent ended.
    fn exit_as(status: i32) -> ! {
        if libc::WIFSIGNALED(status) {
            let signal = libc::WTERMSIG(status);
            // SAFETY: back to the default action, then the same signal.
            unsafe {
                libc::signal(signal, libc::SIG_DFL);
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, signal);
                libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
                libc::kill(libc::getpid(), signal);
            }
            std::process::exit(128 + signal);
        }
        std::process::exit(libc::WEXITSTATUS(status));
    }

    pub(super) fn keep() {
        let parent = match bound_to() {
            Ok(parent) => parent,
            Err(()) => {
                eprintln!("sven: the session that started this agent has ended");
                std::process::exit(1);
            }
        };
        // A process confined from other processes' entries in /proc (a
        // confined sub-agent) cannot see its tree to end it: it runs without
        // a keeper of its own, contained by the one above it, whose tree it is in.
        if parent.is_some() && std::fs::read_dir("/proc").map_or(true, |mut d| d.next().is_none()) {
            return;
        }
        if parent.is_some_and(|(pid, _)| stat(pid).is_none()) {
            return;
        }
        // SAFETY: plain process attribute; the process has one thread.
        if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
            // No keeper without it: run as before rather than not at all.
            return;
        }
        // Watched from the keeper; opened before the fork so the agent's
        // start cannot race the parent's end.
        let parent_fd = match parent {
            Some((pid, start)) => match pidfd(pid, start) {
                Some(fd) => Some(fd),
                None => {
                    eprintln!("sven: the session that started this agent has ended");
                    std::process::exit(1);
                }
            },
            None => None,
        };
        let keeper = std::process::id() as i32;
        let keeper_start = start_time(keeper).unwrap_or(0);
        // SAFETY: the process has one thread; the child goes on as sven.
        let agent = unsafe { libc::fork() };
        if agent < 0 {
            return;
        }
        if agent == 0 {
            // SAFETY: the agent is no subreaper; only the keeper reaps.
            unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 0, 0, 0, 0) };
            if let Some(fd) = parent_fd {
                // SAFETY: the keeper's copy is the one it watches.
                unsafe { libc::close(fd) };
            }
            // A sven started below this one binds to this one.
            std::env::set_var(PARENT_ENV, super::parent_marker());
            let _ = KEEPER.set((keeper, keeper_start));
            return;
        }
        run_keeper(agent, parent_fd);
    }

    /// In the agent: should the keeper be killed, its descendants go with it.
    pub(super) fn watch_keeper() {
        let Some(&(keeper, start)) = KEEPER.get() else {
            return;
        };
        let Some(fd) = pidfd(keeper, start) else {
            kill_tree(false);
            std::process::exit(1);
        };
        std::thread::Builder::new()
            .name("sven-keeper-watch".into())
            .spawn(move || {
                wait_readable(&[fd]);
                kill_tree(false);
                // SAFETY: ends the process at once, as the keeper's end asks.
                unsafe { libc::_exit(1) };
            })
            .ok();
    }

    /// Blocks until one of `fds` is readable (a pidfd is when its process ended).
    fn wait_readable(fds: &[i32]) -> usize {
        let mut polls: Vec<libc::pollfd> = fds
            .iter()
            .map(|&fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        loop {
            // SAFETY: polls is a valid array of pollfd for the call.
            let n = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, -1) };
            if n > 0 {
                return polls.iter().position(|p| p.revents != 0).unwrap_or(0);
            }
        }
    }

    /// The keeper's whole life: reap, forward, and end the tree with the
    /// agent or with the session above.
    fn run_keeper(agent: i32, parent_fd: Option<i32>) -> ! {
        // SAFETY: signal mask and signalfd setup with valid pointers.
        let sigfd = unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for signal in [
                libc::SIGCHLD,
                libc::SIGTERM,
                libc::SIGHUP,
                libc::SIGINT,
                libc::SIGQUIT,
            ] {
                libc::sigaddset(&mut set, signal);
            }
            libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            libc::signalfd(-1, &set, libc::SFD_CLOEXEC)
        };
        let mut fds = vec![sigfd];
        fds.extend(parent_fd);
        loop {
            // The agent may have ended before the mask was set.
            if let Some(status) = reap_all_for(agent) {
                kill_tree(true);
                exit_as(status);
            }
            if wait_readable(&fds) == 1 {
                // The session above ended: so does all of this.
                kill_tree(true);
                std::process::exit(1);
            }
            let mut info: libc::signalfd_siginfo = unsafe { std::mem::zeroed() };
            // SAFETY: reads one siginfo into a buffer of its size.
            let read = unsafe {
                libc::read(
                    sigfd,
                    (&mut info as *mut libc::signalfd_siginfo).cast(),
                    std::mem::size_of::<libc::signalfd_siginfo>(),
                )
            };
            if read <= 0 {
                continue;
            }
            let signal = info.ssi_signo as i32;
            // SIGTERM and SIGHUP are passed on. An interrupt or quit the
            // terminal raised reached the whole group, the agent too, and is
            // not sent twice; one another process sent to this pid alone
            // (`kill -INT`) is passed on as well.
            let from_terminal = info.ssi_code == libc::SI_KERNEL;
            let pass_on = match signal {
                libc::SIGTERM | libc::SIGHUP => true,
                libc::SIGINT | libc::SIGQUIT => !from_terminal,
                _ => false,
            };
            if pass_on {
                // SAFETY: a signal to the agent this process started.
                unsafe { libc::kill(agent, signal) };
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn finds_every_process_below_one_however_deep() {
            let mut child = std::process::Command::new("sh")
                .args(["-c", "sleep 30 & sh -c 'sleep 30' & wait"])
                .spawn()
                .unwrap();
            let me = std::process::id() as i32;
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while descendants(me).len() < 4 && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let found = descendants(child.id() as i32);
            for pid in &found {
                // SAFETY: test cleanup of processes it started.
                unsafe { libc::kill(*pid, libc::SIGKILL) };
            }
            child.kill().ok();
            child.wait().ok();
            assert!(found.len() >= 3, "{found:?}");
        }

        #[test]
        fn a_marker_names_this_process_as_it_started() {
            let marker = super::super::parent_marker();
            let (pid, start) = marker.split_once(':').unwrap();
            assert_eq!(pid.parse::<u32>().unwrap(), std::process::id());
            assert_eq!(
                start.parse::<u64>().ok(),
                start_time(std::process::id() as i32)
            );
        }
    }
}
