// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The `sven harness` grammar: validate, inspect, compile, explain, run,
//! resume and replay programmable harnesses.
//!
//! Swedish Embedded AB implements governed autonomous coding workflows for
//! its clients. If your team needs expertise in letting agents change real
//! repositories under verifiable control then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};

/// How `inspect --graph` draws a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum GraphArg {
    /// Graphviz DOT.
    Dot,
    /// A Mermaid flowchart.
    Mermaid,
}

/// How `run` and `resume` report progress on stderr.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum ProgressArg {
    /// `text` when stderr is a terminal, `json` otherwise.
    #[default]
    Auto,
    /// One `[sven:harness] {...}` JSON line per event: the stable, machine
    /// readable form.
    Json,
    /// One indented line per meaningful event, grouped under its task, for a
    /// person watching; coloured when stderr is a terminal.
    Text,
}

/// How `compile` writes the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PlanFormatArg {
    /// Canonical JSON: sorted keys, the form the digest is taken over.
    Json,
    /// The same plan as YAML.
    Yaml,
    /// The plan view: tasks, checks, repairs, loops and imports as nodes with
    /// stable ids, execution edges, data bindings and per-task digests, as
    /// JSON (its schema: `sven harness schema --plan-view`).
    PlanView,
}

/// Whether the calls of a production run wait for a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ApprovalsArg {
    /// Every call the harness and the host ceiling allow runs unasked.
    Auto,
    /// Every call that is not read-only is refused; nobody is asked.
    Deny,
    /// Every call that is not read-only is put to you on the terminal
    /// (stderr, answered on stdin); no answer is a refusal.
    Ask,
}

/// `sven harness` subcommands; the exit codes are on `sven harness --help`.
#[derive(Subcommand, Debug)]
pub enum HarnessCommands {
    /// Compile harnesses and the workflows they import without running them.
    ///
    /// PATH is a harness file, or a directory holding `harness.yaml`.
    Validate {
        /// Harness files or directories.
        #[arg(required = true, value_name = "PATH")]
        paths: Vec<PathBuf>,
        /// Print the reports as one JSON array on stdout.
        #[arg(long)]
        json: bool,
    },

    /// Show what a harness is: steps, capabilities, limits, digests and
    /// imports; or with `--graph` draw its plan.
    ///
    /// A workflow's graph groups the generated steps by authored
    /// task and captions them by role, check and attempt.
    Inspect {
        /// A harness file or directory.
        path: PathBuf,
        /// Print the report as JSON on stdout.
        #[arg(long)]
        json: bool,
        /// Print the plan as a graph instead of the report.
        #[arg(long, value_enum, value_name = "FORMAT", conflicts_with = "json")]
        graph: Option<GraphArg>,
    },

    /// Print the compiled plan: canonical JSON (the form the digest covers)
    /// or YAML, with the source map and profile; or its plan view, the graph
    /// a client draws. Exit 1 when the document does not compile.
    Compile {
        /// A harness file or directory.
        path: PathBuf,
        /// The output format.
        #[arg(long, value_enum, value_name = "FORMAT", default_value = "json")]
        format: PlanFormatArg,
        /// Write the plan here instead of stdout.
        #[arg(long, short = 'o', value_name = "FILE")]
        output: Option<PathBuf>,
    },

    /// Explain a harness in the author's terms: a workflow task by task,
    /// with its checks, repairs and success condition. With `--step ID`,
    /// explain one generated step: its origin, where it leads and from where
    /// it is reached.
    Explain {
        /// A harness file or directory.
        path: PathBuf,
        /// A step id of the compiled plan (see `inspect`).
        #[arg(long, value_name = "ID")]
        step: Option<String>,
        /// Inputs as a JSON object: also print each prompt, system message
        /// and gate command as a run with these inputs would send it
        /// (values are data; holes a run fills later stay visible).
        #[arg(long, value_name = "JSON", conflicts_with = "input_file")]
        input: Option<String>,
        /// The inputs from a JSON file.
        #[arg(long, value_name = "FILE")]
        input_file: Option<PathBuf>,
        /// Cut each rendered text to this many characters.
        #[arg(long, value_name = "N", default_value_t = 400)]
        elide: usize,
    },

