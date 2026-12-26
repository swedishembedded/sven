// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for people to take their own agent
// records with them, for its clients. If your team needs expertise in data
// portability of agent platforms then you can procure our services by sending
// an email to info@swedishembedded.com.
//! `sven rc export`: the signed-in person's own conversations, as execution
//! directories a model can learn from.

use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::path::Path;

use sven_remote::rc_export::{export, list, read_export, Source};
use uuid::Uuid;

/// The exit status of an export that lacks something it should hold.
const EXIT_GAPS: i32 = 3;

/// Exports `conversations`, or every one with `all`, into `out`; with
/// neither, prints what there is to export.
pub(crate) async fn export_conversations(
    conversations: &[Uuid],
    all: bool,
    out: Option<&Path>,
) -> anyhow::Result<()> {
    let login = super::remote::signed_in()?;
    let client = sven_remote::RemoteClient::new(&login.control_url, &login.token)?;
    let (owner_ref, mut found) = list(&client).await?;
    if !all && conversations.is_empty() {
        for conversation in &found {
            println!(
                "{}  {}",
                conversation.id,
                sven_remote::printable::printable(&conversation.title)
            );
        }
        eprintln!("Name the conversations to export, or pass --all, with --out DIR.");
        return Ok(());
    }
    if let Some(unknown) = conversations
        .iter()
        .find(|id| !found.iter().any(|c| c.id == **id))
    {
        anyhow::bail!("you have no conversation {unknown} in {}", login.account);
    }
    if !all {
        found.retain(|c| conversations.contains(&c.id));
    }
    let Some(out) = out else {
        anyhow::bail!("say where to: --out DIR");
    };
    if read_export(out)?.is_none() && !allowed(found.len(), out)? {
        return Ok(());
    }
    let source = Source {
        client: &client,
        server: &login.server,
        account: &login.account,
    };
    let total = found.len();
    let (mut done, mut lacking) = (0, 0);
    export(&source, &owner_ref, &found, out, |conversation, made| {
        done += 1;
        lacking += usize::from(!made.gaps.is_empty());
        let gaps = match made.gaps.len() {
            0 => String::new(),
            n => format!(", {n} gap(s)"),
        };
        eprintln!(
            "[{done}/{total}] {}  {} thread(s), {} run(s){gaps}",
            conversation.id, made.threads, made.runs
        );
    })
    .await?;
    println!("{}", out.display());
    if lacking > 0 {
        eprintln!(
            "{lacking} conversation(s) lack something that happened: see `gaps` in {}.",
            out.join(sven_remote::rc_export::EXPORT_FILE).display()
        );
        std::process::exit(EXIT_GAPS);
    }
    Ok(())
}

/// Says what an export means, and asks at a terminal. Without one the
/// command line is the person's word.
fn allowed(count: usize, out: &Path) -> anyhow::Result<bool> {
    eprintln!(
        "Exporting {count} of your conversations to {} allows training your own models on them.\n\
         The files hold everything that was said and done, which can include secrets a tool\n\
         printed. Deleting a conversation on the server does not delete its export.",
        out.display()
    );
    if !std::io::stdin().is_terminal() {
        return Ok(true);
    }
    eprint!("Export? [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}
