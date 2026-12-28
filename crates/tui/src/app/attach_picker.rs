// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for giving coding agents the
// context a person already has, for its clients. If your team needs
// expertise in terminal interfaces for agent runtimes then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The attachment picker (SL-SPEC-012 ATT-1 to ATT-4): what can go with the
//! message, under headings. "This computer" lists the files of the folder
//! sven started in that match what is typed, after "Browse…", which opens the
//! file dialog. Signed in, the service's choices follow, each kind under its
//! heading, asked again for each character typed with the newest answer
//! only shown (ATT-3); a chosen one is attached as a reference, whose content
//! is read when the message is sent (`attach_service.rs`). A worker reads the
//! folder; the picker takes every key while it is open, through the key
//! map's `files` scope.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    widgets::{Block, Borders, Clear, Widget},
};

use crate::app::file_dialog::DialogFor;
use crate::app::view_host::Answer;
use crate::app::App;
use crate::keymap::Scope;
use crate::keys::Action;
use crate::windows::files::Listing;

/// How many files of this computer the picker lists.
const LOCAL_ROWS: usize = 8;

/// What the picker says in place of the service's choices without a sign-in.
pub(crate) const SIGN_IN_ADDS: &str =
    "Sign in (sven auth login) to attach your knowledge, files and conversations";

/// An open picker: what is typed, the start folder's files, the highlight.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AttachPicker {
    pub typed: String,
    pub local: Listing,
    pub selected: usize,
    /// The generation of the listing it waits for.
    pub waiting: u64,
    /// Opened by `@` at this byte of the input box: what is typed after it
    /// is the filter, and the choice's name takes the `@`'s place.
    pub at: Option<usize>,
    /// Whether sven is signed in to a service whose choices the picker asks.
    pub signed_in: bool,
    /// The service's newest answer: its choices, or what went wrong.
    pub service: Option<Result<crate::app::attach_service::ServiceChoices, String>>,
    /// The generation of the service's answer it waits for.
    pub service_waiting: u64,
}

/// One row of the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickRow {
    Heading(String),
    Browse,
    /// A file of this computer, by its name in the start folder.
    File(String),
    /// The service's choice of this index in its newest answer.
    Service(usize),
    /// A line to read, not to choose: what a sign-in adds, or the service's
    /// error.
    Notice(String),
}

impl AttachPicker {
    /// The rows: each heading, then its choices that match what is typed.
    pub(crate) fn rows(&self) -> Vec<PickRow> {
        let mut rows = vec![PickRow::Heading("This computer".into()), PickRow::Browse];
        if let Listing::Read(entries) = &self.local {
            let typed = self.typed.to_lowercase();
            let mut files: Vec<&str> = entries
                .iter()
                .filter(|e| !e.is_dir && !e.name.starts_with('.'))
                .map(|e| e.name.as_str())
                .filter(|n| n.to_lowercase().contains(&typed))
                .collect();
            files.sort_unstable();
            rows.extend(
                files
                    .into_iter()
                    .take(LOCAL_ROWS)
                    .map(|n| PickRow::File(n.to_string())),
            );
        }
        match (&self.service, self.signed_in) {
            (_, false) => rows.push(PickRow::Notice(SIGN_IN_ADDS.into())),
            (Some(Err(said)), true) => rows.push(PickRow::Notice(said.clone())),
            (Some(Ok(found)), true) => {
                let mut heading: Option<&str> = None;
                for (index, choice) in found.choices.iter().enumerate() {
                    if heading != Some(choice.group.as_str()) {
                        heading = Some(choice.group.as_str());
                        rows.push(PickRow::Heading(choice.group.clone()));
                    }
                    rows.push(PickRow::Service(index));
                }
                if found.knowledge_away {
                    rows.push(PickRow::Notice(
                        "Knowledge does not answer at the moment".into(),
                    ));
                }
            }
            (None, true) => {}
        }
        rows
    }

    /// The service's choice of `index` in its newest answer.
    pub(crate) fn service_choice(
        &self,
        index: usize,
    ) -> Option<&crate::app::attach_service::ServiceChoice> {
        match &self.service {
            Some(Ok(found)) => found.choices.get(index),
            _ => None,
        }
    }

