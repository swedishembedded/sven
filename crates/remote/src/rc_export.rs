// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for people to take their own agent
// records with them and train their own models on them, for its clients. If
// your team needs expertise in learning from agent work then you can procure
// our services by sending an email to info@swedishembedded.com.
//! `sven rc export`: the signed-in person's own conversations as execution
//! directories.
//!
//! ```text
//! <out>/export.json                                   what was exported
//! <out>/<conversation>/threads/<thread>/trajectory.json
//!                                       images/...
//! <out>/<conversation>/runs/<run>/trajectory.json     the run's own record
//!                                                     (none when its steps took
//!                                                     their turns on nested threads)
//!                                 summary.json        how its gates ended
//!                                 feedback.json       what a person decided
//!                                 audit.jsonl
//! ```
//!
//! [`crate::export`] (`sven export --server`) writes one flat trajectory per
//! conversation from what the server answers a person's own client; this
//! export reads the server's export endpoints, which give a payload whole
//! whatever its size, and keeps the threads, the loop runs and what is
//! missing.
//!
//! A thread's trajectory is made from the conversation's journal
//! ([`sven_session_store::journal_trajectory`]); a loop run's is the record
//! its host kept. Each says where it is from (`extra.sven.origin`) and, since
//! a person who exports their own work allows training on it, carries that
//! permission (`extra.sven.usage_record`): for the person's own models only.
//!
//! A conversation's directory is replaced whole, so an interrupted export
//! leaves the earlier one, and what was downloaded is not downloaded again.
//! The same conversation gives the same bytes. What the server does not hold
//! is a gap, said in `export.json` and in the trajectory.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sven_control::export::{ExportedConversation, ExportedRun};
use sven_journal::{Body, Content, Entry, JournalReader, RunConclusion, ThreadWhat};
use sven_roots::{AtomicFile, Durability};
use sven_session_store::journal_trajectory::{thread_trajectory, threads, Gap};
use sven_session_store::LongOutputs;
use uuid::Uuid;

use crate::client::RemoteClient;

/// The file that says what an export holds.
pub const EXPORT_FILE: &str = "export.json";
/// The shape of [`EXPORT_FILE`].
const SCHEMA: &str = "sven-export/1";
/// The terms a person's own export is under.
const TERMS: &str = "self-export-1";
/// Where a conversation is put together, and what is downloaded kept until
/// its conversation is whole.
const PARTIAL: &str = ".partial";

/// What an export directory holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Export {
    pub schema: String,
    pub server: String,
    /// The account the conversations are of.
    pub account: String,
    /// The person, as the server refers to them without naming them.
    pub owner_ref: String,
    /// Each conversation exported so far, by id.
    pub conversations: BTreeMap<Uuid, Exported>,
}

/// One exported conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Exported {
    pub title: String,
    /// The last journal entry it holds.
    pub head: u64,
    pub threads: usize,
    pub runs: usize,
    /// What it lacks: `{"in", "kind", "entry"?, "step"?}`.
    pub gaps: Vec<Value>,
}

/// The server and account an export is taken from.
pub struct Source<'a> {
    pub client: &'a RemoteClient,
    pub server: &'a str,
    pub account: &'a str,
}

/// Every conversation the signed-in person can export, and the server's
/// reference of the person.
///
/// # Errors
///
/// The server refuses the key, has no export or cannot be asked.
pub async fn list(client: &RemoteClient) -> anyhow::Result<(String, Vec<ExportedConversation>)> {
    let mut conversations = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = client.exported_conversations(cursor.as_deref()).await?;
        conversations.extend(page.conversations);
        match page.next_cursor {
            Some(next) if cursor.as_ref() != Some(&next) => cursor = Some(next),
            _ => return Ok((page.owner_ref, conversations)),
        }
    }
}

/// Exports `conversations` of the person `owner_ref` into `out`, telling
/// `progress` each as it is done, and answers what the directory holds.
///
/// # Errors
///
/// `out` holds another person's export, a file cannot be written, or the
/// server fails; every conversation done before stays exported.
pub async fn export(
    source: &Source<'_>,
    owner_ref: &str,
    conversations: &[ExportedConversation],
    out: &Path,
    mut progress: impl FnMut(&ExportedConversation, &Exported),
) -> anyhow::Result<Export> {
    private_dir(out)?;
    let mut export = match read_export(out)? {
        Some(held) => {
            anyhow::ensure!(
                held.owner_ref == owner_ref && held.server == source.server,
                "{} holds the export of another person or server; choose another directory",
                out.display()
            );
            held
        }
        None => Export {
            schema: SCHEMA.into(),
            server: source.server.into(),
            account: source.account.into(),
            owner_ref: owner_ref.into(),
            conversations: BTreeMap::new(),
        },
    };
    for conversation in conversations {
        let work = out.join(PARTIAL).join(conversation.id.to_string());
        let exported = one(source.client, owner_ref, conversation, out, &work).await?;
        progress(conversation, &exported);
        export.conversations.insert(conversation.id, exported);
        write_json(&out.join(EXPORT_FILE), &export)?;
    }
    let _ = std::fs::remove_dir(out.join(PARTIAL));
    Ok(export)
}

