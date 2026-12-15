// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The HTTP binding of **served harness runs**: a server runs a harness
//! package for one of its users on a worker it starts, and the worker
//! (`sven harness work`) reports back to it, the way a `sven rc` host does
//! for remote control ([`crate::remote`]).
//!
//! The worker is given a [`WorkLogin`] in a file: the run's endpoint and a
//! token good for that run alone. Every request carries the token as a
//! bearer token and the run's `generation`; the server answers `409` to a
//! generation that is no longer the run's (another worker took it over, or
//! it was cancelled), and the worker stops at once. Every request, the
//! presigned transfers included, carries `User-Agent: sven/<version>` (the
//! worker's own package version), so a server can check which sven it is
//! talking to.
//!
//! 1. `GET {run_url}/descriptor` answers the [`RunDescriptor`]: the package,
//!    the inputs, the files to lay out in the workspace before running (the
//!    input files, and on a resume the files published so far), the
//!    checkpoint to resume from, and the model endpoint (and the video API,
//!    when the run may generate video). Each file comes with
//!    a download good for minutes, and is checked against its digest.
//!
//!    The package is one of two [`PackageFormat`]s. A `bundle` (the default)
//!    is a serialized harness bundle, its skills and scripts included. A
//!    `tar` is a plain tar archive of a package directory: the descriptor's
//!    `harness` names the main workflow inside it (its imports are read from
//!    beside it), `skills` the directory of skills and `bin` the directory of
//!    tools, both optional. The worker unpacks it into the run's private
//!    package directory (regular files and directories only; an absolute
//!    path, a `..` component, a link or a device refuses the whole archive;
//!    at most [`MAX_TAR_ENTRIES`] entries and [`MAX_TAR_BYTES`] bytes), and
//!    makes it read-only. `bin` goes first on the `PATH` of every command the
//!    run's shell and gate tools start; the worker's own environment is not
//!    changed. A server cannot know where the
//!    package is unpacked, so in a tar package any input value that is
//!    exactly `{"package": "<path>"}` is replaced, before the run starts, by
//!    the absolute path of that entry of the archive (the run fails when the
//!    path leaves the package or names nothing). The `package_dir` input
//!    holds the package's root for both formats.
//! 2. At every publishing task's boundary the worker asks
//!    `POST {run_url}/uploads` ([`UploadsRequest`]) for where to put the
//!    task's files and the run's checkpoint, uploads them, and commits them
//!    together with `POST {run_url}/commit` ([`Commit`]). Every finished item
//!    of a `for_each` is a boundary too: its commit names the loop's task and
//!    no files. The run goes on only once its commit is accepted, so a
//!    resumed run never works on a committed item again. Nothing a worker
//!    uploaded counts until its commit is accepted, so a worker that dies in
//!    between leaves the run at its previous commit.
//! 3. `POST {run_url}/heartbeat` ([`Heartbeat`]) every few seconds answers
//!    what the server wants ([`Desired`]): go on, pause (stop at the next
//!    boundary, commit, exit) or cancel.
//! 4. `POST {run_url}/finish` ([`Finish`]) reports the run's verdict.
//!
//! **Revisions.** The descriptor's `protocol_version` is the revision the
//! server speaks; the worker speaks the lower of it and
//! [`WORK_PROTOCOL_VERSION`], and refuses a descriptor of a revision newer
//! than its own before it runs anything. Revision 2 adds the run's records
//! and summary: at a pause's commit and at the finish the worker uploads the
//! run's structured trace (`trace.jsonl`), its ATIF trajectory
//! (`trajectory.json`) and the audit log of its own episode (`audit.jsonl`)
//! as [`UploadsRequest::records`], which are never deliverables; a pause
//! commits them with its checkpoint ([`Commit::records`]), and the finish,
//! which needs no checkpoint ([`UploadsRequest::checkpoint`] is then
//! absent), names them in its [`RunSummary`] with the plan and bundle digests
//! and the result of every gate. A worker of revision 2 sends none of it to a
//! server of revision 1. Usage is not reported: the server that hands the
//! worker its model endpoint measures it.
//!
//! Revision 3 adds approval. A descriptor's [`Approvals`] names the
//! capabilities and tools whose calls a person decides on; the worker asks
//! with `POST {run_url}/approvals` ([`ApprovalRequest`]) and the call waits,
//! the run resting in `WaitingForTool`, until a heartbeat answers its
//! [`ApprovalDecision`]. A refused call fails like any failed call. A pause
//! or a cancel while a call waits withdraws the request. A relayed decision is not a security boundary: the plan's declared
//! capabilities stay the ceiling, and no decision grants a call outside it.
//! Revision 3 also prices: [`Models::token_prices`] prices a call the model
//! endpoint reports no cost for against the plan's `execution.limits.cost_usd`.
//! Revision 3 also streams: a heartbeat carries the trace records and the
//! audit log's lines since the last answered one ([`RecordBatch`]), so a
//! server can follow a run, and keeps its audit even when the worker dies
//! before its records are uploaded.
//! Revision 3 also steers: a heartbeat's answer may carry
//! [`SteeringMessage`]s, which the worker hands to the run once each (the
//! next model turn of an agent step reads it, and the run's recording keeps
//! it) and acknowledges in its next heartbeat's [`Heartbeat::steered`].
//!
//! Swedish Embedded AB implements solutions for running agent workflows on
//! disposable workers without losing work for its clients. If your team
//! needs expertise in durable agent execution then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// The protocol revision this build speaks.
pub const WORK_PROTOCOL_VERSION: u32 = 3;