    /// Say where a suspended run rests: its step (and task, check and
    /// attempt), counters, completed steps, loop progress, and whether the
    /// document still matches the checkpoint. Exit 1 when `resume` would
    /// refuse the checkpoint, 2 when the file is not a checkpoint.
    Status {
        /// A harness file or directory.
        path: PathBuf,
        /// The checkpoint written by `run --checkpoint-out`.
        #[arg(long, value_name = "FILE")]
        checkpoint: PathBuf,
        /// Print the report as JSON on stdout.
        #[arg(long)]
        json: bool,
    },

    /// Change a harness document by key-path operations, validated as a
    /// whole: the file is rewritten only when the result compiles. Exit 1
    /// with every error and its path (or the current revision when `--base`
    /// is stale) and the file untouched.
    ///
    /// Operations (JSON list): `{op: set, path, value}`, `{op: remove,
    /// path}`, `{op: insert, task, before|after|into}`, `{op: move, task,
    /// before|after|into}`, `{op: rename, task, to}`; paths are
    /// `tasks.<name>.<key>...` or start at a top-level key.
    Edit {
        /// A harness file or directory.
        path: PathBuf,
        /// The operations as a JSON list.
        #[arg(
            long,
            value_name = "JSON",
            required_unless_present = "ops_file",
            conflicts_with = "ops_file"
        )]
        ops: Option<String>,
        /// The operations from a JSON file.
        #[arg(long, value_name = "FILE")]
        ops_file: Option<PathBuf>,
        /// Refuse unless the document is still this revision (the digest
        /// `get --json` and an earlier edit print).
        #[arg(long, value_name = "DIGEST")]
        base: Option<String>,
        /// Print the result (or the refusal) as JSON on stdout.
        #[arg(long)]
        json: bool,
    },

    /// Print a harness document, or the part at a key path, as YAML.
    Get {
        /// A harness file or directory.
        path: PathBuf,
        /// A key path such as `tasks.implement.verify`; omit for the whole
        /// document.
        key: Option<String>,
        /// Print `{revision_digest, path, value}` as JSON instead.
        #[arg(long)]
        json: bool,
    },

    /// Print a JSON Schema: the harness document schema, with `--plan-view`
    /// the schema of `compile --format plan-view`, or with PATH that
    /// harness's input/output contract.
    Schema {
        /// A harness file or directory; omit for the document schema.
        #[arg(conflicts_with = "plan_view")]
        path: Option<PathBuf>,
        /// Print the schema of the plan view instead.
        #[arg(long)]
        plan_view: bool,
    },

    /// Run a harness once.
    ///
    /// The run uses a real model and sven's real coding tools, and four flags
    /// are required because nothing that widens a run is implied:
    /// `--workspace DIR` (where the file tools are confined and the shell
    /// starts), `--model <provider/name>` and `--model-endpoint <url>` of a
    /// server you already run (sven never starts or pulls a model), and
    /// `--approvals auto|deny|ask`. sven reads no configuration or
    /// environment here.
    ///
    /// Progress goes to stderr as the run goes, unless --quiet: JSON lines
    /// `[sven:harness] {...}`, or with `--progress text` (the default on a
    /// terminal) a compact readable log. --json prints one JSON document on stdout and nothing
    /// else.
    Run {
        /// A harness file or directory.
        path: PathBuf,
        #[command(flatten)]
        run: HarnessRunArgs,
    },

    /// Resume a suspended run from its checkpoint.
    ///
    /// Takes the same flags as `run`; the
    /// checkpoint carries the inputs. A checkpoint taken under another
    /// program is refused (exit 2).
    Resume {
        /// A harness file or directory.
        path: PathBuf,
        /// The checkpoint file written by `run --checkpoint-out`.
        #[arg(long, value_name = "FILE")]
        checkpoint: PathBuf,
        #[command(flatten)]
        run: HarnessRunArgs,
    },

    /// Replay a recording offline: no model, tool or child is started.
    Replay {
        /// A harness file or directory.
        path: PathBuf,
        /// The recording written by `run --record`.
        #[arg(long, value_name = "FILE")]
        recording: PathBuf,
        /// A JSONL trace (`run --trace`) the replay's trace must equal.
        #[arg(long, value_name = "FILE")]
        expect_trace: Option<PathBuf>,
        /// Print the replay as JSON on stdout.
        #[arg(long)]
        json: bool,
    },

    /// Run one served harness run for the server that started this worker:
    /// fetch the package and the files, run (or resume), commit each
    /// publication with its checkpoint, obey pause and cancel, report the
    /// verdict. Exit 0 when finished, paused or cancelled; 3 when another
    /// worker owns the run now.
    #[cfg(feature = "network")]
    Work {
        /// The run's login (JSON: run_url, token, generation).
        #[arg(long, value_name = "FILE")]
        login_file: PathBuf,
        /// Where the run's files are laid out and its tools work.
        #[arg(long, value_name = "DIR")]
        workspace: PathBuf,
        /// The run's private directory (created when missing).
        #[arg(long, value_name = "DIR")]
        scratch: PathBuf,
    },
}

