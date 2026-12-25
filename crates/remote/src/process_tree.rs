// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for measuring what an agent and
// the commands it runs really cost a machine, for its clients. If your team
// needs expertise in process accounting on Linux then you can procure our
// services by sending an email to info@swedishembedded.com.
//! What sven's own process tree uses: this process and every process it
//! started that still runs, read from `/proc` on Linux.
//!
//! The tree's CPU time is, for each process that runs, its own
//! `utime + stime` plus its `cutime + cstime`: the time of the children it
//! has already reaped. A child's time is in exactly one of the two at any
//! moment (its own while it runs or waits to be reaped, its parent's once
//! reaped), so nothing is counted twice, and a child that started and ended
//! between two measurements is still counted, through the parent that
//! reaped it. CPU is the tree's time since the previous measurement over the
//! wall time between them. What is lost is a process that left the tree
//! before it ended (reparented away when its parent exited first); it may be
//! under-counted, never over-counted. Memory is the resident set of the
//! processes that run now. Only the process's own descendants are read,
//! never another user's or the host's processes. Elsewhere, or where
//! `/proc` cannot be read, the measurement says it is unavailable and why.

// Measured on Linux alone; the rest still compiles, and is tested, everywhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;

use sven_control::activity::ProcessResources;

/// One process as `/proc/<pid>/stat` describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcStat {
    pub pid: u32,
    pub ppid: u32,
    /// `utime + stime`, in clock ticks.
    pub cpu_ticks: u64,
    /// `cutime + cstime`: the time of the children it reaped, in clock ticks.
    pub reaped_children_ticks: u64,
    /// Resident set, in pages.
    pub rss_pages: u64,
}

/// Reads a `/proc/<pid>/stat` line. The command name (field 2) is in
/// parentheses and may hold spaces and parentheses itself, so the fields are
/// counted from the last `)`.
pub(crate) fn parse_stat(line: &str) -> Option<ProcStat> {
    let pid = line.split_whitespace().next()?.parse().ok()?;
    let rest = &line[line.rfind(')')? + 1..];
    // After the name: state(3) ppid(4) ... utime(14) stime(15) cutime(16)
    // cstime(17) ... rss(24).
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let field = |n: usize| fields.get(n - 3).and_then(|f| f.parse::<u64>().ok());
    Some(ProcStat {
        pid,
        ppid: u32::try_from(field(4)?).ok()?,
        cpu_ticks: field(14)?.saturating_add(field(15)?),
        reaped_children_ticks: field(16)?.saturating_add(field(17)?),
        rss_pages: field(24)?,
    })
}

/// `root` and its descendants among `all`, each once.
pub(crate) fn tree(root: u32, all: &[ProcStat]) -> Vec<ProcStat> {
    let mut children: HashMap<u32, Vec<&ProcStat>> = HashMap::new();
    for stat in all {
        if stat.pid != stat.ppid {
            children.entry(stat.ppid).or_default().push(stat);
        }
    }
    let mut found: Vec<ProcStat> = all.iter().filter(|s| s.pid == root).copied().collect();
    let mut next = 0;
    while next < found.len() {
        let pid = found[next].pid;
        next += 1;
        for child in children.get(&pid).into_iter().flatten() {
            if !found.iter().any(|f| f.pid == child.pid) {
                found.push(**child);
            }
        }
    }
    found
}

/// The CPU time of `tree` so far, ended and reaped descendants included.
pub(crate) fn cumulative_ticks(tree: &[ProcStat]) -> u64 {
    tree.iter()
        .map(|s| s.cpu_ticks.saturating_add(s.reaped_children_ticks))
        .sum()
}

/// Every process the system lists, read once, so one reading serves the
/// trees of many roots (a tool that measures the instances it launched reads
/// `/proc` once per tick, not once per instance).
pub struct ProcessTable(Vec<ProcStat>);

impl ProcessTable {
    /// Reads the processes now.
    ///
    /// # Errors
    ///
    /// Why they cannot be read: `unsupported_platform` or `unreadable`.
    #[cfg(target_os = "linux")]
    pub fn read() -> Result<Self, &'static str> {
        let entries = std::fs::read_dir("/proc").map_err(|_| "unreadable")?;
        let all = entries
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            })
            .filter_map(|e| std::fs::read_to_string(e.path().join("stat")).ok())
            .filter_map(|line| parse_stat(&line))
            .collect();
        Ok(Self(all))
    }

    /// Not measured on this platform.
    ///
    /// # Errors
    ///
    /// Always `unsupported_platform`.
    #[cfg(not(target_os = "linux"))]
    pub fn read() -> Result<Self, &'static str> {
        Err("unsupported_platform")
    }
}

