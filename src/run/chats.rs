// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;

use anyhow::Context as _;
use sven_session_store::journal_trajectory::{thread_trajectory, threads};
use sven_session_store::{
    journal_dir, list_all_sessions, migrate_legacy_chats, trace_session::session_dir, LongOutputs,
};

/// Print the list of saved sessions to stdout.
pub(crate) fn print_chats(limit: usize) {
    match list_all_sessions(Some(limit)) {
        Ok(entries) if entries.is_empty() => {
            println!("No saved sessions found.");
            println!("Sessions are stored in: {}", session_dir().display());
        }
        Ok(entries) => {
            println!(
                "{:<38}  {:<16}  {:<9}  TITLE",
                "ID (use with --resume)", "UPDATED", "STATUS"
            );
            println!("{}", "-".repeat(95));
            for e in &entries {
                let display_id = if e.session_id.len() > 37 {
                    format!("{}...", &e.session_id[..34])
                } else {
                    e.session_id.clone()
                };
                let date = e.updated_at.format("%Y-%m-%d %H:%M").to_string();
                let title = if e.title.chars().count() > 50 {
                    format!("{}...", e.title.chars().take(49).collect::<String>())
                } else {
                    e.title.clone()
                };
                let status = if e.is_legacy {
                    "legacy".to_string()
                } else {
                    format!("{:?}", e.status)
                };
                println!("{:<38}  {:<16}  {:<9}  {}", display_id, date, status, title);
            }
            println!("\nTotal: {} session(s)", entries.len());
            println!("Sessions dir: {}", session_dir().display());
        }
        Err(e) => {
            eprintln!("Error listing sessions: {e}");
            std::process::exit(1);
        }
    }
}

/// `sven migrate-sessions`: bulk-convert every legacy `.yaml` chat to ATIF.
pub(crate) fn run_migrate_sessions_command(dry_run: bool) -> anyhow::Result<()> {
    let summary = migrate_legacy_chats(dry_run)?;
    let verb = if dry_run { "would migrate" } else { "migrated" };
    if summary.migrated.is_empty()
        && summary.skipped_existing.is_empty()
        && summary.failed.is_empty()
    {
        println!("no legacy chat sessions found - nothing to migrate.");
        return Ok(());
    }
    println!(
        "{} {} session(s){}.",
        verb,
        summary.migrated.len(),
        if dry_run { "" } else { " to ATIF" }
    );
    if !summary.skipped_existing.is_empty() {
        println!(
            "{} session(s) already had a trajectory file - left untouched.",
            summary.skipped_existing.len()
        );
    }
    if !summary.failed.is_empty() {
        eprintln!("{} session(s) failed:", summary.failed.len());
        for (id, err) in &summary.failed {
            eprintln!("  {id}: {err}");
        }
        std::process::exit(1);
    }
    Ok(())
}

/// `sven export DIR [--server]`: every local conversation as an ATIF
/// trajectory file, and with `server` those on the signed-in server too,
/// in `DIR/server`.
pub(crate) async fn run_export_command(dir: &std::path::Path, server: bool) -> anyhow::Result<()> {
    let local = sven_session_store::export_sessions(dir)?;
    println!(
        "exported {} local conversation(s) to {}.",
        local.exported.len(),
        dir.display()
    );
    let mut failed = local.failed;
    if server {
        failed.extend(export_server(dir).await?);
    }
    if !failed.is_empty() {
        eprintln!("{} conversation(s) could not be read:", failed.len());
        for (id, err) in &failed {
            eprintln!("  {id}: {err}");
        }
        std::process::exit(1);
    }
    Ok(())
}

/// `sven chats export`: the conversations `ids`, or every one, of this
/// computer as trajectories under `out`, made from their journals.
pub(crate) fn export_chats(ids: &[String], out: &Path) -> anyhow::Result<()> {
    let written = export_journals(&journal_dir(), ids, out)?;
    println!("{written} trajectories in {}", out.display());
    Ok(())
}

