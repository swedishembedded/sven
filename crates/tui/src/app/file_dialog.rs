// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The file dialog in the application (SL-SPEC-012 section 14.8): opened to
//! export a conversation as ATIF (FDL-5), to write a copy too large for the
//! terminal's clipboard (CPY-3), or to attach a file (ATT-2). A worker reads
//! each folder and writes each file (RSP-1); the dialog takes every key while
//! it is open, through the key map's `files` scope, and the mouse.

use std::path::{Path, PathBuf};

use ratatui::layout::Rect;

use crate::app::view_host::Answer;
use crate::app::App;
use crate::keymap::Scope;
use crate::keys::Action;
use crate::ui::toast::Toast;
use crate::windows::files::{Chosen, FileDialog, FolderEntry, Listing};

/// What the dialog is open for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DialogFor {
    /// Write the conversation `id` as ATIF (FDL-5).
    ExportAtif { id: String },
    /// Write `text`, too large for the clipboard (CPY-3).
    Copy { text: String },
    /// Attach the chosen file to the message (ATT-2).
    Attach,
}

impl DialogFor {
    /// The purpose whose folder the dialog remembers (FDL-1).
    fn kind(&self) -> &'static str {
        match self {
            Self::ExportAtif { .. } | Self::Copy { .. } => "save",
            Self::Attach => "attach",
        }
    }
}

/// The entries of `dir`, read on a worker.
pub(crate) fn read_folder(dir: &Path) -> Listing {
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) => return Listing::Failed(format!("{} cannot be read: {e}", dir.display())),
    };
    let entries = read
        .flatten()
        .map(|entry| {
            let meta = entry.metadata().ok();
            FolderEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir: meta.as_ref().is_some_and(std::fs::Metadata::is_dir),
                size: meta.as_ref().map_or(0, std::fs::Metadata::len),
                modified: meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|d| i64::try_from(d.as_secs()).ok()),
            }
        })
        .collect();
    Listing::Read(entries)
}

/// A conversation's title made safe as the start of a file name.
fn file_name_of(title: &str) -> String {
    let safe: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = safe.trim_matches('-');
    if trimmed.is_empty() {
        "conversation".into()
    } else {
        trimmed.chars().take(60).collect()
    }
}

impl App {
    /// Opens the dialog for `purpose`, in the folder last used for it in
    /// this session or the one sven started in (FDL-1).
    pub(crate) fn open_file_dialog(&mut self, purpose: DialogFor, title: &str, name: String) {
        let save = purpose.kind() == "save";
        let dir = self
            .ui
            .file_folders
            .get(purpose.kind())
            .cloned()
            .unwrap_or_else(|| self.workdir.clone());
        self.ui.files = Some((FileDialog::new(title, save, dir.clone(), name), purpose));
        self.list_folder(dir);
    }

    /// The export of conversation `id`, titled `title`: the save dialog,
    /// with the title as the proposed name (FDL-3, FDL-5).
    pub(crate) fn export_conversation(&mut self, id: String, title: &str) {
        let name = format!("{}.atif.json", file_name_of(title));
        self.open_file_dialog(DialogFor::ExportAtif { id }, "Export as ATIF", name);
    }

    /// Asks a worker for the listing of `dir`, the newest request of the
    /// dialog.
    fn list_folder(&mut self, dir: PathBuf) {
        self.ui.file_requests += 1;
        let generation = self.ui.file_requests;
        if let Some((dialog, _)) = self.ui.files.as_mut() {
            dialog.opening(dir.clone(), generation);
        }
        self.background.spawn(move || {
            let listing = read_folder(&dir);
            Answer::Folder {
                generation,
                dir,
                listing,
            }
        });
    }

    /// A folder's listing came from the worker.
    pub(crate) fn folder_listed(&mut self, generation: u64, dir: &Path, listing: Listing) {
        self.picker_listed(generation, &listing);
        if let Some((dialog, _)) = self.ui.files.as_mut() {
            dialog.listed(generation, dir, listing);
        }
    }