/// Measures the tree of one process between calls.
pub struct Sampler {
    /// The process whose tree is measured; this one when none is named.
    root: Option<u32>,
    previous: Option<(u64, std::time::Instant)>,
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    /// Measures this process's own tree.
    #[must_use]
    pub fn new() -> Self {
        Self {
            root: None,
            previous: None,
        }
    }

    /// Measures the tree of process `pid` (a child this process started).
    #[must_use]
    pub fn of_process(pid: u32) -> Self {
        Self {
            root: Some(pid),
            previous: None,
        }
    }

    /// The tree's figures from `stats` (this process's tree read now), with
    /// `ticks_per_second` and `page_bytes` of the system. The first call has
    /// no interval to average CPU over and says 0.
    pub(crate) fn figures(
        &mut self,
        stats: &[ProcStat],
        now: std::time::Instant,
        ticks_per_second: u64,
        page_bytes: u64,
    ) -> ProcessResources {
        let ticks = cumulative_ticks(stats);
        let cpu_millicores = match self.previous {
            Some((before, at)) if ticks_per_second > 0 => {
                let wall_ms = now.saturating_duration_since(at).as_millis() as u64;
                let busy_ms = ticks.saturating_sub(before) * 1000 / ticks_per_second;
                busy_ms
                    .saturating_mul(1000)
                    .checked_div(wall_ms)
                    .unwrap_or(0)
            }
            _ => 0,
        };
        self.previous = Some((ticks, now));
        ProcessResources::Available {
            cpu_millicores,
            memory_bytes: stats.iter().map(|s| s.rss_pages).sum::<u64>() * page_bytes,
            processes: u32::try_from(stats.len()).unwrap_or(u32::MAX),
        }
    }

    /// The measured process's tree now.
    pub fn sample(&mut self) -> ProcessResources {
        match ProcessTable::read() {
            Ok(table) => self.sample_in(&table),
            Err(reason) => unavailable(reason),
        }
    }

