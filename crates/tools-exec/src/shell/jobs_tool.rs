// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `jobs`: the session's background commands (`shell` with `background`):
//! list them, show one with the end of its output, wait for one, stop one.
//!
//! Swedish Embedded AB implements solutions for agents that run long work
//! without blocking the people they talk to for its clients. If your team
//! needs expertise in agent process supervision then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use sven_tool_api::{ApprovalPolicy, Tool, ToolCall, ToolCapability, ToolOutput};
use sven_tools_fs::OutputBufferStore;
use tokio::sync::Mutex;

use super::jobs::{JobTable, JobView, Waited};

/// Lines of a job's output a status shows.
const TAIL_LINES: usize = 40;

pub struct JobsTool {
    jobs: Arc<JobTable>,
    buffers: Arc<Mutex<OutputBufferStore>>,
}

impl JobsTool {
    #[must_use]
    pub fn new(jobs: Arc<JobTable>, buffers: Arc<Mutex<OutputBufferStore>>) -> Self {
        Self { jobs, buffers }
    }

    fn line(job: &JobView) -> String {
        let state = match &job.exit {
            None => format!("running for {}s", job.running_for.as_secs()),
            Some(exit) => format!(
                "ended: {} after {}s",
                exit.described,
                exit.elapsed.as_secs()
            ),
        };
        format!(
            "job {} ({state}), buffer {}: {}",
            job.id, job.handle, job.command
        )
    }

    async fn shown(&self, job: &JobView) -> String {
        let tail = self.buffers.lock().await.tail(&job.handle, TAIL_LINES);
        if tail.trim().is_empty() {
            format!("{}\n(no output yet)", Self::line(job))
        } else {
            format!("{}\nLast lines of its output:\n{tail}", Self::line(job))
        }
    }
}

#[async_trait]
impl Tool for JobsTool {
    fn name(&self) -> &str {
        "jobs"
    }
    /// The jobs are the session's, gone when a direct call ends.
    fn needs_session(&self) -> bool {
        true
    }

    fn summary(&self) -> &str {
        "List, show, wait for or stop this session's background commands."
    }

