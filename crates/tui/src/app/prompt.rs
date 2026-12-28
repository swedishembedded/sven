// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! A line the person writes, as a float over the screen (SL-SPEC-012
//! FLT-1): a label, a proposed text, `Enter` to take it and `Esc` to drop
//! it. It takes every key while it is open, through the key map's text-line
//! scope.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    widgets::{Block, Borders, Clear, Widget},
};

use crate::app::App;
use crate::keymap::Scope;
use crate::keys::Action;

/// What the written line is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Prompted {
    /// The name to save the tab's layout under (LAY-7).
    LayoutName,
    /// `y` replaces the configured layout of this name (LAY-7).
    ReplaceLayout(String),
}

/// An open prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Prompt {
    pub label: String,
    pub text: String,
    pub purpose: Prompted,
}

impl App {
    /// A key while a prompt is open; whether to quit.
    pub(crate) async fn handle_prompt_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let Some(action) = self.overlay_key(k, Scope::PickerText) else {
            return false;
        };
        let Some(prompt) = self.ui.prompt.as_mut() else {
            return false;
        };
        match action {
            Action::ModalCancel => self.ui.prompt = None,
            Action::InputBackspace => {
                prompt.text.pop();
            }
            Action::InputChar(c) => {
                // A question of yes or no takes its answer at once.
                if let Prompted::ReplaceLayout(name) = &prompt.purpose {
                    let name = name.clone();
                    self.ui.prompt = None;
                    if c == 'y' {
                        self.write_layout(&name);
                    }
                    return false;
                }
                prompt.text.push(c);
            }
            Action::ModalConfirm => {
                let Some(prompt) = self.ui.prompt.take() else {
                    return false;
                };
                self.prompt_taken(prompt);
            }
            _ => {}
        }
        false
    }

    /// What the line written means, once taken.
    fn prompt_taken(&mut self, prompt: Prompt) {
        match prompt.purpose {
            Prompted::LayoutName => self.layout_named(prompt.text.trim()),
            Prompted::ReplaceLayout(name) => self.write_layout(&name),
        }
    }

    /// Draws the open prompt, centred, over everything else (FLT-1).
    pub(crate) fn draw_prompt(&self, buf: &mut Buffer) {
        let Some(prompt) = &self.ui.prompt else {
            return;
        };
        let area = buf.area;
        let width = area.width.min(64);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + area.height / 3,
            width,
            3.min(area.height),
        );
        Clear.render(rect, buf);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", prompt.label));
        let inner = block.inner(rect);
        block.render(rect, buf);
        buf.set_stringn(
            inner.x + 1,
            inner.y,
            format!("{}▏", prompt.text),
            usize::from(inner.width.saturating_sub(1)),
            Style::default().add_modifier(Modifier::BOLD),
        );
    }
}