    /// The measured process's tree in `table`, which was read just now.
    #[cfg(target_os = "linux")]
    pub fn sample_in(&mut self, table: &ProcessTable) -> ProcessResources {
        let stats = tree(self.root.unwrap_or_else(std::process::id), &table.0);
        if stats.is_empty() {
            return unavailable("unreadable");
        }
        // SAFETY: sysconf reads a constant of the system; no memory is touched.
        let (ticks, page) = unsafe {
            (
                libc::sysconf(libc::_SC_CLK_TCK),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        self.figures(
            &stats,
            std::time::Instant::now(),
            u64::try_from(ticks).unwrap_or(0),
            u64::try_from(page).unwrap_or(4096),
        )
    }

    /// Not measured on this platform.
    #[cfg(not(target_os = "linux"))]
    pub fn sample_in(&mut self, _table: &ProcessTable) -> ProcessResources {
        unavailable("unsupported_platform")
    }
}

fn unavailable(reason: &str) -> ProcessResources {
    ProcessResources::Unavailable {
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn stat(pid: u32, ppid: u32, cpu_ticks: u64, rss_pages: u64) -> ProcStat {
        ProcStat {
            pid,
            ppid,
            cpu_ticks,
            reaped_children_ticks: 0,
            rss_pages,
        }
    }

    #[test]
    fn a_stat_line_is_read_past_a_name_with_spaces_and_parentheses() {
        // Recorded from Linux 6.x, the name changed to one that tries hard.
        let line = "4242 (sven (rc) x) S 4000 4242 4000 0 -1 4194304 2381 0 0 0 150 25 7 3 20 0 9 0 1234 123456789 812 18446744073709551615 1 1 0 0 0 0 0 4096 0 0 0 0 17 3 0 0 0 0 0";
        assert_eq!(
            parse_stat(line),
            Some(ProcStat {
                reaped_children_ticks: 10,
                ..stat(4242, 4000, 175, 812)
            })
        );
        assert_eq!(parse_stat("garbage"), None);
    }

    /// A child that ended between two measurements and was reaped inside
    /// the tree took its time to its parent's `cutime`/`cstime`: the tree's
    /// total keeps it, so its time since the last measurement is counted
    /// once and its earlier time is not counted again.
    #[test]
    fn a_child_reaped_between_measurements_keeps_its_time_in_the_tree() {
        let mut sampler = Sampler::new();
        let start = Instant::now();
        let parent = |cpu, reaped| ProcStat {
            reaped_children_ticks: reaped,
            ..stat(10, 1, cpu, 2)
        };
        sampler.figures(&[parent(100, 0), stat(11, 10, 50, 1)], start, 100, 4096);
        // The child used 30 more ticks and ended (80 in all); the parent 20.
        let later = sampler.figures(
            &[parent(120, 80)],
            start + Duration::from_secs(1),
            100,
            4096,
        );
        assert!(
            matches!(
                later,
                ProcessResources::Available {
                    cpu_millicores: 500,
                    ..
                }
            ),
            "{later:?}"
        );
    }

    /// A child that starts, works and ends between two samples is seen
    /// through the parent that reaped it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_short_lived_childs_time_is_seen_after_it_ended() {
        let dir = tempfile::tempdir().expect("a directory");
        let done = dir.path().join("done");
        let script = format!(
            "(i=0; while [ $i -lt 400000 ]; do i=$((i+1)); done); touch {}; sleep 30",
            done.display()
        );
        let mut shell = std::process::Command::new("sh")
            .args(["-c", &script])
            .spawn()
            .expect("sh starts");
        let ticks_now = || {
            let table = ProcessTable::read().expect("the processes are readable");
            cumulative_ticks(&tree(shell.id(), &table.0))
        };
        let before = ticks_now();
        let deadline = Instant::now() + Duration::from_secs(60);
        while !done.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let after = ticks_now();
        shell.kill().expect("the shell is stopped");
        shell.wait().expect("the shell is reaped");
        assert!(done.exists(), "the busy child never ended");
        // SAFETY: sysconf reads a constant of the system.
        let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as u64;
        assert!(
            after.saturating_sub(before) * 1000 / per_second >= 50,
            "the ended child's time is in the tree: {before} -> {after} ticks"
        );
    }

    #[test]
    fn the_tree_is_this_process_and_its_descendants_each_once() {
        let all = [
            stat(1, 0, 1000, 1000),
            stat(10, 1, 5, 10),   // this process
            stat(11, 10, 7, 20),  // its shell
            stat(12, 11, 9, 30),  // a command the shell runs
            stat(13, 1, 100, 99), // a stranger
        ];
        let mut pids: Vec<u32> = tree(10, &all).iter().map(|s| s.pid).collect();
        pids.sort_unstable();
        assert_eq!(pids, [10, 11, 12]);
    }

    #[test]
    fn cpu_is_the_trees_time_over_the_wall_time_between_measurements() {
        let mut sampler = Sampler::new();
        let start = Instant::now();
        let first = sampler.figures(&[stat(10, 1, 100, 2)], start, 100, 4096);
        assert_eq!(
            first,
            ProcessResources::Available {
                cpu_millicores: 0,
                memory_bytes: 8192,
                processes: 1
            }
        );
        // 2 s later the tree used 300 more ticks (3 s of CPU): 1.5 cores.
        let later = sampler.figures(
            &[stat(10, 1, 250, 2), stat(11, 10, 150, 1)],
            start + Duration::from_secs(2),
            100,
            4096,
        );
        assert_eq!(
            later,
            ProcessResources::Available {
                cpu_millicores: 1500,
                memory_bytes: 3 * 4096,
                processes: 2
            }
        );
        // A child that left the tree takes its time with it: never negative.
        let after = sampler.figures(
            &[stat(10, 1, 260, 2)],
            start + Duration::from_secs(3),
            100,
            4096,
        );
        assert!(matches!(
            after,
            ProcessResources::Available {
                cpu_millicores: 0,
                ..
            }
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_process_is_measured_on_linux() {
        let sampled = Sampler::new().sample();
        assert!(
            matches!(sampled, ProcessResources::Available { processes, memory_bytes, .. } if processes >= 1 && memory_bytes > 0),
            "{sampled:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_is_measured_by_its_pid_and_never_as_this_process() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep starts");
        let table = ProcessTable::read().expect("the processes are readable");
        let sampled = Sampler::of_process(child.id()).sample_in(&table);
        child.kill().expect("the child is stopped");
        child.wait().expect("the child is reaped");
        assert!(
            matches!(sampled, ProcessResources::Available { processes: 1, .. }),
            "the tree of a sleeping child is that child alone: {sampled:?}"
        );
    }
}