/// The most entries a `tar` package may hold.
pub const MAX_TAR_ENTRIES: usize = 10_000;

/// The most bytes of file content a `tar` package may unpack to.
pub const MAX_TAR_BYTES: u64 = 256 * 1024 * 1024;

/// What a worker is started with, in a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkLogin {
    /// The run's endpoint; the requests below are relative to it.
    pub run_url: String,
    /// The bearer token, good for this run alone.
    pub token: String,
    /// The generation this worker was started for.
    pub generation: u64,
}

/// A file the server holds, and how to fetch it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub uri: String,
    pub name: String,
    #[serde(rename = "mimeType")]
    pub mime_type: String,
    pub size: u64,
    /// The SHA-256 of the file, base64url.
    pub sha256: String,
    /// A download good for minutes.
    pub download: Transfer,
}

/// One HTTP request moving a file's bytes: a presigned URL and the headers
/// to send exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

/// A file to lay out in the workspace before the run starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceFile {
    /// Where it goes, relative to the workspace.
    pub path: String,
    pub file: FileRef,
}

/// The model endpoint the run calls, with the run's token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Models {
    /// An OpenAI-compatible API, ending in `/v1`.
    pub openai_base_url: String,
    /// The model of tasks that name no role.
    pub default: String,
    /// The model of each role the plan names.
    #[serde(default)]
    pub roles: BTreeMap<String, String>,
    /// An OpenRouter-compatible video API, ending in `/v1`, that the run's
    /// agents generate video with (`models`, `run_model`), with the run's
    /// token; none when the run may not. A worker that predates it ignores
    /// it, and a server that predates it sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_base_url: Option<String>,
    /// Revision 3: what the endpoint's tokens cost, which prices a call it
    /// reports no cost for against the plan's `execution.limits.cost_usd`.
    /// Without it, a call reported without a cost stops a run with a cost
    /// ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_prices: Option<TokenPrices>,
}

/// Revision 3: USD per million tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenPrices {
    pub input: f64,
    pub output: f64,
    /// A prompt token served from the provider's cache; absent, it costs
    /// `input`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input: Option<f64>,
}

/// What the descriptor's `package` file is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageFormat {
    /// A serialized harness bundle (the default).
    #[default]
    Bundle,
    /// A tar archive of a package directory; see the module documentation.
    Tar,
}

