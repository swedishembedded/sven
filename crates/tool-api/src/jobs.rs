// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A session's background commands (`shell` with `background`): the table
//! that runs them as jobs the session owns, and their ends as whoever runs
//! the session hears them ([`JobEnds`]), to tell the agent and to wake a
//! conversation nobody is typing in. The session's owner holds the table, so
//! a rebuild of its tools (another model) leaves its jobs running; dropping
//! the table kills every job it still runs, so none outlives the session.
//!
//! Swedish Embedded AB implements solutions for agents that run long work
//! without blocking the people they talk to for its clients. If your team
//! needs expertise in agent process supervision then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::Arc;
use std::time::Duration;

/// How a background command ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobExit {
    /// As a command's result says it: "exit 0", "killed by signal 9",
    /// "stopped", ...
    pub described: String,
    /// It failed (a non-zero exit, a signal, an error, stopped).
    pub failed: bool,
    pub elapsed: Duration,
}

/// A background command ended, by itself or stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobEnded {
    pub id: u32,
    pub command: String,
    /// The buffer holding its output.
    pub handle: String,
    pub exit: JobExit,
}

impl JobEnded {
    /// What the agent is told.
    #[must_use]
    pub fn notice_text(&self) -> String {
        format!(
            "Background job {} ended ({}, after {}s): {}\nIts output is in buffer {}; `jobs` with \
             action status shows the end of it.",
            self.id,
            self.exit.described,
            self.exit.elapsed.as_secs(),
            self.command,
            self.handle
        )
    }
}

/// Hears every background command of a session that ends. Cloned with the
/// session's context.
#[derive(Clone)]
pub struct JobEnds(pub Arc<dyn Fn(JobEnded) + Send + Sync>);

impl std::fmt::Debug for JobEnds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JobEnds")
    }
}

// ─── The table (native builds: it runs commands and waits with a clock) ─────

#[cfg(not(target_arch = "wasm32"))]
pub use table::*;

#[cfg(not(target_arch = "wasm32"))]
mod table {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use tokio::sync::watch;
    use tokio::task::JoinHandle;

    use super::{JobEnded, JobEnds, JobExit};

    /// The most background commands one session runs at once.
    pub const MAX_RUNNING_JOBS: usize = 8;
    /// The most ended jobs one session remembers, newest kept.
    const MAX_ENDED_JOBS: usize = 32;