    /// A key while the dialog is open; whether to quit.
    pub(crate) async fn handle_file_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let Some(action) = self.overlay_key(k, Scope::Files) else {
            return false;
        };
        let home = sven_roots::home_dir();
        let Some((dialog, _)) = self.ui.files.as_mut() else {
            return false;
        };
        // A question to replace a file takes `y`, and anything else drops it.
        if let Some(path) = dialog.replacing.take() {
            if action == Action::InputChar('y') {
                self.finish_file(path);
            }
            return false;
        }
        let chosen = match action {
            Action::ModalCancel => {
                self.ui.files = None;
                return false;
            }
            Action::ModalUp | Action::ModalDown => {
                dialog.step(action == Action::ModalDown);
                Chosen::Nothing
            }
            Action::ModalConfirm => dialog.choose(),
            Action::InputBackspace => dialog.back(),
            Action::FilesComplete => dialog.complete(),
            Action::FilesHidden => {
                dialog.hidden = !dialog.hidden;
                dialog.selected = 0;
                Chosen::Nothing
            }
            Action::InputChar(c) => dialog.typed(c, home.as_deref()),
            _ => Chosen::Nothing,
        };
        self.carry_out(chosen);
        false
    }

    /// A click while the dialog is open: on a row it moves the highlight, on
    /// the highlighted row it chooses it (FDL-2).
    pub(crate) fn file_mouse(&mut self, mouse: &crossterm::event::MouseEvent) -> bool {
        let rect = self.file_dialog_rect();
        let Some((dialog, _)) = self.ui.files.as_mut() else {
            return false;
        };
        if mouse.kind != crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left)
        {
            return true;
        }
        let Some(row) = dialog.row_at(rect, mouse.column, mouse.row) else {
            return true;
        };
        if row == dialog.selected {
            let chosen = dialog.choose();
            self.carry_out(chosen);
        } else {
            dialog.selected = row;
        }
        true
    }

    /// What a choice in the dialog leads to.
    fn carry_out(&mut self, chosen: Chosen) {
        match chosen {
            Chosen::Nothing | Chosen::Replace(_) => {}
            Chosen::Open(dir) => self.list_folder(dir),
            Chosen::File(path) => self.finish_file(path),
        }
    }

    /// The file chosen: the dialog closes, its folder is remembered, and a
    /// worker writes the export or the copy, or the file is attached.
    fn finish_file(&mut self, path: PathBuf) {
        let Some((dialog, purpose)) = self.ui.files.take() else {
            return;
        };
        self.ui
            .file_folders
            .insert(purpose.kind(), dialog.dir.clone());
        match purpose {
            DialogFor::ExportAtif { id } => self.background.spawn(move || {
                Answer::Written(
                    sven_session_store::export_session_to(&id, &path)
                        .map(|()| format!("Exported the conversation to {}", path.display()))
                        .map_err(|e| format!("{e:#}")),
                )
            }),
            DialogFor::Copy { text } => self.background.spawn(move || {
                Answer::Written(
                    std::fs::write(&path, text)
                        .map(|()| format!("Wrote it to {}", path.display()))
                        .map_err(|e| format!("{}: {e}", path.display())),
                )
            }),
            DialogFor::Attach => {
                let bytes = match &dialog.listing {
                    Listing::Read(entries) => path
                        .file_name()
                        .and_then(|n| entries.iter().find(|e| *e.name == *n))
                        .map_or(0, |e| usize::try_from(e.size).unwrap_or(usize::MAX)),
                    _ => 0,
                };
                self.attach_path(path, bytes);
            }
        }
    }

    /// What a worker's write said.
    pub(crate) fn written(&mut self, said: Result<String, String>) {
        self.ui.push_toast(match said {
            Ok(words) => Toast::success(words),
            Err(why) => Toast::info(format!("not written: {why}")),
        });
    }

    /// Where the dialog is drawn: centred, most of the screen.
    pub(crate) fn file_dialog_rect(&self) -> Rect {
        let screen = self.ui.screen_area;
        let width = (screen.width * 4 / 5).clamp(20.min(screen.width), screen.width);
        let height = (screen.height * 4 / 5).clamp(6.min(screen.height), screen.height);
        Rect::new(
            screen.x + (screen.width - width) / 2,
            screen.y + (screen.height - height) / 2,
            width,
            height,
        )
    }

    /// Draws the open dialog over everything else (FLT-1).
    pub(crate) fn draw_file_dialog(&self, buf: &mut ratatui::buffer::Buffer) {
        if let Some((dialog, _)) = &self.ui.files {
            dialog.draw(self.file_dialog_rect(), buf, self.ascii());
        }
    }
}
