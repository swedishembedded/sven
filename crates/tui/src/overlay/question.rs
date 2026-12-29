// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Question modal: multi-step question/answer flow triggered by the agent's
//! `AskQuestion` tool.

use sven_tools_agent::{chosen_option, Question};
use sven_vocab::{LinkToOpen, LINK_ACCEPT};
use tokio::sync::{mpsc, oneshot};

/// Opens a page in the person's browser. Injected so a test sees what would
/// be opened and when.
pub type PageOpener = Box<dyn Fn(&str) + Send>;

fn open_in_browser(url: &str) {
    sven_mcp_client::open_browser(url);
}

/// Stands between a question's asker and the modal that answers it: the
/// modal answers through the returned sender, and if the asker withdraws the
/// question first - it drops its receiver, as the kernel does when the run
/// that asked stops - `withdrawn` receives `id` so the modal can be taken
/// down.
pub fn watch_withdrawal(
    id: String,
    mut asker: oneshot::Sender<String>,
    withdrawn: mpsc::Sender<String>,
) -> oneshot::Sender<String> {
    let (modal_tx, modal_rx) = oneshot::channel();
    tokio::spawn(async move {
        tokio::select! {
            answer = modal_rx => {
                if let Ok(answer) = answer {
                    let _ = asker.send(answer);
                }
            }
            () = asker.closed() => {
                let _ = withdrawn.send(id).await;
            }
        }
    });
    modal_tx
}

/// Snapshot of a question's answer state, used to navigate back.
#[derive(Clone)]
struct AnswerState {
    selected_options: Vec<usize>,
    other_selected: bool,
    other_input: String,
    other_cursor: usize,
    focused_option: usize,
}

/// Active multi-step question/answer flow state.
pub struct QuestionModal {
    pub questions: Vec<Question>,
    /// Answers collected so far (one per completed question).
    pub answers: Vec<String>,
    pub current_q: usize,
    /// Selected option indices for the current question (empty when using "Other").
    pub selected_options: Vec<usize>,
    /// True when the "Other" option is active.
    pub other_selected: bool,
    /// Text typed into the "Other" free-text field.
    pub other_input: String,
    /// Byte cursor into `other_input`.
    pub other_cursor: usize,
    /// Index of the keyboard-focused row in the current question.
    /// Rows: 0..options.len() are regular options; options.len() is "Other".
    pub focused_option: usize,
    /// Snapshot of `other_input` taken when text-edit mode is entered.
    /// Restored by Esc so the user can cancel an edit without losing previous text.
    pub other_input_snapshot: String,
    /// Per-question snapshots so the user can navigate back.
    snapshots: Vec<AnswerState>,
    answer_tx: oneshot::Sender<String>,
    /// The request's id, which a withdrawal names.
    id: String,
    /// A page the question asks the person to open: shown with the question
    /// and opened only when the person answers [`LINK_ACCEPT`].
    link: Option<LinkToOpen>,
    open_page: PageOpener,
}

impl QuestionModal {
    pub fn new(
        id: String,
        questions: Vec<Question>,
        link: Option<LinkToOpen>,
        answer_tx: oneshot::Sender<String>,
    ) -> Self {
        Self {
            id,
            link,
            open_page: Box::new(open_in_browser),
            questions,
            answers: Vec::new(),
            current_q: 0,
            selected_options: Vec::new(),
            other_selected: false,
            other_input: String::new(),
            other_cursor: 0,
            focused_option: 0,
            other_input_snapshot: String::new(),
            snapshots: Vec::new(),
            answer_tx,
        }
    }

    /// Replaces what opens the page of a question with a link (tests only:
    /// a session always opens it in the person's browser).
    #[cfg(test)]
    #[must_use]
    pub fn with_page_opener(mut self, open_page: PageOpener) -> Self {
        self.open_page = open_page;
        self
    }

    /// The page the question asks the person to open, if any.
    pub fn link(&self) -> Option<&LinkToOpen> {
        self.link.as_ref()
    }

    /// Whether the current question has an [`LINK_ACCEPT`] option, which the
    /// `o` key chooses.
    pub fn offers_accept(&self) -> bool {
        self.questions
            .get(self.current_q)
            .is_some_and(|q| q.options.iter().any(|o| o == LINK_ACCEPT))
    }

    /// Chooses the [`LINK_ACCEPT`] option of the current question and
    /// submits it (the `o` key). Whether all questions are answered; `false`
    /// without such an option.
    pub fn accept_link(&mut self) -> bool {
        let Some(index) = self
            .questions
            .get(self.current_q)
            .and_then(|q| q.options.iter().position(|o| o == LINK_ACCEPT))
        else {
            return false;
        };
        self.toggle_option(index);
        self.submit()
    }