    /// What a listing shows of one job.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct JobView {
        pub id: u32,
        pub command: String,
        pub handle: String,
        pub running_for: Duration,
        /// `None` while it runs.
        pub exit: Option<JobExit>,
    }

    struct Job {
        command: String,
        handle: String,
        started: Instant,
        /// Set once, when it ends: by its own end or by [`JobTable::stop`].
        ended: Arc<watch::Sender<Option<JobExit>>>,
        task: JoinHandle<()>,
    }

    #[derive(Default)]
    struct Inner {
        next: u32,
        jobs: BTreeMap<u32, Job>,
    }

    /// One session's background commands.
    pub struct JobTable {
        inner: Mutex<Inner>,
        /// Told of every job that ends; none when nobody listens.
        ended: Option<JobEnds>,
    }

    impl JobTable {
        /// A table that tells nobody when a job ends: the agent learns it by
        /// asking (`jobs`).
        #[must_use]
        pub fn new() -> Self {
            Self {
                inner: Mutex::default(),
                ended: None,
            }
        }

        /// A table that tells `ended` of every job that ends.
        #[must_use]
        pub fn telling(ended: JobEnds) -> Self {
            Self {
                inner: Mutex::default(),
                ended: Some(ended),
            }
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
            self.inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        /// How many of its jobs still run.
        #[must_use]
        pub fn running(&self) -> usize {
            self.lock()
                .jobs
                .values()
                .filter(|job| job.ended.borrow().is_none())
                .count()
        }

        /// Room for another running job, or why not.
        ///
        /// # Errors
        ///
        /// [`MAX_RUNNING_JOBS`] already run.
        pub fn admit(&self) -> Result<(), String> {
            if self.running() >= MAX_RUNNING_JOBS {
                return Err(format!(
                "{MAX_RUNNING_JOBS} background jobs already run in this session; wait for one or \
                 stop one (`jobs`) first"
            ));
            }
            Ok(())
        }

        /// Runs `work` (the command `command`, writing to buffer `handle`) as a
        /// new job; its id. `work` resolves to how it ended; dropping it kills
        /// the command.
        pub fn start<F>(self: &Arc<Self>, command: String, handle: String, work: F) -> u32
        where
            F: std::future::Future<Output = JobExit> + Send + 'static,
        {
            let ended = Arc::new(watch::Sender::new(None));
            let mut inner = self.lock();
            inner.next += 1;
            let id = inner.next;
            let table = Arc::downgrade(self);
            let set = Arc::clone(&ended);
            let task = tokio::spawn(async move {
                let exit = work.await;
                if let Some(table) = table.upgrade() {
                    table.ended(id, &set, exit);
                }
            });
            inner.jobs.insert(
                id,
                Job {
                    command,
                    handle,
                    started: Instant::now(),
                    ended,
                    task,
                },
            );
            id
        }

        /// Records how job `id` ended, once, and tells whoever listens.
        fn ended(&self, id: u32, set: &watch::Sender<Option<JobExit>>, exit: JobExit) {
            let first = set.send_if_modified(|now| {
                if now.is_some() {
                    return false;
                }
                *now = Some(exit.clone());
                true
            });
            if !first {
                return;
            }
            let told = self.lock().jobs.get(&id).map(|job| JobEnded {
                id,
                command: job.command.clone(),
                handle: job.handle.clone(),
                exit,
            });
            if let (Some(tell), Some(told)) = (&self.ended, told) {
                (tell.0)(told);
            }
            self.forget_old();
        }

        /// Keeps at most [`MAX_ENDED_JOBS`] ended jobs, newest.
        fn forget_old(&self) {
            let mut inner = self.lock();
            let ended: Vec<u32> = inner
                .jobs
                .iter()
                .filter(|(_, job)| job.ended.borrow().is_some())
                .map(|(id, _)| *id)
                .collect();
            for id in ended
                .iter()
                .take(ended.len().saturating_sub(MAX_ENDED_JOBS))
            {
                inner.jobs.remove(id);
            }
        }

        fn view(id: u32, job: &Job) -> JobView {
            let exit = job.ended.borrow().clone();
            JobView {
                id,
                command: job.command.clone(),
                handle: job.handle.clone(),
                running_for: exit
                    .as_ref()
                    .map_or_else(|| job.started.elapsed(), |e| e.elapsed),
                exit,
            }
        }

        /// Every job this session remembers, oldest first.
        #[must_use]
        pub fn list(&self) -> Vec<JobView> {
            self.lock()
                .jobs
                .iter()
                .map(|(id, job)| Self::view(*id, job))
                .collect()
        }

        /// Job `id`, if this session has it.
        #[must_use]
        pub fn get(&self, id: u32) -> Option<JobView> {
            self.lock().jobs.get(&id).map(|job| Self::view(id, job))
        }

        /// Waits up to `limit` (`None`: until it ends) for job `id` to end; the
        /// job as it then is, `None` when this session has no such job.
        pub async fn wait(&self, id: u32, limit: Option<Duration>) -> Option<JobView> {
            let mut ended = self.lock().jobs.get(&id)?.ended.subscribe();
            let until_ended = async {
                let _ = ended.wait_for(Option::is_some).await;
            };
            match limit {
                Some(limit) => {
                    let _ = tokio::time::timeout(limit, until_ended).await;
                }
                None => until_ended.await,
            }
            self.get(id)
        }

        /// Stops job `id` (kills its process group); whether it was running.
        #[must_use]
        pub fn stop(&self, id: u32) -> bool {
            let (set, started) = {
                let inner = self.lock();
                let Some(job) = inner.jobs.get(&id) else {
                    return false;
                };
                if job.ended.borrow().is_some() {
                    return false;
                }
                job.task.abort();
                (Arc::clone(&job.ended), job.started)
            };
            self.ended(
                id,
                &set,
                JobExit {
                    described: "stopped".into(),
                    failed: true,
                    elapsed: started.elapsed(),
                },
            );
            true
        }
    }

    impl std::fmt::Debug for JobTable {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("JobTable")
                .field("jobs", &self.lock().jobs.len())
                .finish()
        }
    }

    impl Default for JobTable {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Drop for JobTable {
        /// The session ends: every job it still runs is killed with it.
        fn drop(&mut self) {
            for job in self.lock().jobs.values() {
                job.task.abort();
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        async fn quick(millis: u64, failed: bool) -> JobExit {
            tokio::time::sleep(Duration::from_millis(millis)).await;
            JobExit {
                described: if failed {
                    "exit 1".into()
                } else {
                    "exit 0".into()
                },
                failed,
                elapsed: Duration::from_millis(millis),
            }
        }

        #[tokio::test]
        async fn a_job_runs_on_is_waited_for_and_its_end_is_told() {
            let (tx, mut told) = tokio::sync::mpsc::unbounded_channel();
            let table = Arc::new(JobTable::telling(JobEnds(Arc::new(move |ended| {
                let _ = tx.send(ended);
            }))));
            let id = table.start("make".into(), "buf-1".into(), quick(50, false));
            assert!(table.get(id).unwrap().exit.is_none(), "it runs on");
            assert_eq!(table.running(), 1);
            let ended = table.wait(id, None).await.unwrap();
            assert_eq!(
                ended.exit.as_ref().map(|e| e.described.as_str()),
                Some("exit 0")
            );
            assert_eq!(table.running(), 0, "an ended job no longer runs");
            let notice = told.recv().await.unwrap();
            assert_eq!((notice.id, notice.handle.as_str()), (id, "buf-1"));
            assert!(
                notice
                    .notice_text()
                    .contains("Background job 1 ended (exit 0"),
                "{}",
                notice.notice_text()
            );
            assert!(table.wait(99, None).await.is_none(), "no such job");
        }

        #[tokio::test]
        async fn a_wait_with_a_limit_returns_while_the_job_still_runs() {
            let table = Arc::new(JobTable::new());
            let id = table.start("sleep".into(), "b".into(), quick(5_000, false));
            let seen = table
                .wait(id, Some(Duration::from_millis(20)))
                .await
                .unwrap();
            assert!(seen.exit.is_none());
            assert!(table.stop(id), "it was running");
            assert!(!table.stop(id), "a stopped job is no longer running");
            let stopped = table.wait(id, None).await.unwrap();
            assert_eq!(
                stopped.exit.map(|e| e.described),
                Some("stopped".into()),
                "a wait on it returns"
            );
        }

        #[tokio::test]
        async fn a_job_still_running_when_the_session_ends_is_killed() {
            struct Dropped(Arc<std::sync::atomic::AtomicBool>);
            impl Drop for Dropped {
                fn drop(&mut self) {
                    self.0.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let table = Arc::new(JobTable::new());
            let guard = Dropped(killed.clone());
            table.start("server".into(), "b".into(), async move {
                let _guard = guard;
                std::future::pending::<JobExit>().await
            });
            drop(table);
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(
                killed.load(std::sync::atomic::Ordering::SeqCst),
                "the session's end kills it"
            );
        }

        #[tokio::test]
        async fn a_stopped_or_dropped_job_is_killed_and_no_more_than_the_cap_run() {
            struct Dropped(Arc<std::sync::atomic::AtomicBool>);
            impl Drop for Dropped {
                fn drop(&mut self) {
                    self.0.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let table = Arc::new(JobTable::new());
            let guard = Dropped(killed.clone());
            let id = table.start("server".into(), "b".into(), async move {
                let _guard = guard;
                std::future::pending::<JobExit>().await
            });
            for _ in 1..MAX_RUNNING_JOBS {
                table.start("x".into(), "b".into(), std::future::pending());
            }
            assert!(table.admit().is_err(), "the cap is reached");
            assert!(table.stop(id));
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(
                killed.load(std::sync::atomic::Ordering::SeqCst),
                "stopping drops the command's work"
            );
            assert!(table.admit().is_ok(), "a stopped job frees its place");
            drop(table);
        }
    }
}