    /// Moves the highlight to the next choice down, or up, past headings.
    fn step(&mut self, down: bool) {
        let rows = self.rows();
        let choices: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| !matches!(r, PickRow::Heading(_) | PickRow::Notice(_)))
            .map(|(i, _)| i)
            .collect();
        let at = choices
            .iter()
            .position(|i| *i == self.selected)
            .unwrap_or(0);
        let next = if down {
            (at + 1).min(choices.len().saturating_sub(1))
        } else {
            at.saturating_sub(1)
        };
        self.selected = choices.get(next).copied().unwrap_or(1);
    }
}

impl App {
    /// `Attach` (ATT-1): opens the picker for the chat in use and asks a
    /// worker for the start folder's files.
    pub(crate) fn open_attach_picker(&mut self) {
        self.ui.file_requests += 1;
        let generation = self.ui.file_requests;
        self.ui.attach = Some(AttachPicker {
            typed: String::new(),
            local: Listing::Loading,
            selected: 1,
            waiting: generation,
            at: None,
            signed_in: self.attach_service.is_some(),
            service: None,
            service_waiting: 0,
        });
        self.ask_service_choices();
        let dir = self.workdir.clone();
        self.background.spawn(move || {
            let listing = crate::app::file_dialog::read_folder(&dir);
            Answer::Folder {
                generation,
                dir,
                listing,
            }
        });
    }

    /// Asks the service for the choices of the picker's text, off the
    /// drawing task; only the newest answer is shown (ATT-3, RSP-3).
    fn ask_service_choices(&mut self) {
        let Some(service) = self.attach_service.clone() else {
            return;
        };
        self.ui.file_requests += 1;
        let generation = self.ui.file_requests;
        let Some(picker) = self.ui.attach.as_mut() else {
            return;
        };
        picker.service_waiting = generation;
        let typed = picker.typed.clone();
        self.background.spawn_async(async move {
            Answer::ServiceChoices {
                generation,
                answer: service.choices(typed).await,
            }
        });
    }

    /// The service's choices came for the picker.
    pub(crate) fn picker_service_listed(
        &mut self,
        generation: u64,
        answer: Result<crate::app::attach_service::ServiceChoices, String>,
    ) {
        if let Some(picker) = self.ui.attach.as_mut() {
            if picker.service_waiting == generation {
                picker.service = Some(answer);
            }
        }
    }

    /// The start folder's files came for the picker.
    pub(crate) fn picker_listed(&mut self, generation: u64, listing: &Listing) {
        if let Some(picker) = self.ui.attach.as_mut() {
            if picker.waiting == generation {
                picker.local = listing.clone();
            }
        }
    }