    /// The id of the request this modal answers.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Total number of rows in the current question (options + "Other").
    pub fn row_count(&self) -> usize {
        self.questions
            .get(self.current_q)
            .map(|q| q.options.len() + 1)
            .unwrap_or(1)
    }

    /// Move keyboard focus to the previous row, wrapping from the top.
    pub fn focus_prev(&mut self) {
        if self.other_selected {
            return; // locked into Other text input
        }
        let n = self.row_count();
        self.focused_option = if self.focused_option == 0 {
            n.saturating_sub(1)
        } else {
            self.focused_option - 1
        };
    }

    /// Move keyboard focus to the next row, wrapping at the bottom.
    pub fn focus_next(&mut self) {
        if self.other_selected {
            return; // locked into Other text input
        }
        let n = self.row_count();
        self.focused_option = (self.focused_option + 1) % n.max(1);
    }

    /// Select or toggle the currently focused row.
    ///
    /// If the "Other" row is focused this activates the Other text field.
    pub fn select_focused(&mut self) {
        if self.current_q >= self.questions.len() {
            return;
        }
        let n_opts = self.questions[self.current_q].options.len();
        if self.focused_option == n_opts {
            self.activate_other();
        } else {
            self.toggle_option(self.focused_option);
        }
    }

    /// Toggle selection of a regular option (for the current question).
    pub fn toggle_option(&mut self, index: usize) {
        if self.current_q >= self.questions.len() {
            return;
        }
        let q = &self.questions[self.current_q];
        if q.allow_multiple {
            if let Some(pos) = self.selected_options.iter().position(|&i| i == index) {
                self.selected_options.remove(pos);
            } else {
                self.selected_options.push(index);
                self.selected_options.sort_unstable();
            }
        } else {
            self.selected_options.clear();
            self.selected_options.push(index);
        }
        self.other_selected = false;
    }

    /// Activate the "Other" text field (enters text-edit mode).
    /// Saves the current `other_input` as a snapshot so Esc can restore it.
    pub fn activate_other(&mut self) {
        let n_opts = self
            .questions
            .get(self.current_q)
            .map(|q| q.options.len())
            .unwrap_or(0);
        self.focused_option = n_opts;
        self.other_selected = true;
        self.selected_options.clear();
        // Snapshot so Esc can restore without losing any previously accepted text.
        self.other_input_snapshot = self.other_input.clone();
    }

    /// Accept the typed text and exit text-edit mode.
    /// Focus stays on the "Other" row.
    pub fn deactivate_other(&mut self) {
        self.other_selected = false;
        // Accepted - cursor moves to end so the next edit starts there.
        self.other_cursor = self.other_input.len();
    }

    /// Cancel the current text edit: restore the snapshot and exit text-edit mode.
    pub fn cancel_other_edit(&mut self) {
        self.other_input = self.other_input_snapshot.clone();
        self.other_cursor = self.other_input.len();
        self.other_selected = false;
    }

    /// Returns `true` when the "Other" row has accepted (non-empty) text that
    /// was not yet submitted.
    pub fn other_has_text(&self) -> bool {
        !self.other_input.trim().is_empty()
    }

    /// Save the current question's state and advance to the next one.
    ///
    /// Returns `true` when all questions have been answered.
    pub fn submit(&mut self) -> bool {
        if self.current_q >= self.questions.len() {
            return true;
        }

        // Build the answer string.
        // Check other_input first: deactivate_other() clears other_selected while
        // keeping the text, so we must not rely on other_selected here.
        let q = &self.questions[self.current_q];
        let answer = if !self.other_input.trim().is_empty() {
            format!("Other: {}", self.other_input.trim())
        } else if self.other_selected {
            "Other".to_string()
        } else if self.selected_options.is_empty() {
            "(no selection)".to_string()
        } else {
            self.selected_options
                .iter()
                .filter_map(|&i| q.options.get(i).cloned())
                .collect::<Vec<_>>()
                .join(", ")
        };
        self.answers.push(format!("Q: {}\nA: {}", q.prompt, answer));

        // Snapshot current state so the user can go back.
        self.snapshots.push(AnswerState {
            selected_options: self.selected_options.clone(),
            other_selected: self.other_selected,
            other_input: self.other_input.clone(),
            other_cursor: self.other_cursor,
            focused_option: self.focused_option,
        });

        self.current_q += 1;
        self.selected_options.clear();
        self.other_selected = false;
        self.other_input.clear();
        self.other_cursor = 0;
        self.other_input_snapshot.clear();
        self.focused_option = 0;

        self.current_q >= self.questions.len()
    }