/// Everything a worker needs to run its run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunDescriptor {
    pub protocol_version: u32,
    pub run_id: Uuid,
    pub generation: u64,
    /// The harness package, in [`Self::package_format`].
    pub package: FileRef,
    #[serde(default)]
    pub package_format: PackageFormat,
    /// `tar` only, required: the main workflow's path inside the archive.
    #[serde(default)]
    pub harness: Option<String>,
    /// `tar` only: the directory of skills inside the archive.
    #[serde(default)]
    pub skills: Option<String>,
    /// `tar` only: the directory of tools inside the archive, put first on
    /// the `PATH` of the commands the run's shell and gate tools start.
    #[serde(default)]
    pub bin: Option<String>,
    /// The run's inputs; a `file` input names a path of [`Self::files`], and
    /// in a `tar` package `{"package": "<path>"}` names an entry of it.
    pub inputs: Value,
    #[serde(default)]
    pub files: Vec<WorkspaceFile>,
    /// The checkpoint to resume from, when the run has one.
    #[serde(default)]
    pub checkpoint: Option<FileRef>,
    pub models: Models,
    /// How the run's document tools read documents; the defaults when the
    /// server names nothing.
    #[serde(default)]
    pub documents: Documents,
    /// What the party the run works for allowed the run's records to be used
    /// for, written into the run's trajectory (`extra.sven.usage_record`)
    /// when it executes. None: no use beyond the run is granted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_record: Option<UsageRecord>,
    /// HTTP MCP servers the run's agents may use, reached by the worker (never
    /// by the agent's confined commands); a harness names their tools
    /// `<name>-<tool>`. Only the server names them: a package cannot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<McpServer>,
    /// Revision 3: the calls a person decides on before they run, relayed
    /// by the server. None: every call the plan grants runs unasked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals: Option<Approvals>,
}

/// Revision 3: which of a run's calls wait for a decision the server relays.
/// A call is relayed when its capability or its tool is named. Approval
/// only narrows: a call the plan does not grant is refused unasked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approvals {
    /// Capabilities by their names (`NetworkAccess`, `WriteFile`, ...); a
    /// worker refuses a run naming one it does not know.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Tools by the names the run's agents call them (an MCP server's tool
    /// is `<server>-<tool>`).
    #[serde(default)]
    pub tools: Vec<String>,
}

/// Revision 3, `POST {run_url}/approvals`: a call waits for a decision. The
/// worker sends it once per call; the decision comes back in a
/// [`HeartbeatAnswer`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub generation: u64,
    /// Names this request; the decision quotes it.
    pub approval_id: String,
    /// The capability the call exercises.
    pub capability: String,
    /// The tool, when the request gates a tool call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// The call's arguments, exactly as the model proposed them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Value>,
    /// What will happen if it is approved, for the person.
    pub prompt: String,
}

/// Revision 3: a person's decision on one [`ApprovalRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDecision {
    pub approval_id: String,
    pub approved: bool,
    /// Why, when the person said; kept in the server's records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One HTTP MCP server the server names for a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    /// Its name: 1-32 lowercase letters, digits and underscores.
    pub name: String,
    /// Its Streamable HTTP endpoint.
    pub url: String,
    /// The bearer token the worker reaches it with: `run`, the run's own
    /// token (the only one this revision knows). A worker refuses a run
    /// whose server names a token it does not know.
    pub token_ref: String,
}

/// [`McpServer::token_ref`] naming the run's own token.
pub const TOKEN_REF_RUN: &str = "run";

/// What a run's records may be used for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    /// The records may be used to train models.
    pub training: bool,
    /// The server's reference for the terms that granted it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms: Option<String>,
}

/// How a run's document tools (`document_locate`, `document_convert`) read
/// the documents of its workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Documents {
    /// The OCR model, a model name on the run's endpoint
    /// ([`Models::openai_base_url`]) that reads page images: what reads a
    /// scanned page. None: a page without a text layer cannot be read, and
    /// the tool says so; text-layer pages need no model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr_model: Option<String>,
    /// Parse and render each document in a confined worker process (no
    /// network, nothing writable, bounded memory and time) rather than in
    /// the worker that holds the run's token. On unless the server turns it
    /// off; where no such process can be started the document tools are not
    /// offered.
    #[serde(default = "isolated")]
    pub isolate: bool,
}

fn isolated() -> bool {
    true
}

impl Default for Documents {
    fn default() -> Self {
        Self {
            ocr_model: None,
            isolate: true,
        }
    }
}

/// A file the worker is about to upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declared {
    pub path: String,
    pub size: u64,
    /// base64url.
    pub sha256: String,
    #[serde(rename = "mimeType")]
    pub mime_type: String,
}

/// `POST {run_url}/uploads`: where to put a boundary's files and checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadsRequest {
    pub generation: u64,
    pub files: Vec<Declared>,
    /// Present at every boundary that commits; absent (revision 2) only
    /// when the worker uploads the records its finish names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<Declared>,
    /// Revision 2: the run's records ([`RECORD_NAMES`]), each `path` a
    /// record's name. Never deliverables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<Declared>,
}

