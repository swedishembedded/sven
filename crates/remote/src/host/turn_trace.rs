// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for following one request through
// every host and agent it touches for its clients. If your team needs
// expertise in distributed tracing of remotely driven agents then you can
// procure our services by sending an email to info@swedishembedded.com.

//! The trace a session's turn runs under: the context the server sent with an
//! input becomes the turn's parent, the turn is one stage of it, and the
//! uploader tags the session's events with the turn's context while it runs
//! ([`Upload::Trace`]).

use sven_turn::trace::Outcome;
use sven_vocab::TraceContext;

use super::loop_port::Porting;
use super::upload::Upload;
use super::SessionActor;
use crate::approvals::Turn;

/// Most inputs whose trace context is kept until their turn starts.
const MAX_ANSWER_TRACES: usize = 32;

impl SessionActor {
    /// Keeps the context that came with the input shown as `answer` until its
    /// turn starts.
    pub(super) fn remember_trace(&mut self, answer: Option<&str>, trace: Option<TraceContext>) {
        let (Some(answer), Some(context)) = (answer, trace) else {
            return;
        };
        if self.answer_traces.len() == MAX_ANSWER_TRACES {
            self.answer_traces.pop_front();
        }
        self.answer_traces.push_back((answer.to_string(), context));
    }

    /// A turn starts, as the answer `answer_id`: what its calls are judged by,
    /// what its journal entries name, and, when the server sent a trace context
    /// with that answer's input, a stage of that trace. A turn the previous one flows into (steering)
    /// ends it first.
    pub(super) async fn start_turn(&mut self, answer_id: Option<String>, ask_every_tool: bool) {
        self.refresh_loop_block().await;
        let caller = answer_id.as_deref().and_then(|answer| {
            let at = self.answer_traces.iter().position(|(id, _)| id == answer)?;
            self.answer_traces.remove(at).map(|(_, context)| context)
        });
        if let Some(previous) = self.turn_span.take() {
            previous.finish(Outcome::Ok);
        }
        let span = self.trace.open_turn(caller.as_ref());
        let context = caller.is_some().then(|| span.context().cloned()).flatten();
        self.turn_span = Some(span);
        if context.is_some() || self.trace_uploaded {
            self.trace_uploaded = context.is_some();
            self.send_upload(Upload::Trace {
                session: self.id,
                context,
            })
            .await;
        }
        if let Some(journal) = &self.journal {
            journal.answering(answer_id.clone());
        }
        self.turn.set(Turn {
            answer_id,
            ask_every_tool,
        });
    }

    /// The turn ended: its stage is recorded and its events stop carrying
    /// the trace.
    pub(super) async fn end_turn_trace(&mut self, outcome: Outcome) {
        if let Some(span) = self.turn_span.take() {
            span.finish(outcome);
        }
        if std::mem::take(&mut self.trace_uploaded) {
            self.send_upload(Upload::Trace {
                session: self.id,
                context: None,
            })
            .await;
        }
    }
}
