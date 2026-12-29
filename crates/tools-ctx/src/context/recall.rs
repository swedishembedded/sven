// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that can quote exactly
// what they saw hours ago for its clients. If your team needs expertise in
// exact recall over long agent sessions then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The recall actions of the `context` tool (SL-SPEC-002 CTX-3, CTX-4,
//! CTX-5): `recall` returns one thing of the conversation by its exact id,
//! as it was kept, and `journal` lists entries by exact filters.
//!
//! Recall reads the conversation's journal, never runs a tool again, and
//! answers in words when content is not there and why: never captured, cut
//! by its tool, deleted by retention, damaged, or kept by the artifact store.
//! An id names one of:
//!
//! - an entry, `<conversation>#<seq>`, of any thread of the conversation;
//! - a tool call, by the call id a compaction's recall index lists;
//! - evidence, `c-<16 hex>` (from the session's evidence store when it has
//!   the chunk, else the journal content with that digest prefix);
//! - a payload or artifact version, by its full SHA-256.
//!
//! A step execution is listed with `journal` by `run` and `step`.

use std::fmt::Write as _;
use std::io::Read as _;
use std::time::Duration;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sven_journal::{select, Body, Content, Entry, EntryId, Filter, JournalReader, Kept};
use sven_tool_api::tool::{ToolCall, ToolOutput};
use sven_tool_api::{OpenError, OpenMode, PathScope};
use sven_vocab::{FileVersion, OutputCut};

use super::expand::ChunkExpander;

/// Entries `journal` lists unless the call says how many.
const DEFAULT_LIMIT: usize = 50;
/// The most entries one `journal` call lists.
const MAX_LIMIT: usize = 500;
/// Characters of an entry's first line shown in a listing.
const PREVIEW_CHARS: usize = 100;
/// Bytes of a stored content read to find that line.
const PREVIEW_READ: usize = 16 * 1024;
/// The bytes of an output one recall gives: a longer output comes in parts
/// this long, each naming the call that gives the next.
const PART_BYTES: usize = 64 * 1024;

/// How long a recall waits for results on their way to the journal. A write
/// takes milliseconds, on a loaded disk seconds; one that takes longer was
/// lost on the way.
const WRITTEN_WITHIN: Duration = Duration::from_secs(30);

/// What a recall that fails because the record is not what it should be
/// says; a recall failure that says one of these is a defect of the system
/// (DIA-1), not of the id the model asked for or of retention.
const NO_RESULT: &str = "was made but no result of it was recorded";
const UNREADABLE: &str = "the journal cannot be read";
const DAMAGED: &str = "is damaged";

fn is_defect(answer: &str) -> bool {
    [NO_RESULT, UNREADABLE, DAMAGED]
        .iter()
        .any(|phrase| answer.contains(phrase))
}

/// Recall from one conversation's journal.
#[derive(Clone)]
pub struct JournalRecall {
    reader: JournalReader,
    /// Where a recalled file read is compared with the file as it is now.
    scope: Option<PathScope>,
}

impl JournalRecall {
    #[must_use]
    pub fn new(reader: JournalReader) -> Self {
        Self {
            reader,
            scope: None,
        }
    }

    /// Compares a recalled file read with the file now, through `scope`, as
    /// the file tools open files.
    #[must_use]
    pub fn with_scope(mut self, scope: PathScope) -> Self {
        self.scope = Some(scope);
        self
    }

    /// Waits until the journal holds every result the conversation has: the
    /// journal is written beside the session, and the model can ask for a
    /// result before it is on disk. Call it before [`Self::recall`] and
    /// [`Self::list`].
    pub async fn settled(&self) {
        let due = self.reader.due();
        if tokio::time::timeout(WRITTEN_WITHIN, due.settled())
            .await
            .is_err()
        {
            // Outside the log's own arguments, which nobody evaluates when the
            // level is off.
            let calls = due.give_up();
            tracing::warn!(
                ?calls,
                "results did not reach the journal; recall answers without them"
            );
        }
    }

