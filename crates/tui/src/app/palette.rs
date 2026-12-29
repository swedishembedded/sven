// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements discoverable, keyboard-driven tools for
// engineers for its clients. If your team needs expertise in terminal
// interfaces then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The command palette (SL-SPEC-004 TUI-12): every action of the pane in
//! focus and the global ones with its key, every slash command, and what
//! the person can do to the conversation now, with the reason when not.
//! Typing filters it.

use sven_interaction::actions::{Action as Do, Selection};

use super::App;
use crate::commands::completion::fuzzy_score;
use crate::keymap::Scope;
use crate::keys::Action;
pub(crate) use crate::ui::palette::{PaletteEntry, PaletteRun};

/// The palette while it is open.
#[derive(Debug, Clone, Default)]
pub(crate) struct PaletteState {
    pub filter: String,
    pub selected: usize,
}

pub(crate) use crate::views::TERMINAL_CAPABILITIES;

impl App {
    /// Every entry, before the filter.
    pub(crate) fn palette_entries(&self) -> Vec<PaletteEntry> {
        let pane = self.key_context().pane;
        let mut out: Vec<PaletteEntry> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        // The input box's own keys edit text; they are not what a person
        // looks for in a palette.
        let scopes: &[Scope] = if pane == Scope::Input {
            &[Scope::Global]
        } else {
            &[Scope::Global, pane]
        };
        for &scope in scopes {
            for (keys, help) in self.keymap.in_scope(scope) {
                if seen.contains(&help) {
                    continue;
                }
                seen.push(help.clone());
                if let Some(action) = self.keymap.action_for(scope, &keys) {
                    out.push(PaletteEntry {
                        label: help,
                        detail: keys,
                        run: PaletteRun::Action(action),
                    });
                }
            }
        }
        if let Some(snapshot) = self.active_snapshot() {
            for a in sven_interaction::available_actions(
                snapshot,
                &Selection::Conversation,
                TERMINAL_CAPABILITIES,
            ) {
                let (label, run) = match a.action {
                    Do::Steer => (
                        "Steer the running answer",
                        PaletteRun::Action(Action::FocusInput),
                    ),
                    Do::Cancel => ("Stop the agent", PaletteRun::Action(Action::InterruptAgent)),
                    Do::ChangeGoal => ("Change the goal", PaletteRun::Command("/goal ".into())),
                    Do::ClearGoal => ("Clear the goal", PaletteRun::Command("/goal clear".into())),
                    _ => continue,
                };
                match (a.available, a.reason) {
                    (true, _) => out.push(PaletteEntry {
                        label: label.into(),
                        detail: String::new(),
                        run,
                    }),
                    (false, Some(reason)) => out.push(PaletteEntry {
                        label: label.into(),
                        detail: reason,
                        run: PaletteRun::Unavailable,
                    }),
                    (false, None) => {}
                }
            }
        }
        // The loop's main control (TRM-4): "Play the loop" or "Pause the
        // loop", with the reason when it does not work now.
        if let Some(pane) = self
            .active_snapshot()
            .and_then(|s| sven_interaction::loop_pane(s, TERMINAL_CAPABILITIES))
        {
            let main = &pane.header.main;
            let label = match main.action {
                Do::Pause => "Pause the loop",
                Do::Start if pane.header.state == sven_interaction::LoopState::Ready => {
                    "Play the loop"
                }
                Do::Start => "Run the loop again",
                _ => "Play the loop",
            };
            out.push(match (main.available, &main.reason) {
                (true, _) => PaletteEntry {
                    label: label.into(),
                    detail: String::new(),
                    run: PaletteRun::Action(Action::WorkPlay),
                },
                (false, reason) => PaletteEntry {
                    label: label.into(),
                    detail: reason.clone().unwrap_or_default(),
                    run: PaletteRun::Unavailable,
                },
            });
        }
        // The layouts, and saving the tab's own (SL-SPEC-012 LAY-6, LAY-7).
        for (name, _) in self.layout_choices() {
            out.push(PaletteEntry {
                label: format!("Layout: {name}"),
                detail: String::new(),
                run: PaletteRun::Layout(name),
            });
        }
        out.push(PaletteEntry {
            label: "Save layout as".into(),
            detail: "the tab's arrangement, to paste into the configuration".into(),
            run: PaletteRun::Action(Action::SaveLayout),
        });
        // The catalog's commands (SL-SPEC-011 TRM-1): each with its
        // namespace; one that cannot run here shows its reason (D-17).
        if let Some(generation) = self.command_registry.generation() {
            for line in sven_catalog::menu(generation, "", &[]) {
                let name = if line.bare {
                    line.path.clone()
                } else {
                    line.qualified.clone()
                };
                let entry = match &line.readiness {
                    sven_catalog::Readiness::Unavailable { reason, r#move } => PaletteEntry {
                        label: line.description.clone(),
                        detail: match r#move {
                            Some(mv) => format!(
                                "/{name} - {reason}. {}",
                                crate::commands::catalog::move_hint(mv)
                            ),
                            None => format!("/{name} - {reason}"),
                        },
                        run: PaletteRun::Unavailable,
                    },
                    _ => PaletteEntry {
                        label: format!("{}  [{}]", line.description, line.namespace),
                        detail: format!("/{name}"),
                        run: PaletteRun::Command(format!("/{name} ")),
                    },
                };
                out.push(entry);
            }
            return out;
        }
        let mut commands: Vec<(String, String)> = self
            .command_registry
            .iter()
            .map(|c| (c.name().to_string(), c.description().to_string()))
            .collect();
        commands.sort();
        for (name, description) in commands {
            out.push(PaletteEntry {
                label: description,
                detail: format!("/{name}"),
                run: PaletteRun::Command(format!("/{name} ")),
            });
        }
        out
    }

    /// The entries the filter keeps, best match first.
    pub(crate) fn palette_shown(&self) -> Vec<PaletteEntry> {
        let Some(state) = &self.ui.palette else {
            return Vec::new();
        };
        if state.filter.is_empty() {
            return self.palette_entries();
        }
        let mut scored: Vec<(usize, PaletteEntry)> = self
            .palette_entries()
            .into_iter()
            .filter_map(|e| {
                // Label and keys or command are scored apart: one string
                // would let the label's letters win over a command's name.
                let score = fuzzy_score(&state.filter, &e.label)
                    .max(fuzzy_score(&state.filter, &e.detail))?;
                Some((score, e))
            })
            .collect();
        scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        scored.into_iter().map(|(_, e)| e).collect()
    }

    pub(crate) fn open_palette(&mut self) {
        self.ui.palette = Some(PaletteState::default());
    }

    /// A key map action while the palette is open; `Some` is an action to
    /// run once it closed.
    pub(crate) fn palette_action(&mut self, action: Action) -> Option<PaletteRun> {
        let count = self.palette_shown().len();
        let state = self.ui.palette.as_mut()?;
        match action {
            Action::ModalCancel => self.ui.palette = None,
            Action::ModalUp => state.selected = state.selected.saturating_sub(1),
            Action::ModalDown => state.selected = (state.selected + 1).min(count.saturating_sub(1)),
            Action::InputChar(c) => {
                state.filter.push(c);
                state.selected = 0;
            }
            Action::InputBackspace => {
                state.filter.pop();
                state.selected = 0;
            }
            Action::ModalConfirm => {
                let selected = state.selected;
                let entry = self.palette_shown().into_iter().nth(selected)?;
                if entry.run == PaletteRun::Unavailable {
                    return None;
                }
                self.ui.palette = None;
                return Some(entry.run);
            }
            _ => {}
        }
        None
    }

    /// A key while the command palette is open: it filters, moves or runs.
    pub(crate) async fn handle_palette_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let Some(action) = self.overlay_key(k, Scope::Palette) else {
            return false;
        };
        match self.palette_action(action) {
            Some(PaletteRun::Action(action)) => self.dispatch(action).await,
            Some(PaletteRun::Layout(name)) => {
                self.apply_layout(&name).await;
                false
            }
            Some(PaletteRun::Command(command)) => {
                self.ui.focus = crate::ui::FocusPane::Input;
                self.input.buffer = command;
                self.input.cursor = self.input.buffer.len();
                false
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TUI-12: the palette lists actions with their keys and commands, and
    /// typing filters it to the best match first.
    #[test]
    fn the_palette_lists_and_filters_what_can_be_done() {
        let (mut app, _rx) = App::for_testing();
        app.open_palette();
        let all = app.palette_shown();
        assert!(all
            .iter()
            .any(|e| e.detail == "<F6>" && e.run == PaletteRun::Action(Action::OpenChanges)));
        assert!(
            !all.iter()
                .any(|e| e.run == PaletteRun::Action(Action::InputBackspace)),
            "the input box's editing keys are not listed"
        );
        assert!(all.iter().any(|e| e.detail == "/resume"));
        for c in "resume".chars() {
            app.palette_action(Action::InputChar(c));
        }
        let first = app.palette_shown().into_iter().next().expect("a match");
        assert_eq!(first.detail, "/resume");
        assert_eq!(
            app.palette_action(Action::ModalConfirm),
            Some(PaletteRun::Command("/resume ".into()))
        );
        assert!(
            app.ui.palette.is_none(),
            "running an entry closes the palette"
        );
    }
}
