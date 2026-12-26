// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for token-efficient, bounded
// command execution for LLM agents for its clients. If your team needs
// expertise in running build and test commands for agents then you can
// procure our services by sending an email to info@swedishembedded.com.
use async_trait::async_trait;
use serde_json::{json, Value};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use sven_process::Command;
use tokio::sync::Mutex;

use sven_hsm::ToolCapability;
use sven_journal::CommandOutputs;

use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{OutputCategory, Tool, ToolCall, ToolDisplay, ToolOutput};
use sven_tool_api::PathScope;
use sven_tool_registry::ToolPolicy;
use sven_tools_fs::{BufferSource, OutputBufferStore};
use sven_vocab::OutputCut;

use super::capture::{run_child, Exit, Sink};
use super::render::{
    left_output_out, render, BufferAccess, Captured, Footer, Limits, OutputMode,
    DEFAULT_VISIBLE_BYTES, DEFAULT_VISIBLE_LINES, MAX_VISIBLE_BYTES, MAX_VISIBLE_LINES,
};
use super::whole::{cut_with_whole, WholeOutput};

/// The ceiling on a call's `timeout_secs` unless `tools.max_timeout_secs`
/// sets one: none. A command runs until it ends, or until the person stops
/// it (a served session stops one call alone; a terminal has Ctrl-C), or
/// until the limit a call or the configuration asks for. A build, a test
/// suite or a long download is not killed by sven's own clock.
pub const DEFAULT_MAX_TIMEOUT_SECS: u64 = 0;

/// Bytes of one command's output the session keeps for `buf_read`/`buf_grep`
/// unless [`ShellTool::capture_quota_bytes`] says otherwise.
pub const DEFAULT_CAPTURE_QUOTA_BYTES: usize = sven_tools_fs::DEFAULT_CAPTURE_QUOTA_BYTES;