/// What `out` holds already.
///
/// # Errors
///
/// Its [`EXPORT_FILE`] is there and is not one this release reads.
pub fn read_export(out: &Path) -> anyhow::Result<Option<Export>> {
    let path = out.join(EXPORT_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let export: Export = serde_json::from_slice(&bytes)
        .map_err(|e| anyhow::anyhow!("{} is not an export: {e}", path.display()))?;
    anyhow::ensure!(
        export.schema == SCHEMA,
        "{} is an export of another release ({})",
        path.display(),
        export.schema
    );
    Ok(Some(export))
}

/// Exports one conversation: downloads into `work`, puts its directory
/// together there and puts it in `out` in place of the one before.
async fn one(
    client: &RemoteClient,
    owner_ref: &str,
    conversation: &ExportedConversation,
    out: &Path,
    work: &Path,
) -> anyhow::Result<Exported> {
    // The payloads are kept as a journal keeps them, so its reader reads them.
    let store = work.join("journal");
    let payloads = store.join(conversation.id.to_string()).join("payloads");
    private_dir(&payloads)?;
    let entries = journal(client, conversation.id).await?;
    let runs = client.exported_runs(conversation.id).await?.runs;
    let reader = JournalReader::new(&store, &conversation.id.to_string());
    for digest in entries.iter().flat_map(|e| e.body.payloads()) {
        let Some(path) = reader.payload_path(digest) else {
            continue;
        };
        if !path.exists() {
            client
                .exported_payload(conversation.id, digest, &path)
                .await?;
        }
    }
    let made = work.join("made");
    let _ = std::fs::remove_dir_all(&made);
    private_dir(&made)?;
    let made = Making {
        owner_ref: owner_ref.into(),
        conversation: conversation.clone(),
        entries,
        runs,
        reader,
        dir: made,
    };
    let (exported, dir) =
        tokio::task::spawn_blocking(move || made.make().map(|exported| (exported, made.dir)))
            .await??;
    let place = out.join(conversation.id.to_string());
    if place.exists() {
        std::fs::remove_dir_all(&place)?;
    }
    std::fs::rename(dir, place)?;
    std::fs::remove_dir_all(work)?;
    Ok(exported)
}

/// The whole journal of `conversation` as the server holds it.
async fn journal(client: &RemoteClient, conversation: Uuid) -> anyhow::Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = Vec::new();
    loop {
        let after = entries.last().map_or(0, |e| e.seq);
        let page = client.exported_journal(conversation, after).await?;
        let before = entries.len();
        for raw in page.entries {
            anyhow::ensure!(
                raw.seq == entries.last().map_or(0, |e| e.seq) + 1,
                "the server's journal of {conversation} has a hole before entry {}",
                raw.seq
            );
            entries.push(Entry {
                body: raw.typed_body(),
                conversation: raw.conversation,
                thread: raw.thread,
                seq: raw.seq,
                writer: raw.writer,
                at_ms: raw.at_ms,
                answer_id: raw.answer_id,
            });
        }
        if entries.len() == before || entries.last().map_or(0, |e| e.seq) >= page.head {
            return Ok(entries);
        }
    }
}

/// A conversation being put together, with everything it needs on disk.
struct Making {
    owner_ref: String,
    conversation: ExportedConversation,
    entries: Vec<Entry>,
    runs: Vec<ExportedRun>,
    reader: JournalReader,
    dir: PathBuf,
}

/// A loop run's end and the records it names.
struct RunEnd<'a> {
    run: &'a str,
    seq: u64,
    trajectory: &'a sven_journal::RunRecord,
    audit: Option<&'a sven_journal::RunRecord>,
}