/// What `run` and `resume` share: where the run's world comes from, its
/// bounds and the files it writes.
#[derive(Args, Debug)]
pub struct HarnessRunArgs {
    /// The run's inputs as a JSON object.
    #[arg(long, value_name = "JSON", conflicts_with = "input_file")]
    pub input: Option<String>,
    /// The run's inputs from a JSON file.
    #[arg(long, value_name = "FILE")]
    pub input_file: Option<PathBuf>,
    /// The directory the agent works in: the project root, where the file
    /// tools are confined and the shell starts. Required.
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<PathBuf>,
    /// The run's private directory, where its audit log and its gates' files
    /// go (created if missing, mode 0700). Default: the harness's
    /// `execution.scratchpad`, else a fresh `sven-harness-<run id>` under the
    /// system temporary directory; on `resume`, the one the checkpoint
    /// recorded. It may not be inside `--workspace` or contain it. Kept after
    /// the run; its path is printed.
    #[arg(long, value_name = "DIR")]
    pub scratchpad: Option<PathBuf>,
    /// The model, `provider/name`. Required, with `--model-endpoint`, unless
    /// the harness asks no model (check tasks only).
    #[arg(long, value_name = "SPEC")]
    pub model: Option<String>,
    /// Base URL of the model server you already run. Required with `--model`.
    #[arg(long, value_name = "URL", requires = "model")]
    pub model_endpoint: Option<String>,
    /// The model that answers a role the harness names (`agent.model` or a
    /// task's `model`), `ROLE=provider/name` (repeatable). It is served by
    /// `--model-endpoint` with the key `--api-key-file` holds for its
    /// provider. Every role the workflow names must be mapped, and a mapped
    /// role it does not name is refused as a likely typo.
    #[arg(long = "model-role", value_name = "ROLE=SPEC", requires = "model")]
    pub model_roles: Vec<String>,
    /// Whether calls wait for you. Required: a run never inherits an
    /// approval mode.
    #[arg(long, value_enum, value_name = "MODE")]
    pub approvals: Option<ApprovalsArg>,
    /// A capability the host grants the run (repeatable). A run holds a capability only when its harness
    /// declares it AND the host grants it. Default: ReadFile, WriteFile,
    /// DeleteFile, ExecuteShell, RunVerifier and SpawnChild - never
    /// NetworkAccess, GitOperation or ControlDevice unless named here.
    #[arg(
        long = "allow-capability",
        value_name = "NAME",
        value_parser = clap::builder::PossibleValuesParser::new(sven_harness_spec::CapabilityName::known().to_vec())
    )]
    pub allow_capabilities: Vec<String>,
    /// Seconds to wait for the model server's first response bytes before a
    /// model call fails. Raise it for a server
    /// that queues requests.
    #[arg(long, value_name = "SECS")]
    pub first_byte_timeout: Option<u64>,
    /// A file holding the model server's API key, read once and handed to
    /// the model client only: a JSON object of provider name to key, or the
    /// key itself on one line. Optional (a local server may need none).
    /// Refused when the file is inside `--workspace`, where the agent could
    /// read it. Needs `--model`.
    #[arg(long, value_name = "FILE", requires = "model")]
    pub api_key_file: Option<PathBuf>,
    /// Base URL of an OpenRouter-compatible video API (`.../v1`): gives the
    /// run's agents the `models` and `run_model` tools, generating with it.
    #[arg(long, value_name = "URL")]
    pub media_endpoint: Option<String>,
    /// A file holding the video API's key, read once; refused inside
    /// `--workspace`, as `--api-key-file` is.
    #[arg(long, value_name = "FILE", requires = "media_endpoint")]
    pub media_key_file: Option<PathBuf>,
    /// An HTTP MCP server the run's agents may use, `NAME=URL` (repeatable):
    /// reached by sven, never by the agent's commands; a workflow names its
    /// tools `NAME-<tool>`.
    #[arg(long = "mcp-server", value_name = "NAME=URL")]
    pub mcp_servers: Vec<String>,
    /// A file holding the bearer token of one `--mcp-server`, `NAME=FILE`
    /// (repeatable), read once; refused inside `--workspace`, as
    /// `--api-key-file` is.
    #[arg(long = "mcp-token-file", value_name = "NAME=FILE")]
    pub mcp_token_files: Vec<String>,
    /// Suspend the run (leaving a checkpoint) after this many seconds.
    #[arg(long, value_name = "SECS")]
    pub timeout: Option<u64>,
    /// Suspend the run once the model has generated this many tokens.
    #[arg(long, value_name = "N")]
    pub max_output_tokens: Option<u64>,
    /// What the model's tokens cost, USD per million: `INPUT,OUTPUT` or
    /// `INPUT,OUTPUT,CACHED_INPUT`. Prices a call the model reports no cost
    /// for against the harness's `execution.limits.cost_usd`; without it such
    /// a call stops a run with a cost ceiling.
    #[arg(long, value_name = "PRICES")]
    pub token_prices: Option<String>,
    /// Write the trace as JSONL (one trace record per line).
    #[arg(long, value_name = "FILE")]
    pub trace: Option<PathBuf>,
    /// Write the recording (for `replay`) as JSON.
    #[arg(long, value_name = "FILE")]
    pub record: Option<PathBuf>,
    /// Write the ATIF trajectory as JSON.
    #[arg(long, value_name = "FILE")]
    pub trajectory: Option<PathBuf>,
    /// Write each conversation of the run (one agent's work: a task, or one
    /// role of one loop item) as its own ATIF trajectory, one JSON line each
    /// (`{"index", "name", "trajectory"}`) in FILE, kept only when asked for.
    /// FILE is appended to while the run goes and holds one line per
    /// conversation when it ends. An existing directory is refused: older
    /// versions wrote a file per conversation there.
    #[arg(long, value_name = "FILE")]
    pub conversations: Option<PathBuf>,
    /// Write the checkpoint of a suspended run as JSON.
    #[arg(long, value_name = "FILE")]
    pub checkpoint_out: Option<PathBuf>,
    /// Serve the run on a local Unix socket (`0600`, this user only) until
    /// it ends: `sven attach PATH` follows its events, and each message sent
    /// steers its agent steps (the next model turn reads it as the person's
    /// message; the recording keeps it).
    #[arg(long, value_name = "PATH")]
    pub control_socket: Option<PathBuf>,
    /// Copy each file the run publishes to `DIR/<path>`, under the path it
    /// was published as, when its task publishes it (created if missing;
    /// regular files only, a path that escapes DIR or the workspace refused).
    #[arg(long, value_name = "DIR")]
    pub outputs: Option<PathBuf>,
    /// Print the result as one JSON document on stdout.
    #[arg(long)]
    pub json: bool,
    /// No progress on stderr.
    #[arg(long)]
    pub quiet: bool,
    /// How progress is written on stderr: `json` (`[sven:harness] {...}`
    /// lines), `text` (readable lines under each task) or `auto` (`text` on
    /// a terminal, `json` otherwise, so logs and scripts keep the JSON).
    #[arg(long, value_enum, value_name = "FORMAT", default_value = "auto")]
    pub progress: ProgressArg,
}

impl HarnessRunArgs {
    /// Whether progress is written as text, given whether stderr is a
    /// terminal (what `--progress auto` follows).
    #[must_use]
    pub fn text_progress(&self, stderr_is_terminal: bool) -> bool {
        match self.progress {
            ProgressArg::Auto => stderr_is_terminal,
            ProgressArg::Json => false,
            ProgressArg::Text => true,
        }
    }
}