    /// The parameters of `action=recall` and `action=journal`, for a tool
    /// definition that offers them (`journal` also takes `limit`).
    #[must_use]
    pub fn parameters() -> Map<String, Value> {
        let Value::Object(map) = json!({
            "id": {
                "type": "string",
                "description": "[action=recall] Entry id (conversation#n), call id, chunk id (c-...) or sha256"
            },
            "kind": {"type": "string", "description": "[action=journal] Entry kind, e.g. tool_result"},
            "thread": {"type": "string", "description": "[action=journal] Thread, e.g. main or agent-<id>"},
            "tool": {"type": "string", "description": "[action=journal] Tool name"},
            "run": {"type": "string", "description": "[action=journal] Harness run"},
            "step": {"type": "string", "description": "[action=journal] Step of the run"},
            "errors": {"type": "boolean", "description": "[action=journal] Failures only"},
            "offset": {"type": "integer", "description": "[action=recall] Byte to read a long output from, as the previous part said; default 0"},
            "after": {"type": "integer", "description": "[action=journal] Entries after this number"}
        }) else {
            unreachable!("a JSON object literal is an object")
        };
        map
    }

    /// Run `action=recall`. An answer that the content is not available is
    /// an error result, so a failed recall is marked in the record.
    #[must_use]
    pub fn recall(&self, call: &ToolCall, expander: Option<&ChunkExpander>) -> ToolOutput {
        let Some(id) = call.args.get("id").and_then(Value::as_str) else {
            return ToolOutput::err(
                &call.id,
                "missing required parameter 'id' for action=recall",
            );
        };
        let offset = call.args.get("offset").and_then(Value::as_u64).unwrap_or(0);
        match self.resolve(id.trim(), call, expander, offset) {
            Ok(Answer::Text(text)) => ToolOutput::ok(&call.id, text),
            Ok(Answer::Output(output)) => output,
            Err(e) if is_defect(&e) => {
                ToolOutput::err(&call.id, e).with_failure(sven_vocab::FailureOrigin::System)
            }
            Err(e) => ToolOutput::err(&call.id, e),
        }
    }

    fn resolve(
        &self,
        id: &str,
        call: &ToolCall,
        expander: Option<&ChunkExpander>,
        offset: u64,
    ) -> Result<Answer, String> {
        let entries = self.entries()?;
        if let Some((conversation, _)) = id.rsplit_once('#') {
            let parsed: EntryId = id.parse().map_err(|e| format!("{e}"))?;
            if conversation != self.reader.conversation() {
                return Err(format!(
                    "not available: {id} is not an entry of this conversation ({})",
                    self.reader.conversation()
                ));
            }
            return match entries.iter().find(|e| e.seq == parsed.seq) {
                Some(entry) => self.render(entry, offset).map(Answer::Text),
                None => Err(format!(
                    "not available: never captured: this conversation's journal has {} entries, \
                     none numbered {}",
                    entries.len(),
                    parsed.seq
                )),
            };
        }
        if let Some(hex) = id.strip_prefix("c-").filter(|h| is_hex(h, 16)) {
            if let Some(expander) = expander {
                let expanded = expander.expand(&ToolCall {
                    args: json!({"chunk": id}),
                    ..call.clone()
                });
                if !expanded.is_error {
                    return Ok(Answer::Output(expanded));
                }
            }
            return self.by_digest(id, hex, &entries, offset);
        }
        if is_hex(id, 64) {
            return self.by_digest(id, id, &entries, offset);
        }
        self.by_call(id, &entries, offset)
    }

    /// The contents named by `prefix` of their digest, or an artifact
    /// version by its digest.
    fn by_digest(
        &self,
        id: &str,
        prefix: &str,
        entries: &[Entry],
        offset: u64,
    ) -> Result<Answer, String> {
        let found = self.reader.find_digest(prefix).map_err(|e| e.to_string())?;
        let mut out = String::new();
        if let Some((entry, content)) = found.first() {
            let _ = writeln!(out, "{id} is content of entry {entry}, kept as it was:");
            out.push_str(&self.output_text(&entry.to_string(), content, offset, false)?);
            return Ok(Answer::Text(out));
        }
        let published: Vec<&Entry> = entries
            .iter()
            .filter(|e| matches!(&e.body, Body::ArtifactPublished { digest, .. } if digest.starts_with(prefix)))
            .collect();
        if published.is_empty() {
            return Err(format!(
                "not available: never captured: no entry, output or evidence of this \
                 conversation is named {id}"
            ));
        }
        for entry in published {
            out.push_str(&self.render(entry, 0)?);
            out.push('\n');
        }
        Ok(Answer::Text(out))
    }

