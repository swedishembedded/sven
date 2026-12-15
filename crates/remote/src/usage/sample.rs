// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Reading the load of this machine: CPU from `/proc/stat`, memory from
//! `/proc/meminfo`, storage from `statvfs` of the working directory.
//!
//! All three are readable under the confinement of a folder host (ADR 0008:
//! `/proc` is in its read set, and `statvfs` asks the kernel about a path it
//! already holds), so the sampler runs inside the sandbox it reports from.
//!
//! Swedish Embedded AB implements solutions for showing what an agent's
//! machine has left to give it, for its clients. If your team needs expertise
//! in resource accounting for remote agent hosts then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use sven_control::remote::UsageReport;

/// The CPU time counters of `/proc/stat`, in the kernel's ticks, summed over
/// every core.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct CpuTimes {
    /// Ticks spent working (everything but idle and waiting for I/O).
    busy: u64,
    /// All ticks.
    total: u64,
}

/// What `/proc/stat` says: the counters and how many cores are online.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CpuReading {
    times: CpuTimes,
    online_cores: u64,
}

/// Memory in use and the machine's, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Memory {
    used: u64,
    total: u64,
}

/// The counters and online cores `/proc/stat` holds: its `cpu` row sums every
/// core, and each online core has a `cpuN` row of its own.
pub(super) fn parse_cpu(stat: &str) -> anyhow::Result<CpuReading> {
    let mut summed = None;
    let mut online_cores = 0;
    for line in stat.lines() {
        let mut fields = line.split_whitespace();
        match fields.next() {
            Some("cpu") => {
                let ticks = fields
                    .map(|field| {
                        field
                            .parse::<u64>()
                            .with_context(|| format!("a CPU counter {field:?}"))
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                summed = Some(ticks);
            }
            Some(name)
                if name
                    .strip_prefix("cpu")
                    .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit())) =>
            {
                online_cores += 1;
            }
            _ => {}
        }
    }
    let ticks = summed.context("no cpu row")?;
    // user, nice, system, idle, iowait, irq, softirq, steal. Guest time is
    // already inside user and nice, so it is not added again.
    anyhow::ensure!(ticks.len() >= 4, "a cpu row of {} counters", ticks.len());
    anyhow::ensure!(online_cores > 0, "no core online");
    let counted = &ticks[..ticks.len().min(8)];
    let total: u64 = counted.iter().sum();
    let at = |index: usize| ticks.get(index).copied().unwrap_or(0);
    let idle = at(3) + at(4);
    Ok(CpuReading {
        times: CpuTimes {
            busy: total.saturating_sub(idle),
            total,
        },
        online_cores,
    })
}

/// `MemTotal` and `MemTotal` less `MemAvailable` of `/proc/meminfo`, in bytes.
pub(super) fn parse_memory(meminfo: &str) -> anyhow::Result<Memory> {
    let kib = |name: &str| -> anyhow::Result<u64> {
        let line = meminfo
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .with_context(|| format!("no {name} in meminfo"))?;
        let number = line.split_whitespace().next().unwrap_or_default();
        let kib = number
            .parse::<u64>()
            .with_context(|| format!("{name} is {number:?}"))?;
        Ok(kib.saturating_mul(1024))
    };
    let total = kib("MemTotal")?;
    Ok(Memory {
        used: total.saturating_sub(kib("MemAvailable")?),
        total,
    })
}

/// Thousandths of a core in use between the counters `before` and `after`,
/// never more than the cores there are. Counters that did not move, or went
/// backwards (a core went offline), are no load.
pub(super) fn millicores(before: CpuTimes, after: CpuReading) -> u64 {
    let total = after.times.total.saturating_sub(before.total);
    let busy = after.times.busy.saturating_sub(before.busy);
    if total == 0 {
        return 0;
    }
    let capacity = u128::from(after.online_cores) * 1000;
    let in_use = (u128::from(busy) * capacity + u128::from(total) / 2) / u128::from(total);
    u64::try_from(in_use.min(capacity)).unwrap_or(u64::MAX)
}

/// Storage in use and the size of the filesystem `path` is on.
pub(super) fn disk(path: &Path) -> anyhow::Result<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt as _;
    let path =
        std::ffi::CString::new(path.as_os_str().as_bytes()).context("a path with a NUL in it")?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `path` is a NUL-terminated string that outlives the call, and
    // `stat` is writable memory of the size the call fills.
    let status = unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) };
    if status != 0 {
        return Err(std::io::Error::last_os_error()).context("statvfs of the working directory");
    }
    // SAFETY: the call succeeded, so it filled the structure.
    let stat = unsafe { stat.assume_init() };
    // The field widths differ between targets.
    #[allow(clippy::unnecessary_cast)]
    let (blocks, free, unit) = (
        stat.f_blocks as u64,
        stat.f_bfree as u64,
        stat.f_frsize as u64,
    );
    Ok((
        blocks.saturating_sub(free).saturating_mul(unit),
        blocks.saturating_mul(unit),
    ))
}