/// Writes the trajectories of the conversations `ids` kept under `root` (all
/// when none is named), and answers how many.
fn export_journals(root: &Path, ids: &[String], out: &Path) -> anyhow::Result<usize> {
    let mut kept: Vec<String> = match std::fs::read_dir(root) {
        Ok(dirs) => dirs
            .flatten()
            .filter_map(|dir| dir.file_name().into_string().ok())
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", root.display())),
    };
    if let Some(unknown) = ids.iter().find(|id| !kept.contains(id)) {
        anyhow::bail!(
            "no journal of a conversation {unknown} in {}",
            root.display()
        );
    }
    if !ids.is_empty() {
        kept.retain(|id| ids.contains(id));
    }
    kept.sort();
    let mut written = 0;
    for id in &kept {
        let reader = sven_journal::JournalReader::new(root, id);
        let entries = reader.entries().with_context(|| format!("reading {id}"))?;
        let outputs = LongOutputs::new(&reader);
        for thread in threads(&entries) {
            let made = thread_trajectory(&entries, thread, &mut |part, content| {
                outputs.kept(part, content)
            })?;
            let Some(mut made) = made else { continue };
            made.trajectory.extra = Some(serde_json::json!({"sven": {"origin": {
                "conversation": id, "thread": thread, "run": null,
                "head": entries.last().map_or(0, |e| e.seq), "form": "projected",
                "source_sha256": null, "gaps": made.gaps}}}));
            let dir = out.join(id).join("threads").join(thread);
            for image in &made.images {
                let path = dir.join(&image.path);
                std::fs::create_dir_all(path.parent().unwrap_or(&dir))?;
                std::fs::write(&path, &image.bytes)?;
            }
            std::fs::create_dir_all(&dir)?;
            let mut file = sven_roots::AtomicFile::create_private(&dir.join("trajectory.json"))?;
            outputs.write(&made.trajectory, &mut file)?;
            file.commit(sven_roots::Durability::Durable)?;
            written += 1;
        }
    }
    Ok(written)
}

/// The server half of `sven export --server`: every conversation the person
/// keeps on the signed-in server, into `DIR/server`; what could not be read.
#[cfg(feature = "network")]
async fn export_server(dir: &std::path::Path) -> anyhow::Result<Vec<(String, String)>> {
    let login = sven_remote::login::load()?.ok_or_else(|| {
        anyhow::anyhow!("not signed in to a server; run `sven auth login --server URL` first")
    })?;
    let client = sven_remote::RemoteClient::new(&login.control_url, &login.token)?;
    let into = dir.join("server");
    let remote = sven_remote::export::export_server(&client, &into).await?;
    println!(
        "exported {} conversation(s) from the server to {}.",
        remote.exported.len(),
        into.display()
    );
    Ok(remote.failed)
}

#[cfg(not(feature = "network"))]
async fn export_server(_dir: &std::path::Path) -> anyhow::Result<Vec<(String, String)>> {
    anyhow::bail!(
        "this sven was built without the network, so it cannot read the server's conversations"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_journal::{Body, Journal, Role, Writer};

    /// What an editor's session left, which has no trajectory of its own, is
    /// one after the export; an id nothing was kept of is said.
    #[test]
    fn a_conversation_kept_only_as_a_journal_is_exported() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("journal");
        let journal = Journal::open(&root, "c-1", Writer::host("run")).unwrap();
        journal.record(Body::message(Role::User, "hi")).unwrap();
        journal
            .record(Body::message(Role::Assistant, "hello"))
            .unwrap();
        let out = dir.path().join("out");
        assert_eq!(export_journals(&root, &[], &out).unwrap(), 1);
        let text = std::fs::read_to_string(out.join("c-1/threads/main/trajectory.json")).unwrap();
        let made: atif::Trajectory = serde_json::from_str(&text).unwrap();
        assert_eq!(made.steps.len(), 2);
        assert_eq!(made.extra.unwrap()["sven"]["origin"]["head"], 2);
        assert!(export_journals(&root, &["none".into()], &out).is_err());
    }
}
