// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for giving coding agents the
// context a person already has, for its clients. If your team needs
// expertise in terminal interfaces for agent runtimes then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The service the terminal is signed in to, as the attachment picker sees
//! it (SL-SPEC-012 ATT-2 to ATT-5): what can be attached for a text, and the
//! content of a chosen item, read when the message is sent. The application
//! is handed one when sven is signed in, and none otherwise; a test hands
//! it a stand-in.

use std::sync::Arc;

use futures::future::BoxFuture;

use crate::app::view_host::Answer;
use crate::app::App;
use crate::ui::input_pane::AttachmentKind;
use crate::ui::toast::Toast;

/// One thing of the service that can be attached, as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceChoice {
    /// The heading it stands under ("Your knowledge", "Files", ...).
    pub group: String,
    pub title: String,
    /// What it is, whose, and how it was found.
    pub detail: String,
    /// What the message carries it by (`entity:<id>`, `conversation:<id>`, ...).
    pub reference: String,
}

/// The service's choices for one text. `knowledge_away`: part of the
/// service did not answer, and the rest stands alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceChoices {
    pub choices: Vec<ServiceChoice>,
    pub knowledge_away: bool,
}

/// The content of an item, read for a message: its file name and bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceContent {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// The service, behind which sits its HTTP client, or a test's stand-in.
/// An error is a sentence for the person.
pub trait AttachService: Send + Sync {
    /// What can be attached for `typed` (all of it for an empty text).
    fn choices(&self, typed: String) -> BoxFuture<'static, Result<ServiceChoices, String>>;
    /// The content of the item `reference`.
    fn content(&self, reference: String) -> BoxFuture<'static, Result<ServiceContent, String>>;
}

/// The service as the application holds it.
pub type SharedAttachService = Arc<dyn AttachService>;

/// Where the content of an item read for a message is kept, beside long
/// pastes: the message names this file, never the content (ATT-5).
fn read_dir() -> std::path::PathBuf {
    crate::app::input_state::pastes_dir().join("attached")
}

/// A file name for `name`, safe in one folder: no path, never empty, and
/// made distinct by `stamp` and the item's place in the message.
fn kept_name(stamp: u64, place: usize, name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let safe = safe.trim_matches(['-', '.']);
    format!(
        "{stamp}-{place}-{}",
        if safe.is_empty() { "item" } else { safe }
    )
}

impl App {
    /// When the box holds items of the service not read yet, starts reading
    /// them and says so; the message is sent once they are
    /// ([`Self::references_read`]). Whether it started.
    pub(crate) fn read_references_first(&mut self) -> bool {
        let wanted: Vec<String> = self
            .input
            .attachments
            .iter()
            .filter_map(|a| match &a.kind {
                AttachmentKind::Reference { reference } => Some(reference.clone()),
                _ => None,
            })
            .collect();
        if wanted.is_empty() {
            return false;
        }
        if self.ui.reading_references.is_some() {
            return true;
        }
        let Some(service) = self.attach_service.clone() else {
            self.ui.push_toast(Toast::error(
                "Not sent: sign in (sven auth login) to send items of the service",
            ));
            return true;
        };
        self.ui.file_requests += 1;
        let generation = self.ui.file_requests;
        self.ui.reading_references = Some(generation);
        self.ui
            .push_toast(Toast::info("Reading the attached items…"));
        self.background.spawn_async(async move {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let dir = read_dir();
            let mut kept = Vec::new();
            for (place, reference) in wanted.into_iter().enumerate() {
                let read = async {
                    let content = service.content(reference.clone()).await?;
                    tokio::fs::create_dir_all(&dir)
                        .await
                        .map_err(|e| format!("{}: {e}", dir.display()))?;
                    let path = dir.join(kept_name(stamp, place, &content.name));
                    tokio::fs::write(&path, &content.bytes)
                        .await
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    Ok::<_, String>((path, content.bytes.len()))
                };
                match read.await {
                    Ok(file) => kept.push(file),
                    Err(why) => {
                        return Answer::Read {
                            generation,
                            answer: Err(why),
                        }
                    }
                }
            }
            Answer::Read {
                generation,
                answer: Ok(kept),
            }
        });
        true
    }

    /// The items of the message were read, or one could not be: each pill
    /// becomes the file it was read to and the message is sent; otherwise
    /// nothing is sent, the draft and the pills stay, and the reason is said.
    pub(crate) async fn references_read(
        &mut self,
        generation: u64,
        answer: Result<Vec<(std::path::PathBuf, usize)>, String>,
    ) {
        if self.ui.reading_references != Some(generation) {
            return;
        }
        self.ui.reading_references = None;
        let files = match answer {
            Ok(files) => files,
            Err(why) => {
                self.ui.push_toast(Toast::error(format!("Not sent: {why}")));
                return;
            }
        };
        let mut files = files.into_iter();
        for attachment in &mut self.input.attachments {
            if matches!(attachment.kind, AttachmentKind::Reference { .. }) {
                if let Some((path, bytes)) = files.next() {
                    *attachment = attachment.clone().fetched(path, bytes);
                }
            }
        }
        // A message with an item begins with the item's line, never a command: it cannot ask to quit.
        let _ = self.submit_the_box().await;
    }
}