    /// The result of the tool call `id`.
    fn by_call(&self, id: &str, entries: &[Entry], offset: u64) -> Result<Answer, String> {
        let results: Vec<&Entry> = entries
            .iter()
            .filter(|e| matches!(&e.body, Body::ToolResult { call_id, .. } if call_id == id))
            .collect();
        // What its command wrote beside its result: in the background, or
        // before the call was cut off.
        let written = entries
            .iter()
            .rfind(|e| matches!(&e.body, Body::CommandOutput { call_id, .. } if call_id == id));
        match (results.as_slice(), written) {
            ([one], Some(written)) => {
                let result = self.render(one, offset)?;
                Ok(Answer::Text(format!(
                    "{result}\n\nWhat its command wrote is entry {}.",
                    written.id()
                )))
            }
            ([one], None) => self.render(one, offset).map(Answer::Text),
            ([], Some(written)) => self.render(written, offset).map(Answer::Text),
            (results, _) => Self::no_single_result(id, results, entries),
        }
    }

    /// Why the call `id` has no one result to give.
    fn no_single_result(id: &str, results: &[&Entry], entries: &[Entry]) -> Result<Answer, String> {
        match results {
            [] if entries
                .iter()
                .any(|e| matches!(&e.body, Body::ToolCall { call_id, .. } if call_id == id)) =>
            {
                Err(format!(
                    "not available: never captured: call {id} {NO_RESULT} (the session ended \
                     before it finished)"
                ))
            }
            [] => Err(format!(
                "not available: never captured: {id} is not an entry, call, evidence or payload \
                 id of this conversation"
            )),
            many => Err(format!(
                "call id {id} names {} results; recall one by its entry id: {}",
                many.len(),
                many.iter()
                    .map(|e| e.id().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    fn entries(&self) -> Result<Vec<Entry>, String> {
        self.reader
            .entries()
            .map_err(|e| format!("{UNREADABLE}: {e}"))
    }

    /// The text `content` stands for, or why it is not there.
    fn text(&self, content: &Content) -> Result<String, String> {
        let kept = self.reader.kept(content).map_err(|e| e.to_string())?;
        Self::kept_text(kept)
    }

    /// The text of `kept`, or why it is not there.
    fn kept_text(kept: Kept) -> Result<String, String> {
        match kept {
            Kept::Text(text) => Ok(text),
            Kept::Removed { digest, bytes } => Err(format!(
                "not available: deleted by retention: the stored content (sha256 {digest}, \
                 {bytes} bytes) is no longer in the journal's store"
            )),
            Kept::Damaged { digest } => Err(format!(
                "not available: the stored content (sha256 {digest}) {DAMAGED}: it no longer \
                 matches its digest"
            )),
            Kept::Artifact { id, version } => Err(format!(
                "not available here: artifact {id} version {} is kept by the artifact store, not \
                 the journal",
                version.as_deref().unwrap_or("(latest)")
            )),
        }
    }

    /// An output as recall gives it: whole, when it is not longer than a part
    /// and `offset` is 0, else the part that starts at byte `offset`, saying
    /// which bytes of how many it is and the exact call that gives the next
    /// one. `framed` adds the `--- output ---` line.
    fn output_text(
        &self,
        id: &str,
        content: &Content,
        offset: u64,
        framed: bool,
    ) -> Result<String, String> {
        let part = self
            .reader
            .part_of(content, offset, PART_BYTES)
            .map_err(|e| e.to_string())?;
        let whole = part.start == 0 && part.end == part.total && offset == 0;
        let text = Self::kept_text(part.kept)?;
        if offset > 0 && (offset >= part.total || matches!(content, Content::Inline { .. })) {
            return Err(format!(
                "offset {offset} is past the end of an output of {} bytes",
                part.total
            ));
        }
        let mut out = String::new();
        if whole {
            if framed {
                let _ = writeln!(out, "--- output ({} bytes) ---", text.len());
            }
            out.push_str(&text);
            return Ok(out);
        }
        let _ = write!(
            out,
            "--- output, bytes {}-{} of {} ---\n{text}",
            part.start, part.end, part.total
        );
        if part.end < part.total {
            let _ = write!(
                out,
                "\n[call context(action=\"recall\", id=\"{id}\", offset={}) for the next part]",
                part.end
            );
        } else {
            out.push_str("\n[end of the output]");
        }
        Ok(out)
    }

    /// One entry as recall shows it.
    fn render(&self, entry: &Entry, offset: u64) -> Result<String, String> {
        let mut out = format!(
            "entry {} | thread {} | {}",
            entry.id(),
            entry.thread,
            entry.body.kind()
        );
        match &entry.body {
            Body::ToolResult {
                call_id,
                tool,
                is_error,
                output,
                shown,
                cut,
                file,
                ..
            } => {
                let _ = write!(out, " of {tool} (call {call_id})");
                if *is_error {
                    out.push_str(", failed");
                }
                out.push_str("\nKept as it was; the tool was not run again.");
                if shown.is_some() {
                    out.push_str(" The model was shown a shorter form of it at the time.");
                }
                if let Some(file) = file {
                    let _ = write!(out, "\n{}", self.file_note(file));
                }
                if let Some(cut) = cut {
                    let _ = write!(out, "\n{}", cut_note(cut));
                }
                if let Some(end) = self.command_end(tool, shown.as_ref()) {
                    if offset == 0 {
                        let _ = write!(out, "\n{end}");
                    }
                }
                let _ = write!(
                    out,
                    "\n{}",
                    self.output_text(&entry.id().to_string(), output, offset, true)?
                );
            }
            Body::CommandOutput {
                call_id,
                tool,
                output,
                cut,
            } => {
                let _ = write!(
                    out,
                    " of {tool} (call {call_id})\nWhat the command wrote: it ran in the \
                     background or was cut off, so no result holds it."
                );
                if let Some(cut) = cut {
                    let _ = write!(out, "\n{}", cut_note(cut));
                }
                let _ = write!(
                    out,
                    "\n{}",
                    self.output_text(&entry.id().to_string(), output, offset, true)?
                );
            }
            Body::Message {
                role,
                content,
                attachments,
                ..
            } => {
                let _ = write!(out, " ({role:?})\n{}", self.text(content)?);
                if !attachments.is_empty() {
                    let _ = write!(
                        out,
                        "\n({} attachment(s) kept by digest)",
                        attachments.len()
                    );
                }
            }
            Body::ToolCall {
                call_id,
                tool,
                arguments,
            } => {
                let _ = write!(
                    out,
                    " of {tool} (call {call_id})\narguments: {}",
                    self.text(arguments)?
                );
            }
            Body::ContextTransition {
                segment,
                summary,
                refs,
                ..
            } => {
                if let Some(segment) = segment {
                    let _ = write!(out, ", opens segment {segment}");
                }
                if !refs.is_empty() {
                    let refs: Vec<String> = refs.iter().map(ToString::to_string).collect();
                    let _ = write!(out, "\nsummarises: {}", refs.join(", "));
                }
                if let Some(summary) = summary {
                    let _ = write!(out, "\n--- summary ---\n{}", self.text(summary)?);
                }
            }
            Body::ArtifactPublished { .. } => {
                let _ = write!(
                    out,
                    "\n{}\nThe artifact store keeps its bytes; the journal keeps this reference.",
                    serde_json::to_string(&entry.body).unwrap_or_default()
                );
            }
            body => {
                let _ = write!(out, "\n{}", serde_json::to_string(body).unwrap_or_default());
            }
        }
        Ok(out)
    }

    /// How the command of a `shell` result ended, which its whole output does
    /// not say: the exit line of what was shown.
    fn command_end(&self, tool: &str, shown: Option<&Content>) -> Option<String> {
        let shown = shown.filter(|_| tool == "shell")?;
        let text = self.text(shown).ok()?;
        let end = text.lines().rev().find(|line| line.starts_with("Exit: "))?;
        Some(end.split(" | Buffer: ").next().unwrap_or(end).to_string())
    }

    /// How a recalled read compares with the file now (CTX-5).
    fn file_note(&self, file: &FileVersion) -> String {
        let was = format!(
            "Read from {} when it was sha256 {} ({} bytes).",
            file.path, file.sha256, file.bytes
        );
        let now = self
            .scope
            .as_ref()
            .map(|scope| current_digest(scope, &file.path));
        let verdict = match now {
            Some(Ok(Some(digest))) if digest == file.sha256 => {
                "The file is unchanged since.".to_string()
            }
            Some(Ok(Some(digest))) => format!(
                "STALE: the file has changed since (now sha256 {digest}): this is the content as \
                 it was then, not the file now."
            ),
            Some(Ok(None)) => "STALE: the file no longer exists.".into(),
            Some(Err(why)) => format!("The file now could not be checked: {why}."),
            None => "The file now could not be checked.".into(),
        };
        format!("{was} {verdict}")
    }

    /// Run `action=journal`: the entries the filters select, one line each.
    #[must_use]
    pub fn list(&self, call: &ToolCall) -> ToolOutput {
        let args = &call.args;
        let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::to_string);
        let filter = Filter {
            kind: text("kind"),
            thread: text("thread"),
            tool: text("tool"),
            run: text("run"),
            step: text("step"),
            errors: args.get("errors").and_then(Value::as_bool).unwrap_or(false),
            after: args.get("after").and_then(Value::as_u64),
        };
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_LIMIT, |n| usize::try_from(n).unwrap_or(MAX_LIMIT))
            .clamp(1, MAX_LIMIT);
        let entries = match self.entries() {
            Ok(entries) => entries,
            Err(e) => return ToolOutput::err(&call.id, e),
        };
        let selected = select(&entries, &filter);
        if selected.is_empty() {
            return ToolOutput::ok(&call.id, "no entry of this conversation matches");
        }
        let mut out = format!("{} entries match", selected.len());
        for entry in selected.iter().take(limit) {
            let _ = write!(out, "\n{}", self.line(entry));
        }
        if let Some(next) = selected.get(limit) {
            let _ = write!(
                out,
                "\n... {} more: list them with after={}",
                selected.len() - limit,
                next.seq - 1
            );
        }
        ToolOutput::ok(&call.id, out)
    }

    /// One entry in a listing: id, thread, kind, what it names, size and the
    /// start of its text.
    fn line(&self, entry: &Entry) -> String {
        let mut line = format!("{} {} {}", entry.id(), entry.thread, entry.body.kind());
        let content = match &entry.body {
            Body::ToolResult {
                call_id,
                tool,
                is_error,
                output,
                cut,
                ..
            } => {
                let _ = write!(line, " {tool} call {call_id}");
                if *is_error {
                    line.push_str(" failed");
                }
                if cut.is_some() {
                    line.push_str(" cut");
                }
                Some(output)
            }
            Body::CommandOutput {
                call_id,
                tool,
                output,
                cut,
            } => {
                let _ = write!(line, " {tool} call {call_id}");
                if cut.is_some() {
                    line.push_str(" cut");
                }
                Some(output)
            }
            Body::ToolCall {
                call_id,
                tool,
                arguments,
            } => {
                let _ = write!(line, " {tool} call {call_id}");
                Some(arguments)
            }
            Body::Message { role, content, .. } => {
                let _ = write!(line, " {role:?}");
                Some(content)
            }
            Body::StepStarted { run, step, .. }
            | Body::AttemptEnded { run, step, .. }
            | Body::GateVerdict { run, step, .. } => {
                let _ = write!(line, " {run}/{step}");
                None
            }
            Body::DiagnosticFlag { detail, .. } => {
                let _ = write!(line, ": {}", preview(detail));
                None
            }
            _ => None,
        };
        if let Some(content) = content {
            match content {
                Content::Inline { text } => {
                    let _ = write!(line, " {} B: {}", text.len(), preview(text));
                }
                Content::Stored { bytes, .. } => {
                    match self.reader.start_of(content, PREVIEW_READ) {
                        Ok(Kept::Text(text)) => {
                            let _ = write!(line, " {bytes} B: {}", preview(&text));
                        }
                        _ => {
                            let _ = write!(line, " {bytes} B (not available)");
                        }
                    }
                }
                Content::Artifact { id, .. } => {
                    let _ = write!(line, " artifact {id}");
                }
            }
        }
        line
    }
}

enum Answer {
    Text(String),
    /// An answer another reader made (an evidence chunk's expansion).
    Output(ToolOutput),
}

fn cut_note(cut: &OutputCut) -> String {
    if cut.rest.starts_with("not kept") {
        return format!(
            "CUT: {} of {} bytes are in the journal; the rest was {}.",
            cut.kept_bytes, cut.total_bytes, cut.rest
        );
    }
    format!(
        "CUT by the tool before it was recorded: {} of {} bytes were kept; the rest was in {} \
         and is not in the journal.",
        cut.kept_bytes, cut.total_bytes, cut.rest
    )
}

/// The first line of `text`, at most [`PREVIEW_CHARS`] characters.
fn preview(text: &str) -> String {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let mut shown: String = first.chars().take(PREVIEW_CHARS).collect();
    if shown.len() < first.len() {
        shown.push_str("...");
    }
    shown
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The SHA-256 of the file at `path` now, `None` when it does not exist.
fn current_digest(scope: &PathScope, path: &str) -> Result<Option<String>, String> {
    let mut file = match scope.open(path, OpenMode::Read) {
        Ok(file) => file,
        Err(OpenError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(OpenError::Io(e)) => return Err(e.to_string()),
        Err(OpenError::Refused(refused)) => return Err(refused.to_string()),
    };
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(Some(hex::encode(hasher.finalize())))
}