/// The names of the run's records, in the order the worker declares them.
pub const RECORD_NAMES: [&str; 3] = ["trace.jsonl", "trajectory.json", "audit.jsonl"];

/// Where one declared file goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Granted {
    pub path: String,
    pub uri: String,
    pub upload: Transfer,
}

/// The answer to [`UploadsRequest`]: one grant per declared file and record,
/// in the order declared, and one for the checkpoint when one was declared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadsGranted {
    pub files: Vec<Granted>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<Granted>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<Granted>,
}

/// `POST {run_url}/commit`: a boundary's uploaded files and checkpoint,
/// counted together or not at all. A finished `for_each` item commits its
/// checkpoint with the loop's task and no files; a pause commits its
/// checkpoint with no task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub generation: u64,
    /// The publishing task or the task of the loop whose item finished;
    /// none for a pause.
    #[serde(default)]
    pub task: Option<String>,
    /// Each published file: its workspace path and the URI it was uploaded to.
    #[serde(default)]
    pub files: Vec<CommittedFile>,
    pub checkpoint_uri: String,
    /// Revision 2: the run's records uploaded with this commit, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<CommittedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommittedFile {
    pub path: String,
    pub uri: String,
}

/// `POST {run_url}/heartbeat`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    pub generation: u64,
    /// Revision 3: the [`SteeringMessage`]s the worker handed to the run
    /// since its last answered heartbeat, by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steered: Vec<String>,
    /// Revision 3: the run's trace records since the last answered
    /// heartbeat, as they happen. Each is a record of `trace.jsonl`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<RecordBatch>,
    /// Revision 3: the lines of the worker's audit log since the last
    /// answered heartbeat, as they are written. Each is a line of
    /// `audit.jsonl`, parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit: Option<RecordBatch>,
}

/// Revision 3: records streamed during a run. The uploaded record file
/// (`trace.jsonl`, `audit.jsonl`) stays the complete one; the stream lets a
/// server follow the run while it goes and keep what a worker that dies
/// before its upload had written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordBatch {
    /// The index of the first record among those of its kind this worker
    /// generation streamed: a server that already holds it ignores the
    /// repeat, and a jump past what it holds is a gap (records the worker
    /// could not keep).
    pub from: u64,
    pub records: Vec<Value>,
}

/// Revision 3: a person's message to the running run, steering its agent
/// steps (the next model turn of an agent step reads it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteeringMessage {
    /// Names the message; the worker takes each id once.
    pub id: String,
    pub text: String,
}

/// What the server wants of a running worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Desired {
    Running,
    /// Stop at the next boundary, commit the checkpoint, exit.
    Paused,
    /// Stop now.
    Cancelled,
}

/// The answer to [`Heartbeat`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeartbeatAnswer {
    pub desired: Desired,
    /// Revision 3: decisions on requests the worker sent. The server
    /// repeats a decision until the worker no longer waits for it; a
    /// decision on a request the worker does not wait for is ignored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<ApprovalDecision>,
    /// Revision 3: messages for the run. The server repeats one until a
    /// heartbeat names it in [`Heartbeat::steered`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steering: Vec<SteeringMessage>,
}

/// `POST {run_url}/finish`: the run's verdict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finish {
    pub generation: u64,
    /// `{ok: true, value}` or `{ok: false, code, message}`.
    pub outcome: Value,
    /// Revision 2: what ran and how its gates judged it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<RunSummary>,
}

/// What a finished run ran and how its checks judged it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    /// The compiled plan's digest (lowercase hex SHA-256).
    pub plan_digest: String,
    /// The harness bundle's content digest, when the package is a bundle or
    /// a workflow with imports or resources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_digest: Option<String>,
    /// Step executions, every episode included.
    pub steps: u64,
    /// Every command gate the run evaluated, in the order first evaluated.
    #[serde(default)]
    pub gates: Vec<GateResult>,
    /// The run's records uploaded for this finish, by name.
    #[serde(default)]
    pub records: Vec<CommittedFile>,
}