/// Settings of every command, so a command that expects a person at the
/// other end (a pager, a credential prompt, an editor, colour codes) neither
/// hangs nor spends tokens on escape sequences.
const NON_INTERACTIVE_ENV: [(&str, &str); 6] = [
    ("CI", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("PAGER", "cat"),
    ("GIT_PAGER", "cat"),
    ("GIT_EDITOR", "true"),
    ("NO_COLOR", "1"),
];

/// Why a launcher and a confinement cannot both be set.
pub const LAUNCHER_WITH_CONFINEMENT: &str =
    "tools.launcher and tools.confine are mutually exclusive: a launcher runs commands in the \
     application's own sandbox, and confining the launcher would confine the sandbox manager, \
     not the command";

/// Built-in tool that runs a shell command.
pub struct ShellTool {
    /// Wall time a command gets when the call names none.
    pub timeout_secs: u64,
    /// Longest wall time a call may ask for; a larger request is cut to it.
    pub max_timeout_secs: u64,
    /// Where a command starts when it names no `workdir` (the root, when
    /// confined), and the root a named `workdir` must stay inside. It does not
    /// confine what the command itself does: a shell can reach any path the
    /// process can.
    pub scope: PathScope,
    /// `tools.deny_patterns`: a command matching one is refused and never
    /// runs, whoever approved it.
    pub policy: Arc<ToolPolicy>,
    /// The session's output buffers. Every command's whole output is kept
    /// here under a handle, so the model can fetch what its result left out.
    /// One store per session: a handle is meaningless in another session.
    pub buffers: Arc<Mutex<OutputBufferStore>>,
    /// Bytes of one command's output kept in its buffer; the rest is counted
    /// and drained but not retained.
    pub capture_quota_bytes: usize,
    /// Bytes a result may carry, footer included, when the call does not ask
    /// for more lines than the default; never above 64 KiB.
    pub visible_bytes: usize,
    /// Whether the session has a way to read a buffer (the `task` tool's
    /// `read` and `grep` actions). Only then does a result name its buffer
    /// and say how to read it.
    pub buffers_readable: bool,
    /// Directories that go first on the `PATH` of every command, so a
    /// program that lives only there is found by its bare name. Set by the
    /// host that brought the programs, never read from a configuration file.
    pub path_prefix: Vec<std::path::PathBuf>,
    /// When set, every command runs inside a kernel confinement that reaches
    /// only these directories and no network, and is refused where the
    /// kernel cannot enforce it. Set by the host that runs untrusted
    /// commands beside trusted work, never read from a configuration file.
    pub confine: Option<crate::confine::CommandConfinement>,
    /// `[program, args...]`: every command is started as `program args...
    /// bash -c <command>`, in the call's working directory, instead of as
    /// `bash -c <command>`; the exit status is the launcher's. It is how an
    /// application runs commands in its own sandbox. Set by the host, never
    /// read from a configuration file, and refused together with
    /// [`Self::confine`]: Landlock on the launcher would confine the sandbox
    /// manager, not the command.
    pub launcher: Option<Vec<String>>,
    /// The `TMPDIR` of every command: the session's scratch directory, so
    /// temporary files stay the session's own instead of the shared `/tmp`.
    /// A [`Self::confine`] sets its own and wins.
    pub tmpdir: Option<std::path::PathBuf>,
    /// The session's background commands (`background: true`); `None`
    /// offers none.
    pub jobs: Option<Arc<super::jobs::JobTable>>,
    /// Where the conversation's journal keeps the whole output of every
    /// command, whatever its length; `None` where there is no journal.
    /// Nothing the model sees depends on it.
    pub outputs: Option<CommandOutputs>,
}

impl ShellTool {
    /// Keep the whole output of every command in the conversation's journal.
    #[must_use]
    pub fn with_outputs(mut self, outputs: Option<CommandOutputs>) -> Self {
        self.outputs = outputs;
        self
    }

    /// Offer `background: true`, running such commands as jobs of `jobs`.
    #[must_use]
    pub fn with_jobs(mut self, jobs: Arc<super::jobs::JobTable>) -> Self {
        self.jobs = Some(jobs);
        self
    }

    /// The seconds a call may run before it is killed, `None` for no limit:
    /// what the call asks for, else the configured default; `0` asks for
    /// none, and a configured ceiling (`max_timeout_secs`, `0` for none)
    /// bounds both.
    #[must_use]
    pub fn limit_for(&self, requested: Option<u64>) -> Option<u64> {
        let asked = requested.unwrap_or(self.timeout_secs);
        match (asked, self.max_timeout_secs) {
            (0, 0) => None,
            (0, ceiling) => Some(ceiling),
            (asked, 0) => Some(asked),
            (asked, ceiling) => Some(asked.min(ceiling)),
        }
    }
}

impl Default for ShellTool {
    fn default() -> Self {
        Self {
            timeout_secs: 0,
            max_timeout_secs: DEFAULT_MAX_TIMEOUT_SECS,
            scope: PathScope::default(),
            policy: Arc::default(),
            buffers: Arc::default(),
            capture_quota_bytes: DEFAULT_CAPTURE_QUOTA_BYTES,
            visible_bytes: DEFAULT_VISIBLE_BYTES,
            buffers_readable: false,
            path_prefix: Vec::new(),
            confine: None,
            launcher: None,
            tmpdir: None,
            jobs: None,
            outputs: None,
        }
    }
}

impl ShellTool {
    /// This tool, handing `dir` to every command as its `TMPDIR`.
    #[must_use]
    pub fn with_tmpdir(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.tmpdir = dir;
        self
    }

    /// Keep this tool's output in a session's `buffers`. `readable` says the
    /// session can read a buffer back (the `task` tool's `read` and `grep`
    /// actions), so a result names its buffer and how to read it.
    #[must_use]
    pub fn with_buffers(mut self, buffers: Arc<Mutex<OutputBufferStore>>, readable: bool) -> Self {
        self.buffers = buffers;
        self.buffers_readable = readable;
        self
    }

    /// How much of the output `call` asks to see.
    fn limits(&self, call: &ToolCall) -> Result<Limits, String> {
        let mode = match call.args.get("output_mode").and_then(Value::as_str) {
            None => OutputMode::Auto,
            Some(name) => OutputMode::parse(name).ok_or_else(|| {
                format!(
                    "unknown output_mode '{name}': use one of {}",
                    OutputMode::NAMES
                )
            })?,
        };
        let asked = call.args.get("max_lines").and_then(Value::as_u64);
        let lines = asked.map_or(DEFAULT_VISIBLE_LINES, |n| {
            usize::try_from(n)
                .unwrap_or(usize::MAX)
                .clamp(1, MAX_VISIBLE_LINES)
        });
        // Asking for more lines than the default is asking to spend more
        // tokens, so the byte budget grows with it; otherwise 1,000 lines
        // would be cut back to a few dozen.
        let bytes = if lines > DEFAULT_VISIBLE_LINES {
            MAX_VISIBLE_BYTES
        } else {
            self.visible_bytes.clamp(1024, MAX_VISIBLE_BYTES)
        };
        Ok(Limits { lines, bytes, mode })
    }

    /// Run `command` and return how it ended; its output goes to `sink`.
    async fn spawn_and_capture(
        &self,
        command: &str,
        workdir: Option<&std::path::Path>,
        timeout: Option<Duration>,
        sink: &Sink,
    ) -> Result<super::capture::Outcome, String> {
        let child = self.spawn_child(command, workdir, sink).await?;
        Ok(run_child(child, timeout, sink).await)
    }

    /// Starts `command` isolated from the terminal, in a process group of
    /// its own, its output piped for [`run_child`] to capture into `sink`.
    async fn spawn_child(
        &self,
        command: &str,
        workdir: Option<&std::path::Path>,
        sink: &Sink,
    ) -> Result<sven_process::Child, String> {
        // On Unix/macOS: bash -c <command>
        // On Windows:    cmd /C <command>  (PowerShell is too verbose for tool use)
        #[cfg(unix)]
        let mut cmd = match &self.launcher {
            None => {
                let mut c = Command::new("bash");
                c.arg("-c").arg(command);
                c
            }
            Some(_) if self.confine.is_some() => return Err(LAUNCHER_WITH_CONFINEMENT.into()),
            Some(launcher) => {
                let (program, args) = launcher
                    .split_first()
                    .ok_or("the command launcher names no program")?;
                let mut c = Command::new(program);
                c.args(args).args(["bash", "-c", command]);
                c
            }
        };
        #[cfg(windows)]
        let mut cmd = {
            if self.launcher.is_some() {
                return Err("tools.launcher is not supported on Windows".into());
            }
            let mut c = Command::new("cmd");
            c.args(["/C", command]);
            c
        };

        // Isolate the subprocess from the TUI's terminal.
        //
        // `stdin(Stdio::null())` prevents the subprocess (and any programs it
        // spawns) from accessing the controlling terminal via fd 0.  Most
        // terminal-manipulation code calls `isatty(0)` first; with stdin
        // pointing at /dev/null that returns false and the code is skipped.
        // This is the primary defence against terminal-mode corruption (raw
        // mode being disabled, mouse-reporting strings appearing as text, etc.)
        // A command that reads stdin sees end of file at once.
        //
        // `sven_process::Command` starts the shell in a session of its own:
        // it has no controlling terminal, so a subprocess cannot open
        // /dev/tty (bypassing these redirects) and send escape sequences
        // that corrupt the TUI, and the session is a process group that ends
        // with the call (a timeout, a cancelled turn) unless the command
        // ended by itself first. So a command's own children do not outlive
        // the call and keep touching the terminal or the workspace.
        if let Some(confinement) = &self.confine {
            confinement.restrict(cmd.as_std_mut())?;
        }
        cmd.stdin(Stdio::null());
        cmd.envs(NON_INTERACTIVE_ENV);
        if let Some(path) = crate::search_path::with_prefix(&self.path_prefix)? {
            cmd.env("PATH", path);
        }
        if let (None, Some(tmp)) = (&self.confine, &self.tmpdir) {
            cmd.env("TMPDIR", tmp);
        }
        if let Some(wd) = workdir {
            cmd.current_dir(wd);
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = cmd.spawn().map_err(|e| format!("spawn error: {e}"))?;
        if let Some(pid) = child.id() {
            self.buffers.lock().await.set_pid(&sink.handle, pid);
        }
        Ok(child)
    }

    /// Starts `command` as a background job writing to `sink`; what the
    /// agent is told at once.
    async fn start_job(
        &self,
        jobs: &Arc<super::jobs::JobTable>,
        command: &str,
        workdir: Option<&std::path::Path>,
        sink: Sink,
    ) -> Result<String, String> {
        jobs.admit()?;
        let child = self.spawn_child(command, workdir, &sink).await?;
        let handle = sink.handle.clone();
        let id = jobs.start(command.to_owned(), handle.clone(), async move {
            let outcome = run_child(child, None, &sink).await;
            let mut store = sink.store.lock().await;
            let failed = !matches!(outcome.exit, Exit::Code(0));
            match &outcome.exit {
                Exit::Code(code) => store.finish(&sink.handle, *code),
                other => store.fail(&sink.handle, other.describe()),
            }
            super::jobs::JobExit {
                described: match &outcome.exit {
                    Exit::Code(code) => format!("exit {code}"),
                    other => other.describe(),
                },
                failed,
                elapsed: outcome.elapsed,
            }
        });
        Ok(format!(
            "Started background job {id}: {command}\nIt runs on while the conversation goes on; \
             its output is kept in buffer {handle}. You are told when it ends. `jobs` lists, \
             shows (status), waits for (wait) or stops (stop) it."
        ))
    }

    /// What the buffer `handle` holds, for rendering `limits.lines` of it.
    async fn captured(&self, handle: &str, lines: usize) -> Captured {
        let store = self.buffers.lock().await;
        let meta = store.metadata(handle);
        Captured {
            head: store.lines(handle, 0, lines).unwrap_or_default(),
            tail: store.tail_lines(handle, lines).unwrap_or_default(),
            observed_lines: meta.as_ref().map_or(0, |m| m.observed_lines),
            retained_lines: meta.as_ref().map_or(0, |m| m.total_lines),
            observed_bytes: meta.as_ref().map_or(0, |m| m.observed_bytes),
            retained_bytes: meta.as_ref().map_or(0, |m| m.total_bytes),
        }
    }
}

#[async_trait]
impl Tool for ShellTool {
    fn name(&self) -> &str {
        "shell"
    }

    fn summary(&self) -> &str {
        "Run a shell command and return its output: build, test, git, file and process work."
    }

    fn description(&self) -> &str {
        "Run a non-interactive shell command (bash; cmd.exe on Windows); stdin is empty,\n\
         so prompts fail. Shows the first 20 and last 60 lines, then the exit code; the\n\
         rest is kept under a buffer handle. Filter at the source or raise max_lines.\n\
         Use it for builds, tests, git and running programs. A command runs until it ends\n\
         unless timeout_secs (or the configuration) sets a limit."
    }

    fn parameters_schema(&self) -> Value {
        let mut schema = json!({
            "type": "object",
            // No `description` for the model to write: a surface shows the
            // command itself, so a paraphrase of it would only spend tokens.
            "properties": {
                "shell_command": {
                    "type": "string",
                    "description": "The command line to run"
                },
                "workdir": {
                    "type": "string",
                    "description": "Default: cwd"
                },
                "timeout_secs": {
                    "type": "integer",
                    "description": format!(
                        "Seconds before kill (default {}, max {}; 0 = none)",
                        self.limit_for(None).map_or_else(|| "none".to_string(), |s| s.to_string()),
                        match self.max_timeout_secs {
                            0 => "none".to_string(),
                            max => max.to_string(),
                        }
                    )
                },
                "max_lines": {
                    "type": "integer",
                    "description": format!(
                        "Lines shown (default {DEFAULT_VISIBLE_LINES}, max {MAX_VISIBLE_LINES})"
                    )
                },
                "output_mode": {
                    "type": "string",
                    "enum": ["auto", "head", "tail", "head_tail"],
                    "description": "auto: first 25%, last 75%"
                }
            },
            "required": ["shell_command"],
            "additionalProperties": false
        });
        if self.jobs.is_some() {
            schema["properties"]["background"] = json!({
                "type": "boolean",
                "description": "Run it in the background and return at once: for a server, a watcher or a long build the conversation should not wait on. You are told when it ends; `jobs` shows, waits for or stops it"
            });
        }
        schema
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Ask
    }
    fn output_category(&self) -> OutputCategory {
        // The result already fits its budget and ends with a footer (exit
        // code, buffer handle) that the model needs; global truncation must
        // cut the body, never the footer.
        OutputCategory::Bounded
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ExecuteShell
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        // `command` is what most models are trained to send to a shell tool;
        // taking it as well keeps such a model from failing every call.
        let given = call
            .args
            .get("shell_command")
            .or_else(|| call.args.get("command"));
        let command = match given.and_then(|v| v.as_str()) {
            Some(c) => c.to_string(),
            None => {
                let keys: Vec<&str> = call
                    .args
                    .as_object()
                    .map(|o| o.keys().map(String::as_str).collect())
                    .unwrap_or_default();
                return ToolOutput::err(
                    &call.id,
                    format!(
                        "Please provide a shell command to execute as 'shell_command' parameter to this tool call \
                         (the call gave {keys:?}). The shell command can be any bash one liner"
                    ),
                );
            }
        };
        if self.policy.decide(&command) == ApprovalPolicy::Deny {
            return ToolOutput::err(
                &call.id,
                format!(
                    "refused: the command matches tools.deny_patterns and is never run: {command}"
                ),
            );
        }
        let limits = match self.limits(call) {
            Ok(limits) => limits,
            Err(refusal) => return ToolOutput::err(&call.id, refusal),
        };
        let workdir = match call.args.get("workdir").and_then(|v| v.as_str()) {
            Some(requested) => match self.scope.resolve_for(call, requested) {
                Ok(dir) => Some(dir),
                Err(refused) => return refused,
            },
            None => self.scope.root().map(std::path::Path::to_path_buf),
        };
        let timeout_secs = self.limit_for(call.args.get("timeout_secs").and_then(Value::as_u64));

        let handle = self.buffers.lock().await.create_with_quota(
            BufferSource::Shell {
                command: command.clone(),
                workdir: workdir
                    .as_deref()
                    .map_or_else(|| ".".into(), |d| d.display().to_string()),
            },
            self.capture_quota_bytes,
        );
        let mut sink = Sink {
            store: Arc::clone(&self.buffers),
            handle,
            whole: WholeOutput::open(self.outputs.as_ref(), &call.id),
        };
        if call.args.get("background").and_then(Value::as_bool) == Some(true) {
            let Some(jobs) = &self.jobs else {
                self.buffers
                    .lock()
                    .await
                    .fail(&sink.handle, "no background jobs here".into());
                return ToolOutput::err(
                    &call.id,
                    "this session runs no background commands; run it without `background`",
                );
            };
            return match self
                .start_job(jobs, &command, workdir.as_deref(), sink)
                .await
            {
                Ok(said) => ToolOutput::ok(&call.id, said),
                Err(e) => ToolOutput::err(&call.id, e),
            };
        }
        let outcome = match self
            .spawn_and_capture(
                &command,
                workdir.as_deref(),
                timeout_secs.map(Duration::from_secs),
                &sink,
            )
            .await
        {
            Ok(outcome) => outcome,
            Err(e) => {
                self.buffers.lock().await.fail(&sink.handle, e.clone());
                return ToolOutput::err(&call.id, e);
            }
        };
        {
            let mut store = self.buffers.lock().await;
            match &outcome.exit {
                Exit::Code(code) => store.finish(&sink.handle, *code),
                other => store.fail(&sink.handle, other.describe()),
            }
        }

        let whole = sink.whole.take().map(WholeOutput::finish);
        let captured = self.captured(&sink.handle, limits.lines).await;
        let silent = captured.observed_bytes == 0;
        let footer = Footer {
            exit: outcome.exit.describe(),
            duration: outcome.elapsed,
            note: match (&outcome.exit, timeout_secs) {
                (Exit::TimedOut, Some(used)) => Some(match self.max_timeout_secs {
                    0 => format!(
                        "timeout after {used}s: the command was killed at the limit it was given. \
                         Retry with a larger timeout_secs, or 0 for none, if it needs the time; \
                         or take a different approach (smaller steps, a narrower command)."
                    ),
                    max => format!(
                        "timeout after {used}s: the command was killed. The limit used was \
                         {used}s; the longest a call may ask for is {max}s \
                         (tools.max_timeout_secs). Retry with a larger timeout_secs (up to {max}) \
                         if it needs the time, or take a different approach (smaller steps, a \
                         narrower command)."
                    ),
                }),
                _ => None,
            },
            buffer: self.buffers_readable.then_some(BufferAccess {
                handle: &sink.handle,
            }),
        };
        let content = render(&captured, limits, &footer);
        // The rest of a long output lives in the session's buffer, which ends
        // with the session, and whole in the conversation's journal where it
        // has one: any other record of the result says it is partial.
        let cut = left_output_out(&content).then(|| OutputCut {
            total_bytes: captured.observed_bytes as u64,
            kept_bytes: content.len() as u64,
            rest: if self.buffers_readable {
                format!(
                    "the session's output buffer {} (it ends with the session)",
                    sink.handle
                )
            } else {
                "not kept".into()
            },
        });
        let output = if outcome.exit.is_failure(silent) {
            ToolOutput::err(&call.id, content)
        } else {
            ToolOutput::ok(&call.id, content)
        };
        match cut {
            Some(cut) => cut_with_whole(output, cut, whole),
            None => output,
        }
    }
}

impl ToolDisplay for ShellTool {
    fn display_name(&self) -> &str {
        "Shell"
    }
    fn category(&self) -> &str {
        "shell"
    }
    fn collapsed_summary(&self, args: &serde_json::Value) -> String {
        sven_tool_api::tool_summary::tool_smart_summary("shell", args)
    }
}
