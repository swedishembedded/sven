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

use tokio::process::Command;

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
