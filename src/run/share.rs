// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping an auditable record of
// agent work done in a terminal for its clients. If your team needs
// expertise in agent records and audit then you can procure our services by
// sending an email to info@swedishembedded.com.
//! `sven share <session>`: a session kept on this machine shared with the
//! server it is signed in to, with its full history (SL-SPEC-004 TUI-33,
//! D-24). It is the same upload a recorded terminal makes, from the first
//! entry, into a conversation with the session's own id that the server keeps
//! hidden until every entry is stored.

use anyhow::Context as _;
use sven_remote::recorder::{Recording, RecordingStart};
use uuid::Uuid;

pub(crate) async fn share_session(session: &str) -> anyhow::Result<()> {
    let login = sven_remote::login::load()?.ok_or_else(|| {
        anyhow::anyhow!("not signed in to a server; run `sven auth login --server URL` first")
    })?;
    let path = sven_session_store::resolve_session_id(session)?;
    let id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| Uuid::parse_str(stem).ok())
        .with_context(|| format!("{} does not name a session sven can share", path.display()))?;
    let trajectory = sven_session_store::load_session_from(&path)?;
    let meta = sven_session_store::SvenSessionMeta::from_trajectory(&trajectory);
    let root = sven_session_store::journal_dir();
    anyhow::ensure!(
        root.join(id.to_string()).exists(),
        "session {id} has no journal on this machine (it was saved by a sven before journals were kept)"
    );
    let journal = sven_frontend::journal::open_in(&root, &id.to_string())
        .with_context(|| format!("session {id} is open in another sven; close it there first"))?;
    let directory = meta
        .as_ref()
        .and_then(|m| m.working_directory.clone())
        .map(std::path::PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    let entries = journal.last_seq();
    let recording = Recording::start(RecordingStart {
        control_url: &login.control_url,
        token: &login.token,
        session: id,
        directory: &directory,
        journal_root: &root,
        journal,
        run: sven_frontend::journal::host_run(),
        origin: "imported",
        labels: meta.as_ref().map(|m| m.labels.clone()).unwrap_or_default(),
        title: meta.map(|m| m.title),
        elsewhere: None,
    })
    .await?;
    recording.finish_import().await?;
    println!(
        "shared session {id} ({entries} entries) with {}",
        login.server
    );
    Ok(())
}