/// One gate of one task (or of the workflow's success checks), as its last
/// evaluation judged it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateResult {
    /// The gate's name in the document.
    pub gate: String,
    /// The task it checks; none for a success check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Whether its last evaluation passed.
    pub passed: bool,
    /// `passed`, `failed` (non-zero exit), `timeout` or `exec_error`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    /// How many times it was evaluated (repairs evaluate it again).
    pub evaluations: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The JSON a server writes, as the worker parses it: spelled out so a
    /// server in another language is held to these literals.
    #[test]
    fn a_server_descriptor_parses() {
        let parsed: RunDescriptor = serde_json::from_value(serde_json::json!({
            "protocol_version": 1,
            "run_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10",
            "generation": 3,
            "package": { "uri": "mcp-file://files/p", "name": "cad.json", "mimeType": "application/json",
                         "size": 10, "sha256": "x", "download": { "method": "GET", "url": "https://s/p" } },
            "inputs": { "drawing": "front.png" },
            "files": [{ "path": "front.png", "file": { "uri": "mcp-file://files/d", "name": "front.png",
                        "mimeType": "image/png", "size": 4, "sha256": "y",
                        "download": { "method": "GET", "url": "https://s/d", "headers": {} } } }],
            "models": { "openai_base_url": "https://s/v1", "default": "m", "roles": { "vision": "v" },
                        "media_base_url": "https://s/v1" }
        }))
        .unwrap();
        assert_eq!(parsed.generation, 3);
        assert_eq!(
            parsed.models.media_base_url.as_deref(),
            Some("https://s/v1")
        );
        assert_eq!(parsed.package_format, PackageFormat::Bundle);
        assert!(parsed.harness.is_none() && parsed.skills.is_none() && parsed.bin.is_none());
        assert_eq!(parsed.files[0].path, "front.png");
        assert!(parsed.checkpoint.is_none());
        assert_eq!(
            parsed.documents,
            Documents {
                ocr_model: None,
                isolate: true
            },
            "a server that names nothing gets confined parsing and no OCR model"
        );
        assert!(parsed.usage_record.is_none(), "no record grants no use");
        assert!(parsed.mcp_servers.is_empty());
        assert!(parsed.approvals.is_none(), "no approvals: nothing is asked");
        assert_eq!(
            serde_json::to_value(HeartbeatAnswer {
                desired: Desired::Paused,
                decisions: vec![],
                steering: vec![],
            })
            .unwrap(),
            serde_json::json!({ "desired": "paused" })
        );
    }

    /// Revision 2, worker to server: the literal JSON of every new field, so
    /// a server in another language is held to it.
    #[test]
    fn revision_2_requests_are_spelled_as_servers_read_them() {
        let declared = |path: &str| Declared {
            path: path.into(),
            size: 3,
            sha256: "s".into(),
            mime_type: "application/json".into(),
        };
        let finish_uploads = UploadsRequest {
            generation: 2,
            files: vec![],
            checkpoint: None,
            records: RECORD_NAMES.iter().map(|n| declared(n)).collect(),
        };
        assert_eq!(
            serde_json::to_value(&finish_uploads).unwrap(),
            serde_json::json!({ "generation": 2, "files": [], "records": [
                { "path": "trace.jsonl", "size": 3, "sha256": "s", "mimeType": "application/json" },
                { "path": "trajectory.json", "size": 3, "sha256": "s", "mimeType": "application/json" },
                { "path": "audit.jsonl", "size": 3, "sha256": "s", "mimeType": "application/json" } ] })
        );
        let pause = Commit {
            generation: 2,
            task: None,
            files: vec![],
            checkpoint_uri: "mcp-file://files/c".into(),
            records: vec![CommittedFile {
                path: "trace.jsonl".into(),
                uri: "mcp-file://files/t".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&pause).unwrap(),
            serde_json::json!({ "generation": 2, "task": null, "files": [], "checkpoint_uri": "mcp-file://files/c",
                                "records": [{ "path": "trace.jsonl", "uri": "mcp-file://files/t" }] })
        );
        let finish = Finish {
            generation: 2,
            outcome: serde_json::json!({ "ok": true, "value": { "status": "completed" } }),
            summary: Some(RunSummary {
                plan_digest: "p".into(),
                bundle_digest: Some("b".into()),
                steps: 7,
                gates: vec![
                    GateResult {
                        gate: "schema_valid".into(),
                        task: Some("extract".into()),
                        passed: true,
                        kind: "passed".into(),
                        exit_code: Some(0),
                        evaluations: 2,
                    },
                    GateResult {
                        gate: "quotes".into(),
                        task: None,
                        passed: false,
                        kind: "timeout".into(),
                        exit_code: None,
                        evaluations: 1,
                    },
                ],
                records: vec![CommittedFile {
                    path: "audit.jsonl".into(),
                    uri: "mcp-file://files/a".into(),
                }],
            }),
        };
        assert_eq!(
            serde_json::to_value(&finish).unwrap(),
            serde_json::json!({ "generation": 2, "outcome": { "ok": true, "value": { "status": "completed" } },
                "summary": { "plan_digest": "p", "bundle_digest": "b", "steps": 7,
                    "gates": [
                        { "gate": "schema_valid", "task": "extract", "passed": true, "kind": "passed", "exit_code": 0, "evaluations": 2 },
                        { "gate": "quotes", "passed": false, "kind": "timeout", "evaluations": 1 } ],
                    "records": [{ "path": "audit.jsonl", "uri": "mcp-file://files/a" }] } })
        );
        // A revision-1 worker's requests are unchanged by the new fields.
        let old = Finish {
            generation: 1,
            outcome: serde_json::json!({ "ok": false, "code": "gate_failed", "message": "m" }),
            summary: None,
        };
        assert_eq!(
            serde_json::to_value(&old).unwrap(),
            serde_json::json!({ "generation": 1, "outcome": { "ok": false, "code": "gate_failed", "message": "m" } })
        );
    }

    /// Revision 2, server to worker: grants for records, with and without a
    /// checkpoint, parse; a revision-1 grant still does.
    #[test]
    fn revision_2_answers_parse_as_servers_write_them() {
        let grant = |key: &str| {
            serde_json::json!({ "path": key, "uri": format!("mcp-file://files/{key}"),
            "upload": { "method": "PUT", "url": format!("https://s/{key}"), "headers": { "x-a": "1" } } })
        };
        let finish: UploadsGranted = serde_json::from_value(serde_json::json!({
            "files": [], "records": [grant("trace.jsonl"), grant("trajectory.json"), grant("audit.jsonl")] }))
        .unwrap();
        assert!(finish.checkpoint.is_none());
        assert_eq!(finish.records.len(), 3);
        assert_eq!(finish.records[2].upload.headers["x-a"], "1");
        let old: UploadsGranted =
            serde_json::from_value(serde_json::json!({ "files": [grant("a.txt")], "checkpoint": grant("checkpoint.json") }))
                .unwrap();
        assert!(old.records.is_empty());
        assert_eq!(
            old.checkpoint.unwrap().uri,
            "mcp-file://files/checkpoint.json"
        );
    }

    /// Revision 3, both directions: the calls a server decides on, the
    /// worker's request for a decision, and the decisions a heartbeat
    /// answers; a revision-2 descriptor and heartbeat answer still parse.
    #[test]
    fn revision_3_approvals_are_spelled_as_both_sides_read_them() {
        let descriptor: RunDescriptor = serde_json::from_value(serde_json::json!({
            "protocol_version": 3,
            "run_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10",
            "generation": 1,
            "package": { "uri": "mcp-file://files/p", "name": "p.json", "mimeType": "application/json",
                         "size": 10, "sha256": "x", "download": { "method": "GET", "url": "https://s/p" } },
            "inputs": {},
            "models": { "openai_base_url": "https://s/v1", "default": "m",
                        "token_prices": { "input": 3.0, "output": 15.0, "cached_input": 0.3 } },
            "approvals": { "capabilities": ["NetworkAccess"], "tools": ["crm-send_message"] }
        }))
        .unwrap();
        assert_eq!(
            descriptor.models.token_prices,
            Some(TokenPrices {
                input: 3.0,
                output: 15.0,
                cached_input: Some(0.3)
            })
        );
        assert_eq!(
            descriptor.approvals,
            Some(Approvals {
                capabilities: vec!["NetworkAccess".into()],
                tools: vec!["crm-send_message".into()],
            })
        );
        let request = ApprovalRequest {
            generation: 1,
            approval_id: "a-1".into(),
            capability: "NetworkAccess".into(),
            tool: Some("crm-send_message".into()),
            arguments: Some(serde_json::json!({ "to": "x" })),
            prompt: "Send a message".into(),
        };
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            serde_json::json!({ "generation": 1, "approval_id": "a-1", "capability": "NetworkAccess",
                                "tool": "crm-send_message", "arguments": { "to": "x" }, "prompt": "Send a message" })
        );
        let answer: HeartbeatAnswer = serde_json::from_value(serde_json::json!({
            "desired": "running",
            "decisions": [{ "approval_id": "a-1", "approved": false, "reason": "not this one" },
                          { "approval_id": "a-2", "approved": true }] }))
        .unwrap();
        assert_eq!(
            answer.decisions,
            vec![
                ApprovalDecision {
                    approval_id: "a-1".into(),
                    approved: false,
                    reason: Some("not this one".into()),
                },
                ApprovalDecision {
                    approval_id: "a-2".into(),
                    approved: true,
                    reason: None,
                },
            ]
        );
        let steered: HeartbeatAnswer = serde_json::from_value(serde_json::json!({
            "desired": "running", "steering": [{ "id": "s-1", "text": "use main" }] }))
        .unwrap();
        assert_eq!(
            steered.steering,
            vec![SteeringMessage {
                id: "s-1".into(),
                text: "use main".into()
            }]
        );
        assert_eq!(
            serde_json::to_value(Heartbeat {
                generation: 4,
                steered: vec!["s-1".into()],
                trace: Some(RecordBatch {
                    from: 7,
                    records: vec![serde_json::json!({ "event": "step_started", "step": "a" })],
                }),
                audit: Some(RecordBatch {
                    from: 2,
                    records: vec![
                        serde_json::json!({ "effect": "CallTool", "outcome": "allowed" })
                    ],
                }),
            })
            .unwrap(),
            serde_json::json!({ "generation": 4, "steered": ["s-1"],
                                "trace": { "from": 7, "records": [{ "event": "step_started", "step": "a" }] },
                                "audit": { "from": 2, "records": [{ "effect": "CallTool", "outcome": "allowed" }] } })
        );
        assert_eq!(
            serde_json::to_value(Heartbeat {
                generation: 4,
                steered: vec![],
                trace: None,
                audit: None,
            })
            .unwrap(),
            serde_json::json!({ "generation": 4 }),
            "a revision-2 heartbeat is unchanged"
        );
        let old: HeartbeatAnswer =
            serde_json::from_value(serde_json::json!({ "desired": "cancelled" })).unwrap();
        assert!(old.decisions.is_empty() && old.steering.is_empty());
        assert_eq!(WORK_PROTOCOL_VERSION, 3);
    }

    #[test]
    fn a_tar_descriptor_names_its_workflow_skills_and_tools() {
        let parsed: RunDescriptor = serde_json::from_value(serde_json::json!({
            "protocol_version": 1,
            "run_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10",
            "generation": 1,
            "package": { "uri": "mcp-file://files/p", "name": "cad.tar", "mimeType": "application/x-tar",
                         "size": 10, "sha256": "x", "download": { "method": "GET", "url": "https://s/p" } },
            "package_format": "tar",
            "harness": "package/harness.yaml",
            "skills": "package/skills",
            "bin": "package/bin",
            "inputs": { "printer": { "package": "package/printers/a1" } },
            "models": { "openai_base_url": "https://s/v1", "default": "m" },
            "documents": { "ocr_model": "page-reader", "isolate": false },
            "usage_record": { "training": true, "terms": "t-7" },
            "mcp_servers": [{ "name": "records", "url": "https://s/api/mcp", "token_ref": "run" }]
        }))
        .unwrap();
        assert_eq!(parsed.package_format, PackageFormat::Tar);
        assert_eq!(
            parsed.documents,
            Documents {
                ocr_model: Some("page-reader".into()),
                isolate: false
            }
        );
        assert_eq!(
            parsed.usage_record,
            Some(UsageRecord {
                training: true,
                terms: Some("t-7".into())
            })
        );
        assert_eq!(
            parsed.mcp_servers,
            vec![McpServer {
                name: "records".into(),
                url: "https://s/api/mcp".into(),
                token_ref: TOKEN_REF_RUN.into()
            }]
        );
        assert_eq!(parsed.models.media_base_url, None);
        assert_eq!(parsed.harness.as_deref(), Some("package/harness.yaml"));
        assert_eq!(parsed.skills.as_deref(), Some("package/skills"));
        assert_eq!(parsed.bin.as_deref(), Some("package/bin"));
    }
}