impl Making {
    fn make(&self) -> anyhow::Result<Exported> {
        let mut exported = Exported {
            title: self.conversation.title.clone(),
            head: self.entries.last().map_or(0, |e| e.seq),
            threads: 0,
            runs: 0,
            gaps: Vec::new(),
        };
        // A name the server sent is a directory's only when it is plain.
        for thread in threads(&self.entries)
            .into_iter()
            .filter(|thread| sven_journal::is_conversation_id(thread))
        {
            let outputs = LongOutputs::new(&self.reader);
            let mut kept = |part, content: &Content| outputs.kept(part, content);
            let Some(made) = thread_trajectory(&self.entries, thread, &mut kept)? else {
                continue;
            };
            let place = format!("threads/{thread}");
            let mut document = serde_json::to_value(&made.trajectory)?;
            let gaps = said(&place, &made.gaps)?;
            self.state_origin(
                &mut document,
                json!({"thread": thread, "run": null, "head": exported.head,
                    "form": "projected", "source_sha256": null, "gaps": made.gaps}),
            );
            let dir = self.dir.join(&place);
            private_dir(&dir)?;
            for image in &made.images {
                let path = dir.join(&image.path);
                private_dir(path.parent().unwrap_or(&dir))?;
                write_private(&path, &image.bytes)?;
            }
            write_whole(&dir.join("trajectory.json"), |file| {
                outputs.write(&document, file)
            })?;
            exported.threads += 1;
            exported.gaps.extend(gaps);
        }
        for end in self.ended_runs() {
            match self.make_run(&end)? {
                None => exported.runs += 1,
                Some(gap) => exported
                    .gaps
                    .push(json!({"in": format!("runs/{}", end.run), "kind": gap})),
            }
        }
        Ok(exported)
    }

