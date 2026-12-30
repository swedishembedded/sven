// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The questions a session's agent asks a person (`ask_question`): told as a
//! `Question` session event, so every place the conversation is open can
//! show it, and answered by the first `answer_question` command from any of
//! them. Nobody answering within [`ANSWER_WITHIN`] gets the agent the answer
//! it gets with nobody there ([`sven_tool_api::NO_USER_ANSWER`]), so a turn
//! never waits for good on a place that cannot show questions. A question
//! that carries a link ([`sven_vocab::LinkToOpen`]) is told with it; the
//! answer is still the person's chosen option.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sven_control::ControlEvent;
use sven_tools_agent::QuestionRequest;
use sven_vocab::SessionEvent;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use super::upload::Upload;

/// How long a question waits for a person.
pub(super) const ANSWER_WITHIN: Duration = Duration::from_secs(10 * 60);

/// The questions waiting for a person, by session and question id.
#[derive(Default)]
pub(crate) struct Questions {
    waiting: Mutex<HashMap<(Uuid, String), oneshot::Sender<String>>>,
}

impl Questions {
    /// The person's `answer` to question `id` of `session`. Whether it
    /// waited (an answer to one answered elsewhere, or timed out, is none).
    pub(crate) fn answer(&self, session: Uuid, id: &str, answer: String) -> bool {
        let waiting = self
            .waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&(session, id.to_string()));
        waiting.is_some_and(|tx| tx.send(answer).is_ok())
    }

    /// Whether a question of `session` waits for the person.
    pub(crate) fn waiting_in(&self, session: Uuid) -> bool {
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .any(|(of, _)| *of == session)
    }

    /// Asks every question `asked` brings: each told as an event of
    /// `session` through `uploads`, and answered by [`Self::answer`] or, in
    /// time, with nobody's answer.
    pub(crate) fn serve(
        self: &Arc<Self>,
        session: Uuid,
        mut asked: mpsc::Receiver<QuestionRequest>,
        uploads: mpsc::Sender<Upload>,
        within: Duration,
    ) {
        let questions = Arc::clone(self);
        tokio::spawn(async move {
            while let Some(request) = asked.recv().await {
                let prompts = request
                    .questions
                    .iter()
                    .map(|q| {
                        if q.options.is_empty() {
                            q.prompt.clone()
                        } else {
                            format!("{} (options: {})", q.prompt, q.options.join(" / "))
                        }
                    })
                    .collect();
                let (tx, rx) = oneshot::channel();
                questions
                    .waiting
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert((session, request.id.clone()), tx);
                let told = ControlEvent::Session {
                    session_id: session,
                    event: SessionEvent::Question {
                        id: request.id.clone(),
                        questions: prompts,
                        link: request.link.clone(),
                    },
                    answer_id: None,
                    part: None,
                    offset: None,
                };
                let _ = uploads.send(Upload::Event(Box::new(told))).await;
                let answer = match tokio::time::timeout(within, rx).await {
                    Ok(Ok(answer)) => answer,
                    _ => {
                        questions
                            .waiting
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .remove(&(session, request.id.clone()));
                        sven_tool_api::NO_USER_ANSWER.to_string()
                    }
                };
                let answered = ControlEvent::Session {
                    session_id: session,
                    event: SessionEvent::QuestionAnswer {
                        id: request.id.clone(),
                        answer: answer.clone(),
                    },
                    answer_id: None,
                    part: None,
                    offset: None,
                };
                let _ = uploads.send(Upload::Event(Box::new(answered))).await;
                let _ = request.answer_tx.send(answer);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_tools_agent::Question;
    use sven_vocab::{LinkToOpen, LINK_ACCEPT};

    fn ask(id: &str) -> (QuestionRequest, oneshot::Receiver<String>) {
        ask_with(id, None)
    }

    fn ask_with(
        id: &str,
        link: Option<LinkToOpen>,
    ) -> (QuestionRequest, oneshot::Receiver<String>) {
        let (answer_tx, answered) = oneshot::channel();
        (
            QuestionRequest {
                id: id.into(),
                questions: vec![Question {
                    prompt: "Which board?".into(),
                    options: vec!["nRF52".into(), "STM32".into()],
                    allow_multiple: false,
                }],
                link,
                answer_tx,
            },
            answered,
        )
    }

    #[tokio::test]
    async fn a_question_is_told_and_the_first_answer_reaches_the_agent() {
        let questions = Arc::new(Questions::default());
        let (asks, asked) = mpsc::channel(4);
        let (uploads, mut sent) = mpsc::channel(8);
        let session = Uuid::new_v4();
        questions.serve(session, asked, uploads, Duration::from_secs(5));
        let (request, answered) = ask("q1");
        asks.send(request).await.unwrap();
        match sent.recv().await {
            Some(Upload::Event(event)) => match *event {
                ControlEvent::Session {
                    event:
                        SessionEvent::Question {
                            id,
                            questions,
                            link,
                        },
                    ..
                } => {
                    assert_eq!(id, "q1");
                    assert_eq!(questions, ["Which board? (options: nRF52 / STM32)"]);
                    assert_eq!(link, None, "an ordinary question has no link");
                }
                other => panic!("unexpected {other:?}"),
            },
            _ => panic!("nothing told"),
        }
        assert!(questions.answer(session, "q1", "STM32".into()));
        assert!(
            !questions.answer(session, "q1", "nRF52".into()),
            "answered once"
        );
        assert_eq!(answered.await.unwrap(), "STM32");
        assert!(matches!(
            sent.recv().await,
            Some(Upload::Event(event)) if matches!(*event, ControlEvent::Session {
                event: SessionEvent::QuestionAnswer { .. }, .. })
        ));
    }

    #[tokio::test]
    async fn a_question_with_a_link_is_told_with_it_and_the_first_accept_reaches_the_asker() {
        let questions = Arc::new(Questions::default());
        let (asks, asked) = mpsc::channel(4);
        let (uploads, mut sent) = mpsc::channel(8);
        let session = Uuid::new_v4();
        questions.serve(session, asked, uploads, Duration::from_secs(5));
        let link = LinkToOpen {
            url: "https://example.com/connect/1".into(),
        };
        let (request, answered) = ask_with("q1", Some(link.clone()));
        asks.send(request).await.unwrap();
        match sent.recv().await {
            Some(Upload::Event(event)) => match *event {
                ControlEvent::Session {
                    event: SessionEvent::Question { link: told, .. },
                    ..
                } => assert_eq!(told, Some(link)),
                other => panic!("unexpected {other:?}"),
            },
            _ => panic!("nothing told"),
        }
        assert!(questions.answer(session, "q1", LINK_ACCEPT.into()));
        assert_eq!(answered.await.unwrap(), LINK_ACCEPT);
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_answering_in_time_gets_the_agent_nobodys_answer() {
        let questions = Arc::new(Questions::default());
        let (asks, asked) = mpsc::channel(4);
        let (uploads, _sent) = mpsc::channel(8);
        let session = Uuid::new_v4();
        questions.serve(session, asked, uploads, Duration::from_secs(5));
        let (request, answered) = ask("q1");
        asks.send(request).await.unwrap();
        assert_eq!(answered.await.unwrap(), sven_tool_api::NO_USER_ANSWER);
        assert!(!questions.answer(session, "q1", "late".into()));
    }
}