    fn description(&self) -> &str {
        "The commands this session runs in the background (`shell` with background): `list` them, \
         show one with the end of its output (`status`), `wait` for one to end (`timeout_secs`, \
         none for until it ends or the person writes), or `stop` one (kills it and everything it \
         started). You are told when one ends. They end with the session."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["list", "status", "wait", "stop"] },
                "id": { "type": "integer", "description": "The job, for status, wait and stop" },
                "timeout_secs": { "type": "integer", "description": "For wait: seconds at most (default: until it ends)" }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ExecuteShell
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let action = call
            .args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("");
        let id = call
            .args
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|id| u32::try_from(id).ok());
        let no_such =
            |id: u32| ToolOutput::err(&call.id, format!("this session has no background job {id}"));
        match (action, id) {
            ("list", _) => {
                let jobs = self.jobs.list();
                if jobs.is_empty() {
                    return ToolOutput::ok(&call.id, "No background jobs in this session.");
                }
                ToolOutput::ok(
                    &call.id,
                    jobs.iter().map(Self::line).collect::<Vec<_>>().join("\n"),
                )
            }
            ("status", Some(id)) => match self.jobs.get(id) {
                Some(job) => ToolOutput::ok(&call.id, self.shown(&job).await),
                None => no_such(id),
            },
            ("wait", Some(id)) => {
                let limit = call
                    .args
                    .get("timeout_secs")
                    .and_then(Value::as_u64)
                    .filter(|secs| *secs > 0)
                    .map(Duration::from_secs);
                match self.jobs.wait(id, limit).await {
                    Some((job, Waited::PersonWrote)) => ToolOutput::ok(
                        &call.id,
                        format!(
                            "The person wrote while you waited; job {id} runs on, and you are told \
                             when it ends. Answer them first.\n{}",
                            self.shown(&job).await
                        ),
                    ),
                    Some((job, Waited::Ended | Waited::Limit)) => {
                        ToolOutput::ok(&call.id, self.shown(&job).await)
                    }
                    None => no_such(id),
                }
            }
            ("stop", Some(id)) => {
                if self.jobs.get(id).is_none() {
                    return no_such(id);
                }
                if self.jobs.stop(id) {
                    ToolOutput::ok(&call.id, format!("Stopped background job {id}."))
                } else {
                    ToolOutput::ok(&call.id, format!("Background job {id} had already ended."))
                }
            }
            ("status" | "wait" | "stop", None) => {
                ToolOutput::err(&call.id, format!("`{action}` needs the job's `id`"))
            }
            _ => ToolOutput::err(&call.id, "action is one of list, status, wait, stop"),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::ShellTool;

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall {
            id: "c".into(),
            name: name.into(),
            args,
        }
    }

    fn session() -> (ShellTool, JobsTool) {
        let (shell, jobs, _) = session_with_table();
        (shell, jobs)
    }

    fn session_with_table() -> (ShellTool, JobsTool, Arc<JobTable>) {
        let buffers = Arc::new(Mutex::new(OutputBufferStore::default()));
        let jobs = Arc::new(JobTable::new());
        let shell = ShellTool::default()
            .with_buffers(Arc::clone(&buffers), true)
            .with_jobs(Arc::clone(&jobs));
        (shell, JobsTool::new(Arc::clone(&jobs), buffers), jobs)
    }

    /// However slow the machine: a deadline for what must happen, never a
    /// guess at how long it takes.
    const DEADLINE: Duration = Duration::from_secs(60);

    /// The pids a command printed, one per line, once it has printed `count`.
    async fn printed_pids(jobs: &JobsTool, id: u32, count: usize) -> Vec<i32> {
        let deadline = std::time::Instant::now() + DEADLINE;
        while std::time::Instant::now() < deadline {
            let shown = jobs
                .execute(&call("jobs", json!({ "action": "status", "id": id })))
                .await;
            let pids: Vec<i32> = shown
                .content
                .lines()
                .filter_map(|line| line.trim().parse::<i32>().ok())
                .collect();
            if pids.len() >= count {
                return pids;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the command did not print {count} pids");
    }

    /// Whether `pid` has ended: it no longer exists, or it is a zombie that
    /// only waits for its parent to reap it.
    async fn gone(pid: i32) -> bool {
        let deadline = std::time::Instant::now() + DEADLINE;
        while std::time::Instant::now() < deadline {
            // SAFETY: signal 0 only asks whether the process exists.
            if unsafe { libc::kill(pid, 0) } != 0 || zombie(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    /// Linux reports an ended, unreaped process as state `Z`.
    fn zombie(pid: i32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
        })
    }

    /// The agent waits on a server it started and the person writes: the
    /// wait returns at once and says so, so the agent answers them while the
    /// server runs on.
    #[tokio::test]
    async fn a_wait_returns_when_the_person_writes_and_says_the_job_runs_on() {
        let (shell, jobs, table) = session_with_table();
        let out = shell
            .execute(&call(
                "shell",
                json!({ "shell_command": "sleep 300", "background": true }),
            ))
            .await;
        assert!(!out.is_error, "{}", out.content);
        let jobs = Arc::new(jobs);
        let waiting = {
            let jobs = Arc::clone(&jobs);
            tokio::spawn(async move {
                jobs.execute(&call("jobs", json!({ "action": "wait", "id": 1 })))
                    .await
            })
        };
        // The person writes until the wait has heard it, however long the
        // wait takes to start listening; the command itself runs 300 s.
        while !waiting.is_finished() {
            table.person_wrote();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let waited = waiting.await.unwrap();
        assert!(!waited.is_error, "{}", waited.content);
        assert!(
            waited.content.contains("The person wrote") && waited.content.contains("runs on"),
            "{}",
            waited.content
        );
        assert!(table.stop(1));
    }

    /// A background command, and what it started, end with the session that
    /// started it, however long it would have run.
    #[tokio::test]
    async fn a_background_command_and_its_children_end_with_the_session() {
        let (shell, jobs, table) = session_with_table();
        let out = shell
            .execute(&call(
                "shell",
                json!({ "shell_command": "sleep 300 & echo $!; echo $$; wait", "background": true }),
            ))
            .await;
        assert!(!out.is_error, "{}", out.content);
        let pids = printed_pids(&jobs, 1, 2).await;
        drop((shell, jobs, table));
        for pid in pids {
            assert!(gone(pid).await, "process {pid} outlived the session");
        }
    }

    #[tokio::test]
    async fn a_background_command_returns_at_once_and_is_waited_for_with_its_output() {
        let (shell, jobs) = session();
        assert!(shell.parameters_schema()["properties"]["background"].is_object());
        let started = std::time::Instant::now();
        let out = shell
            .execute(&call(
                "shell",
                json!({ "shell_command": "sleep 1; echo built", "background": true }),
            ))
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(
            out.content.contains("Started background job 1"),
            "{}",
            out.content
        );
        assert!(
            started.elapsed() < Duration::from_millis(900),
            "it did not wait for the command"
        );

        let waited = jobs
            .execute(&call("jobs", json!({ "action": "wait", "id": 1 })))
            .await;
        assert!(
            waited.content.contains("ended: exit 0"),
            "{}",
            waited.content
        );
        assert!(waited.content.contains("built"), "{}", waited.content);
        let listed = jobs
            .execute(&call("jobs", json!({ "action": "list" })))
            .await;
        assert!(
            listed.content.contains("job 1 (ended"),
            "{}",
            listed.content
        );
    }

    #[tokio::test]
    async fn a_stopped_background_command_is_killed() {
        let (shell, jobs) = session();
        let out = shell
            .execute(&call(
                "shell",
                json!({ "shell_command": "echo $$; exec sleep 300", "background": true }),
            ))
            .await;
        assert!(!out.is_error, "{}", out.content);
        let [pid] = printed_pids(&jobs, 1, 1).await[..] else {
            panic!("the command printed one pid");
        };
        let stopped = jobs
            .execute(&call("jobs", json!({ "action": "stop", "id": 1 })))
            .await;
        assert!(
            stopped.content.contains("Stopped background job 1"),
            "{}",
            stopped.content
        );
        assert!(gone(pid).await, "the stopped command's process is gone");
        let again = jobs
            .execute(&call("jobs", json!({ "action": "stop", "id": 1 })))
            .await;
        assert!(
            again.content.contains("had already ended"),
            "{}",
            again.content
        );
    }

    #[tokio::test]
    async fn without_a_job_table_nothing_runs_in_the_background() {
        let shell = ShellTool::default();
        assert!(shell.parameters_schema()["properties"]
            .get("background")
            .is_none());
        let out = shell
            .execute(&call(
                "shell",
                json!({ "shell_command": "true", "background": true }),
            ))
            .await;
        assert!(
            out.is_error && out.content.contains("no background commands"),
            "{}",
            out.content
        );
    }
}