/// Reads the machine's load, remembering the CPU counters so each report
/// averages over the time since the one before.
pub(crate) struct Sampler {
    proc_root: PathBuf,
    working_dir: PathBuf,
    /// The counters at the last reading: what the next sample averages from.
    previous: Option<CpuTimes>,
}

impl Sampler {
    /// A sampler of this machine, its storage that of `working_dir`, with
    /// the CPU counters read now as the baseline.
    pub(crate) fn new(working_dir: &Path) -> Self {
        Self::reading(Path::new("/proc"), working_dir)
    }

    /// Takes the baseline the first sample averages from.
    fn reading(proc_root: &Path, working_dir: &Path) -> Self {
        let previous = std::fs::read_to_string(proc_root.join("stat"))
            .ok()
            .and_then(|stat| parse_cpu(&stat).ok())
            .map(|cpu| cpu.times);
        Self {
            proc_root: proc_root.to_path_buf(),
            working_dir: working_dir.to_path_buf(),
            previous,
        }
    }

    /// The load now, its CPU averaged since the reading before.
    ///
    /// # Errors
    ///
    /// A source cannot be read or is not in the form the kernel writes it,
    /// or there is no earlier CPU reading yet (this one becomes it).
    pub(crate) fn sample(&mut self) -> anyhow::Result<UsageReport> {
        let read = |name: &str| {
            let path = self.proc_root.join(name);
            std::fs::read_to_string(&path).with_context(|| path.display().to_string())
        };
        let cpu = parse_cpu(&read("stat")?)?;
        let memory = parse_memory(&read("meminfo")?)?;
        let (disk_used_bytes, disk_capacity_bytes) = disk(&self.working_dir)?;
        let previous = self.previous.replace(cpu.times);
        let previous = previous.context("no earlier CPU reading to average from yet")?;
        let cpu_millicores = millicores(previous, cpu);
        Ok(UsageReport {
            cpu_millicores,
            cpu_capacity_millicores: cpu.online_cores * 1000,
            memory_bytes: memory.used,
            memory_capacity_bytes: memory.total,
            disk_used_bytes,
            disk_capacity_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kernel's `/proc/stat` with two cores online: ticks of user, nice,
    /// system, idle, iowait, irq, softirq, steal, guest, guest_nice.
    fn stat(cpu: [u64; 10], core0: [u64; 10], core1: [u64; 10]) -> String {
        let row = |name: &str, t: [u64; 10]| {
            let t = t.map(|n| n.to_string()).join(" ");
            format!("{name} {t}\n")
        };
        format!(
            "{}{}{}intr 1 2 3\nctxt 4\nbtime 5\n",
            row("cpu ", cpu),
            row("cpu0", core0),
            row("cpu1", core1)
        )
    }

    /// Two cores, 1000 ticks each since boot, 200 of them busy.
    const BOOT: [u64; 10] = [100, 0, 100, 1600, 200, 0, 0, 0, 0, 0];

    fn at_boot() -> CpuReading {
        parse_cpu(&stat([200, 0, 200, 3200, 400, 0, 0, 0, 0, 0], BOOT, BOOT)).unwrap()
    }

    #[test]
    fn the_cores_online_and_the_ticks_are_read_from_proc_stat() {
        let reading = at_boot();
        assert_eq!(reading.online_cores, 2);
        // Idle and waiting for I/O are not work; the guest columns are
        // already inside user and nice.
        assert_eq!(
            reading.times,
            CpuTimes {
                busy: 400,
                total: 4000
            }
        );
    }

    #[test]
    fn a_cpu_that_is_half_busy_between_two_samples_is_half_its_cores() {
        let before = at_boot();
        // 1000 more ticks on each of two cores: 1000 busy, 1000 idle.
        let after =
            parse_cpu(&stat([1200, 0, 1200, 5200, 400, 0, 0, 0, 0, 0], BOOT, BOOT)).unwrap();
        // 2000 busy of 4000: one core of two.
        assert_eq!(millicores(before.times, after), 1000);
    }

    #[test]
    fn a_busy_machine_never_reports_more_than_it_has() {
        let before = at_boot();
        let all_busy =
            parse_cpu(&stat([5200, 0, 200, 3200, 400, 0, 0, 0, 0, 0], BOOT, BOOT)).unwrap();
        assert_eq!(millicores(before.times, all_busy), 2000);
    }

    #[test]
    fn counters_that_did_not_move_are_no_load() {
        let reading = at_boot();
        assert_eq!(millicores(reading.times, reading), 0);
    }

    #[test]
    fn a_stat_without_cores_is_refused() {
        assert!(parse_cpu("intr 1 2 3\n").is_err());
        assert!(
            parse_cpu("cpu  1 2 3 4\ncpu0 1 2 3 4\n").is_ok(),
            "older kernels write four"
        );
        assert!(parse_cpu("cpu  1 2\ncpu0 1 2\n").is_err());
    }

    #[test]
    fn memory_in_use_is_what_is_not_available() {
        let memory = parse_memory(
            "MemTotal:       16000000 kB\nMemFree:         1000000 kB\n\
             MemAvailable:   10000000 kB\nBuffers: 5 kB\n",
        )
        .unwrap();
        assert_eq!(memory.total, 16_000_000 * 1024);
        assert_eq!(memory.used, 6_000_000 * 1024);
        assert!(parse_memory("MemTotal: 1 kB\n").is_err());
        assert!(parse_memory("MemTotal: x kB\nMemAvailable: 1 kB\n").is_err());
    }

    #[test]
    fn storage_is_that_of_the_filesystem_the_directory_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let (used, capacity) = disk(dir.path()).unwrap();
        assert!(capacity > 0 && used <= capacity, "{used} of {capacity}");
        assert!(disk(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn a_sampler_reports_each_sample_against_the_one_before() {
        let proc = tempfile::tempdir().unwrap();
        let write = |stat_text: String| {
            std::fs::write(proc.path().join("stat"), stat_text).unwrap();
        };
        std::fs::write(
            proc.path().join("meminfo"),
            "MemTotal: 8000 kB\nMemAvailable: 6000 kB\n",
        )
        .unwrap();
        let work = tempfile::tempdir().unwrap();
        // The baseline is read when the sampler starts: the first report
        // averages from there, never from the machine's boot.
        write(stat([200, 0, 200, 3200, 400, 0, 0, 0, 0, 0], BOOT, BOOT));
        let mut sampler = Sampler::reading(proc.path(), work.path());

        write(stat([1200, 0, 1200, 5200, 400, 0, 0, 0, 0, 0], BOOT, BOOT));
        let first = sampler.sample().unwrap();
        assert_eq!(first.cpu_millicores, 1000, "since the baseline");
        assert_eq!(first.cpu_capacity_millicores, 2000);
        assert_eq!(first.memory_bytes, 2000 * 1024);
        assert_eq!(first.memory_capacity_bytes, 8000 * 1024);
        assert!(first.disk_capacity_bytes >= first.disk_used_bytes);

        write(stat([1200, 0, 3200, 5200, 400, 0, 0, 0, 0, 0], BOOT, BOOT));
        assert_eq!(
            sampler.sample().unwrap().cpu_millicores,
            2000,
            "since the first"
        );
    }

    #[test]
    fn a_source_that_cannot_be_read_is_an_error_not_a_zero() {
        let proc = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        assert!(Sampler::reading(proc.path(), work.path()).sample().is_err());
    }

    /// With no baseline to average from (the counters could not be read when
    /// the sampler started) the first sample is taken as the baseline and
    /// reports nothing: it never averages since boot.
    #[test]
    fn a_sampler_without_a_baseline_takes_one_instead_of_averaging_since_boot() {
        let proc = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let mut sampler = Sampler::reading(proc.path(), work.path());
        std::fs::write(
            proc.path().join("meminfo"),
            "MemTotal: 8000 kB\nMemAvailable: 6000 kB\n",
        )
        .unwrap();
        let write = |text: String| std::fs::write(proc.path().join("stat"), text).unwrap();
        write(stat([200, 0, 200, 3200, 400, 0, 0, 0, 0, 0], BOOT, BOOT));
        assert!(sampler.sample().is_err());
        write(stat([1200, 0, 1200, 5200, 400, 0, 0, 0, 0, 0], BOOT, BOOT));
        assert_eq!(sampler.sample().unwrap().cpu_millicores, 1000);
    }

    /// ADR 0008: a folder host's reach holds `/proc` (read) and its working
    /// directory, which is all the sampler touches. Landlock confines the
    /// thread that asks, so the confined side runs on a thread of its own.
    #[test]
    fn the_sampler_works_inside_the_confinement_of_a_folder_host() {
        let work = tempfile::tempdir().unwrap();
        let working_dir = work.path().canonicalize().unwrap();
        let reach = crate::sandbox::folder::FolderReach {
            working_dir: working_dir.clone(),
            ..Default::default()
        };
        // A write outside the reach is refused, so the confinement holds.
        let outside = std::env::temp_dir().join("sven-usage-outside-the-reach");
        let report = std::thread::spawn(move || {
            reach.confine().expect("this kernel confines");
            assert!(std::fs::write(&outside, "x").is_err());
            let mut sampler = Sampler::new(&working_dir);
            sampler.sample().and_then(|_| sampler.sample())
        })
        .join()
        .expect("the confined side holds")
        .expect("the load is readable under the confinement");
        assert!(report.cpu_capacity_millicores >= 1000);
        assert!(report.memory_capacity_bytes > 0 && report.disk_capacity_bytes > 0);
    }
}