    /// A key while the picker is open (ATT-2, ATT-4); whether to quit.
    pub(crate) async fn handle_picker_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let Some(action) = self.overlay_key(k, Scope::Files) else {
            return false;
        };
        let Some(picker) = self.ui.attach.as_mut() else {
            return false;
        };
        match action {
            // Closed: what was typed after an `@` stays in the input box.
            Action::ModalCancel => {
                if let Some((at, typed)) = picker.at.map(|at| (at, picker.typed.clone())) {
                    let end = at + 1;
                    self.input.buffer.insert_str(end, &typed);
                    self.input.cursor = end + typed.len();
                }
                self.ui.attach = None;
            }
            Action::ModalUp | Action::ModalDown => picker.step(action == Action::ModalDown),
            Action::InputBackspace => {
                picker.typed.pop();
                picker.selected = 1;
                self.ask_service_choices();
            }
            Action::InputChar(c) => {
                picker.typed.push(c);
                picker.selected = 1;
                self.ask_service_choices();
            }
            Action::ModalConfirm => {
                let row = picker.rows().get(picker.selected).cloned();
                let size = |name: &str| match &picker.local {
                    Listing::Read(entries) => entries
                        .iter()
                        .find(|e| e.name == name)
                        .map_or(0, |e| usize::try_from(e.size).unwrap_or(usize::MAX)),
                    _ => 0,
                };
                let bytes = match &row {
                    Some(PickRow::File(name)) => size(name),
                    _ => 0,
                };
                let at = picker.at;
                let service = match &row {
                    Some(PickRow::Service(index)) => picker.service_choice(*index).cloned(),
                    _ => None,
                };
                self.ui.attach = None;
                match row {
                    Some(PickRow::Browse) => {
                        self.open_file_dialog(DialogFor::Attach, "Attach a file", String::new());
                    }
                    Some(PickRow::File(name)) => {
                        // After an `@`, the sentence names what it means.
                        if let Some(at) = at {
                            self.input
                                .buffer
                                .replace_range(at..=at, &format!("{name} "));
                            self.input.cursor = at + name.len() + 1;
                        }
                        let path = self.workdir.join(name);
                        self.attach_path(path, bytes);
                    }
                    Some(PickRow::Service(_)) => {
                        if let Some(choice) = service {
                            if let Some(at) = at {
                                let said = choice
                                    .title
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                self.input
                                    .buffer
                                    .replace_range(at..=at, &format!("{said} "));
                                self.input.cursor = at + said.len() + 1;
                            }
                            self.input.attachments.push(
                                crate::ui::input_pane::InputAttachment::reference(
                                    choice.title,
                                    choice.reference,
                                ),
                            );
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        false
    }

    /// Attaches the file at `path` to the message: an image as an image,
    /// any other file as text of `bytes` bytes, read when it is sent.
    pub(crate) fn attach_path(&mut self, path: std::path::PathBuf, bytes: usize) {
        let attachment = if crate::app::input_state::is_image_path(&path) {
            crate::ui::input_pane::InputAttachment::new(path)
        } else {
            crate::ui::input_pane::InputAttachment::text(path, bytes)
        };
        self.input.attachments.push(attachment);
    }

    /// Draws the open picker over everything else (FLT-1).
    pub(crate) fn draw_attach_picker(&self, buf: &mut Buffer) {
        let Some(picker) = &self.ui.attach else {
            return;
        };
        let screen = self.ui.screen_area;
        let width = screen.width.min(70);
        let rows = picker.rows();
        let height = (u16::try_from(rows.len()).unwrap_or(u16::MAX) + 3).min(screen.height);
        let rect = Rect::new(
            screen.x + (screen.width - width) / 2,
            screen.y + screen.height.saturating_sub(height) / 2,
            width,
            height,
        );
        Clear.render(rect, buf);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" Attach · {}▏ ", picker.typed));
        let inner = block.inner(rect);
        block.render(rect, buf);
        for (i, row) in rows.iter().enumerate() {
            let y = inner.y + u16::try_from(i).unwrap_or(u16::MAX);
            if y >= inner.bottom() {
                break;
            }
            let (words, style) = match row {
                PickRow::Heading(h) => (h.clone(), Style::default().add_modifier(Modifier::DIM)),
                PickRow::Browse => ("  Browse…".to_string(), Style::default()),
                PickRow::File(n) => (format!("  {n}"), Style::default()),
                PickRow::Service(index) => (
                    picker.service_choice(*index).map_or_else(String::new, |c| {
                        if c.detail.is_empty() {
                            format!("  {}", c.title)
                        } else {
                            format!("  {} · {}", c.title, c.detail)
                        }
                    }),
                    Style::default(),
                ),
                PickRow::Notice(said) => (
                    format!("  {said}"),
                    Style::default().add_modifier(Modifier::DIM),
                ),
            };
            let style = if i == picker.selected {
                style.add_modifier(Modifier::REVERSED)
            } else {
                style
            };
            buf.set_stringn(
                inner.x + 1,
                y,
                words,
                usize::from(inner.width.saturating_sub(2)),
                style,
            );
        }
        if matches!(picker.local, Listing::Loading) {
            buf.set_string(
                inner.x + 1,
                inner.bottom().saturating_sub(1),
                "loading…",
                Style::default(),
            );
        }
    }
}