    /// The last end of each run that did not only pause there.
    fn ended_runs(&self) -> Vec<RunEnd<'_>> {
        let mut ends: BTreeMap<&str, Option<RunEnd<'_>>> = BTreeMap::new();
        for entry in &self.entries {
            match &entry.body {
                Body::RunStarted { run, .. } => {
                    ends.insert(run, None);
                }
                Body::RunEnded {
                    run,
                    conclusion,
                    trajectory: Some(trajectory),
                    audit,
                    ..
                } if *conclusion != RunConclusion::Stopped => {
                    let end = RunEnd {
                        run,
                        seq: entry.seq,
                        trajectory,
                        audit: audit.as_ref(),
                    };
                    ends.insert(run, Some(end));
                }
                _ => {}
            }
        }
        let mut ends: Vec<RunEnd<'_>> = ends.into_values().flatten().collect();
        ends.sort_by_key(|end| end.seq);
        ends
    }

    /// Writes the directory of a run, or answers why there is none.
    ///
    /// The turns of a run whose steps took them on nested threads are in
    /// those threads' directories (SL-SPEC-014 NST-6); its own trajectory
    /// would hold each of them a second time, so the run's directory keeps
    /// only what is not a turn.
    fn make_run(&self, end: &RunEnd<'_>) -> anyhow::Result<Option<&'static str>> {
        // A run id is the host's word: it names a directory only as an id.
        if !sven_journal::is_conversation_id(end.run) {
            return Ok(Some("run_id_not_usable"));
        }
        let in_threads = self.turns_are_in_threads(end.run);
        let trajectory = if in_threads {
            None
        } else {
            match self.run_trajectory(end)? {
                Ok(document) => Some(document),
                Err(gap) => return Ok(Some(gap)),
            }
        };
        let dir = self.dir.join("runs").join(end.run);
        private_dir(&dir)?;
        if let Some(document) = trajectory {
            write_json(&dir.join("trajectory.json"), &document)?;
        }
        if let Some(summary) = self.summary(end.run) {
            write_json(&dir.join("summary.json"), &summary)?;
        }
        if let Some(run) = self.runs.iter().find(|r| r.run == end.run) {
            write_json(&dir.join("feedback.json"), &run.review)?;
        }
        if let Some(audit) = end.audit.filter(|a| a.cut.is_none()) {
            if let Some(bytes) = self.record(audit)? {
                write_private(&dir.join("audit.jsonl"), &bytes)?;
            }
        }
        Ok(None)
    }

    /// Whether every turn of `run` is on a nested thread of this journal: a
    /// step of a separate agent that started with no thread opened for it
    /// took its turns on the main thread (a run resumed from an older
    /// journal), and the run's own record is kept for those.
    fn turns_are_in_threads(&self, run: &str) -> bool {
        // The primitives whose turns a separate agent takes (the writer's
        // list in the sdk's run journal).
        const TURN_PRIMITIVES: [&str; 3] = ["agent", "predict", "delegate"];
        let mut opened = std::collections::HashSet::new();
        for entry in &self.entries {
            if let Body::ThreadOpened {
                run: Some(of),
                what: ThreadWhat::Step,
                step: Some(step),
                item,
                ..
            } = &entry.body
            {
                if of == run {
                    opened.insert((step.as_str(), item.as_deref()));
                }
            }
        }
        !opened.is_empty()
            && self.entries.iter().all(|entry| match &entry.body {
                Body::StepStarted {
                    run: of,
                    step,
                    primitive,
                    item,
                    ..
                } if of == run && TURN_PRIMITIVES.contains(&primitive.as_str()) => {
                    opened.contains(&(step.as_str(), item.as_deref()))
                }
                _ => true,
            })
    }

    /// The run's own record as a document, or the gap that says why it is
    /// not there.
    fn run_trajectory(&self, end: &RunEnd<'_>) -> anyhow::Result<Result<Value, &'static str>> {
        if end.trajectory.cut.is_some() {
            return Ok(Err("record_cut"));
        }
        let Some(bytes) = self.record(end.trajectory)? else {
            return Ok(Err("content_not_received"));
        };
        let Ok(mut document) = serde_json::from_slice::<Value>(&bytes) else {
            return Ok(Err("content_damaged"));
        };
        self.state_origin(
            &mut document,
            json!({"thread": null, "run": end.run, "head": end.seq,
                "form": "recorded", "source_sha256": end.trajectory.digest, "gaps": []}),
        );
        Ok(Ok(document))
    }

    fn record(&self, record: &sven_journal::RunRecord) -> std::io::Result<Option<Vec<u8>>> {
        let Some(path) = self.reader.payload_path(&record.digest) else {
            return Ok(None);
        };
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// How the run went, from its entries: each gate's last evaluation.
    fn summary(&self, run: &str) -> Option<Value> {
        let mut started = None;
        let mut steps = 0u64;
        let mut gates: Vec<Value> = Vec::new();
        for entry in &self.entries {
            match &entry.body {
                Body::RunStarted {
                    run: of,
                    plan_digest,
                    bundle_digest,
                    ..
                } if of == run => started = Some((plan_digest, bundle_digest)),
                Body::StepStarted { run: of, .. } if of == run => steps += 1,
                Body::GateVerdict {
                    run: of,
                    step,
                    passed,
                    gate,
                    exit_code,
                } if of == run => {
                    let before = gates
                        .iter()
                        .position(|g| g["gate"] == *gate && g["task"] == *step)
                        .map(|at| gates.remove(at));
                    let evaluations = before.map_or(0, |g| g["evaluations"].as_u64().unwrap_or(0));
                    gates.push(json!({"gate": gate, "task": step, "passed": passed,
                        "kind": if *passed { "passed" } else { "failed" },
                        "exit_code": exit_code, "evaluations": evaluations + 1}));
                }
                _ => {}
            }
        }
        let (plan_digest, bundle_digest) = started?;
        Some(
            json!({"plan_digest": plan_digest, "bundle_digest": bundle_digest,
            "steps": steps, "gates": gates}),
        )
    }

    /// Writes into `document`'s `extra.sven` where it is from and what the
    /// person allows by exporting it, replacing what a host said of its use.
    fn state_origin(&self, document: &mut Value, mut origin: Value) {
        origin["conversation"] = json!(self.conversation.id);
        // The model was reached through the server, which passes on neither
        // sampled tokens nor their probabilities.
        origin["served_through"] = json!("server");
        let extra = object(&mut document["extra"]);
        let sven = object(extra.entry("sven").or_insert(Value::Null));
        sven.insert("origin".into(), origin);
        sven.insert(
            "usage_record".into(),
            json!({"training": true, "terms": format!("{TERMS}/{}", self.conversation.id),
                "owner_ref": self.owner_ref, "scope": "tenant_only"}),
        );
        if let Some(directory) = &self.conversation.working_directory {
            sven.entry("working_directory")
                .or_insert_with(|| json!(directory));
        }
    }
}

/// `value` as an object, made one when it is not.
fn object(value: &mut Value) -> &mut serde_json::Map<String, Value> {
    if !value.is_object() {
        *value = json!({});
    }
    value.as_object_mut().expect("just made an object")
}

/// `gaps` as [`EXPORT_FILE`] lists them, each with where it is.
fn said(place: &str, gaps: &[Gap]) -> anyhow::Result<Vec<Value>> {
    gaps.iter()
        .map(|gap| {
            let mut gap = serde_json::to_value(gap)?;
            gap["in"] = json!(place);
            Ok(gap)
        })
        .collect()
}

/// Makes `dir`, readable by its owner only.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)?;
    Ok(())
}

/// Writes `value` as JSON, in place of the file before as a whole.
fn write_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    write_whole(path, |file| file.write_all(&bytes))
}

/// Writes the line `write` gives to `path`, readable by its owner only, in
/// place of the file before as a whole.
fn write_whole(
    path: &Path,
    write: impl FnOnce(&mut AtomicFile) -> std::io::Result<()>,
) -> anyhow::Result<()> {
    let mut file = AtomicFile::create_private(path)?;
    write(&mut file)?;
    file.write_all(b"\n")?;
    file.commit(Durability::ProcessCrash)?;
    Ok(())
}

#[cfg(test)]
#[path = "rc_export_tests.rs"]
mod tests;