    /// Navigate back to the previous question, restoring its saved state.
    ///
    /// Returns `false` if we are already on the first question.
    pub fn go_back(&mut self) -> bool {
        if self.current_q == 0 || self.snapshots.is_empty() {
            return false;
        }
        self.current_q -= 1;
        self.answers.pop();
        let snap = self.snapshots.pop().unwrap();
        self.selected_options = snap.selected_options;
        self.other_selected = snap.other_selected;
        self.other_input = snap.other_input;
        self.other_cursor = snap.other_cursor;
        self.focused_option = snap.focused_option;
        true
    }

    /// Send all collected answers back to the agent and consume `self`. The
    /// page of a question with a link is opened here, and only when the
    /// person's answer is exactly [`LINK_ACCEPT`].
    pub fn finish(self) {
        let combined = self.answers.join("\n\n");
        if let Some(link) = &self.link {
            if chosen_option(&combined) == LINK_ACCEPT {
                (self.open_page)(&link.url);
            }
        }
        let _ = self.answer_tx.send(combined);
    }

    /// Answers the question with `answer` as given elsewhere (another
    /// surface decided first), without the person's choices here.
    pub fn answer_with(self, answer: String) {
        let _ = self.answer_tx.send(answer);
    }

    /// Cancel and send a fallback message back to the agent.
    pub fn cancel(self) {
        let _ = self
            .answer_tx
            .send("The user cancelled the question. Proceed with your best judgement.".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use sven_vocab::LINK_DECLINE;

    fn link_modal(answer_tx: oneshot::Sender<String>) -> (QuestionModal, Arc<Mutex<Vec<String>>>) {
        let opened = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&opened);
        let modal = QuestionModal::new(
            "q1".into(),
            vec![Question {
                prompt: "Connect?".into(),
                options: vec![LINK_ACCEPT.into(), LINK_DECLINE.into()],
                allow_multiple: false,
            }],
            Some(LinkToOpen {
                url: "https://example.com/connect/1".into(),
            }),
            answer_tx,
        )
        .with_page_opener(Box::new(move |url| seen.lock().unwrap().push(url.into())));
        (modal, opened)
    }

    /// Spec: the page is never opened before the person chooses `accept`;
    /// declining or cancelling opens nothing and answers something other
    /// than `accept`.
    #[tokio::test]
    async fn the_page_opens_only_when_the_person_accepts() {
        let (tx, rx) = oneshot::channel();
        let (mut modal, opened) = link_modal(tx);
        assert!(opened.lock().unwrap().is_empty(), "not opened when asked");
        assert!(modal.accept_link());
        assert!(
            opened.lock().unwrap().is_empty(),
            "not opened before finish"
        );
        modal.finish();
        assert_eq!(chosen_option(&rx.await.unwrap()), LINK_ACCEPT);
        assert_eq!(*opened.lock().unwrap(), ["https://example.com/connect/1"]);

        let (tx, rx) = oneshot::channel();
        let (mut modal, opened) = link_modal(tx);
        modal.toggle_option(1);
        assert!(modal.submit());
        modal.finish();
        assert_eq!(chosen_option(&rx.await.unwrap()), LINK_DECLINE);

        let (tx, rx) = oneshot::channel();
        let (modal, opened_on_cancel) = link_modal(tx);
        modal.cancel();
        assert_ne!(chosen_option(&rx.await.unwrap()), LINK_ACCEPT);
        assert!(opened.lock().unwrap().is_empty());
        assert!(opened_on_cancel.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_withdrawn_question_is_reported_and_an_answer_still_arrives() {
        let (withdrawn_tx, mut withdrawn) = mpsc::channel(4);

        let (asker, asker_rx) = oneshot::channel::<String>();
        let _modal = watch_withdrawal("q1".into(), asker, withdrawn_tx.clone());
        drop(asker_rx);
        let id = tokio::time::timeout(std::time::Duration::from_secs(15), withdrawn.recv())
            .await
            .expect("the withdrawal is reported");
        assert_eq!(id.as_deref(), Some("q1"));

        let (asker, asker_rx) = oneshot::channel::<String>();
        let modal = watch_withdrawal("q2".into(), asker, withdrawn_tx);
        modal.send("Postgres".into()).unwrap();
        assert_eq!(asker_rx.await.unwrap(), "Postgres");
    }
}
