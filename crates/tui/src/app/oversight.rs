// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements human oversight of autonomous agent work for
// its clients. If your team needs expertise in interfaces that keep a person
// informed without interrupting them then you can procure our services by
// sending an email to info@swedishembedded.com.
//! What the status line and the attention bar say: the active session's
//! summary from its interaction model, and the keys of the pane in focus
//! from the key map. Plain chat gets no summary (SL-SPEC-004 VIS-5).

use sven_interaction::snapshot::{Connection, Lifecycle};
use sven_interaction::summary::Need;

use super::App;
use crate::keymap::Scope;
use crate::keys::Action;
use crate::ui::FocusPane;

impl App {
    /// The summary the status line shows, when it says more than the
    /// spinner: something waits for the person, a loop runs or is paused, or
    /// the connection is lost.
    pub(crate) fn status_summary(&self) -> Option<String> {
        if let Some(text) = self.startup.status(self.agent.busy) {
            return Some(text);
        }
        let snapshot = self.active_snapshot()?;
        let summary = sven_interaction::summary(snapshot);
        // The loop's own segment (TRM-3), unless something else waits for the
        // person: a Blocked loop is that something.
        if let Some(text) = loop_segment(snapshot, summary.need != Need::None) {
            return Some(text);
        }
        let says_more = summary.need != Need::None
            || matches!(summary.run, Some(Lifecycle::Running | Lifecycle::Paused))
            || summary.connection != Connection::Connected;
        says_more.then_some(summary.text)
    }

    /// What waits first and how many more, for the attention bar.
    pub(crate) fn attention_line(&self) -> Option<(String, usize)> {
        let snapshot = self.active_snapshot()?;
        let waiting = snapshot.attention.len();
        (waiting > 0).then(|| (sven_interaction::summary(snapshot).text, waiting - 1))
    }

    /// The keys of the pane in focus, as the status line's hint.
    pub(crate) fn status_hint(&self) -> String {
        let key =
            |scope: Scope, action: Action| self.keymap.keys_for(scope, &action).unwrap_or_default();
        let pair = |a: String, what_a: &str, b: String, what_b: &str| -> String {
            [(a, what_a), (b, what_b)]
                .into_iter()
                .filter(|(k, _)| !k.is_empty())
                .map(|(k, w)| format!("{k} {w}"))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        // The resize mode and a pane that is not the chat name their own
        // keys, read from the key map (STA-1).
        if self.ui.resizing {
            return pair(
                key(Scope::Resize, Action::PaneWider),
                "resize: h j k l",
                key(Scope::Resize, Action::ResizeModeEnd),
                "done",
            );
        }
        if !self.chat_has_focus() {
            if let Some(pane) = self.tab.pane(self.focused_pane()) {
                let view = &pane.view;
                return view
                    .hints()
                    .iter()
                    .filter_map(|(action, words)| {
                        self.keymap
                            .keys_for(view.scope(), action)
                            .or_else(|| self.keymap.keys_for(Scope::Global, action))
                            .map(|k| format!("{k} {words}"))
                    })
                    .collect::<Vec<_>>()
                    .join(" · ");
            }
        }
        if self.ui.search.active {
            return pair(
                key(Scope::Search, Action::SearchNextMatch),
                "next match",
                key(Scope::Search, Action::SearchClose),
                "close",
            );
        }
        if self.edit.active() {
            return pair(
                key(Scope::Edit, Action::EditMessageConfirm),
                "keep",
                key(Scope::Edit, Action::EditMessageCancel),
                "drop",
            );
        }
        match self.ui.focus {
            FocusPane::Input if self.agent.busy => pair(
                key(Scope::Input, Action::InterruptAgent),
                "stop",
                key(Scope::Global, Action::Help),
                "keys",
            ),
            FocusPane::Input => pair(
                key(Scope::Input, Action::Submit),
                "send · / commands",
                key(Scope::Global, Action::Help),
                "keys",
            ),
            FocusPane::Chat => pair(
                key(Scope::Chat, Action::FocusInput),
                "write",
                key(Scope::Global, Action::Help),
                "keys",
            ),
            FocusPane::Queue => pair(
                key(Scope::Queue, Action::ForceSubmitQueuedMessage),
                "send now",
                key(Scope::Queue, Action::FocusInput),
                "close",
            ),
        }
    }
}

/// The status line's segment for the conversation's loop (TRM-3): `loop 3/5
/// ▶ Refactor each file 4/12`, `⏸` when paused, and "Loop needs you" when a
/// step is Blocked. None for a loop that is not running, and while another
/// thing that waits for the person already says so.
fn loop_segment(snapshot: &sven_interaction::Snapshot, other_waits: bool) -> Option<String> {
    use sven_interaction::LoopState;
    let pane = sven_interaction::loop_pane(snapshot, crate::views::TERMINAL_CAPABILITIES)?;
    let h = &pane.header;
    let at = h.current.unwrap_or(0);
    match h.state {
        LoopState::Blocked => Some(format!("Loop needs you: step {at}/{}", h.steps)),
        LoopState::Running if !other_waits => {
            Some(format!("loop {at}/{} ▶ {}", h.steps, h.caption))
        }
        LoopState::Paused if !other_waits => {
            Some(format!("loop {at}/{} ⏸ {}", h.steps, h.caption))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use sven_machines::AgentEvent;
    use sven_vocab::harness::HarnessEvent;

    use crate::app::App;

    fn harness(event: HarnessEvent) -> AgentEvent {
        AgentEvent::Harness {
            run_id: "r1".into(),
            event,
        }
    }

    /// SL-SPEC-004 TUI-7, TUI-10, VIS-5: plain chat shows no summary and no
    /// attention bar; a run waiting at a person gate shows both.
    #[tokio::test]
    async fn a_gate_that_waits_shows_in_the_status_line_and_the_attention_bar() {
        let (mut app, _rx) = App::for_testing();
        let id = app.sessions.active_id.clone();
        app.handle_agent_event(id.clone(), AgentEvent::TextDelta("hello".into()));
        app.handle_agent_event(id.clone(), AgentEvent::TurnComplete);
        assert_eq!(app.status_summary(), None, "plain chat says nothing more");
        assert_eq!(app.attention_line(), None);

        app.handle_agent_event(
            id.clone(),
            harness(HarnessEvent::Started {
                plan_digest: "p".into(),
                bundle_digest: None,
                input_digest: "i".into(),
            }),
        );
        app.handle_agent_event(
            id.clone(),
            harness(HarnessEvent::PersonAsked {
                step: "review".into(),
                gate: "approve-plan".into(),
                instructions: "Check it".into(),
                evidence: Vec::new(),
                role: None,
                subject: None,
            }),
        );
        assert_eq!(
            app.status_summary().as_deref(),
            Some("Waiting for your review: approve-plan")
        );
        assert_eq!(
            app.attention_line(),
            Some(("Waiting for your review: approve-plan".to_string(), 0))
        );
    }

    /// KEY-2: the hints name the keys the map binds, in the person's profile.
    #[test]
    fn the_hint_names_the_keys_of_the_pane_in_focus() {
        let (app, _rx) = App::for_testing();
        assert_eq!(app.status_hint(), "<Enter> send · / commands · <F1> keys");
    }
}
