// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes whose tools report what they
// read, so that every answer can be traced to its sources, for its clients. If
// your team needs expertise in auditable retrieval you can procure our
// services by sending an email to info@swedishembedded.com.

//! How a tool tells the trajectory what it retrieved or loaded.
//!
//! A tool that reads from memory knows which units it returned and which of
//! them it put into the model's context; a tool that loads a skill knows which
//! revision it loaded; the executor that ran it knows which call it was. The
//! executor runs the tool inside [`scope`], the tool calls
//! [`record_memory_retrieval`] or [`record_skill_load`], and the executor files
//! what was recorded under the call's id. A tool run outside an executor (a
//! unit test of the tool itself) records nothing and is told so.

use std::future::Future;
use std::sync::{Arc, Mutex};

use atif::{MemoryRetrieval, SkillLoad};

/// Everything one call recorded, each kind in the order it was recorded.
#[derive(Debug, Clone, Default)]
struct Recorded {
    memory_retrievals: Vec<MemoryRetrieval>,
    skill_loads: Vec<SkillLoad>,
}

tokio::task_local! {
    static RECORDED: Arc<Mutex<Recorded>>;
}

/// What the executor collects after a tool call.
#[derive(Debug, Clone, Default)]
pub struct CallRecorder(Arc<Mutex<Recorded>>);

impl CallRecorder {
    /// A recorder with nothing recorded.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Every memory retrieval recorded so far, in the order it was recorded.
    #[must_use]
    pub fn memory_retrievals(&self) -> Vec<MemoryRetrieval> {
        self.0
            .lock()
            .map(|r| r.memory_retrievals.clone())
            .unwrap_or_default()
    }

    /// Every skill load recorded so far, in the order it was recorded.
    #[must_use]
    pub fn skill_loads(&self) -> Vec<SkillLoad> {
        self.0
            .lock()
            .map(|r| r.skill_loads.clone())
            .unwrap_or_default()
    }
}

/// Runs `future` with `recorder` receiving what the tool records.
///
/// The recording follows the task: a tool that hands the work to a task of its
/// own must record before it does.
pub async fn scope<F: Future>(recorder: CallRecorder, future: F) -> F::Output {
    RECORDED.scope(recorder.0, future).await
}

/// Adds to what the running call recorded; `false` outside an executor.
fn record(add: impl FnOnce(&mut Recorded)) -> bool {
    RECORDED
        .try_with(|recorded| {
            if let Ok(mut recorded) = recorded.lock() {
                add(&mut recorded);
            }
        })
        .is_ok()
}

/// Records that the running tool call retrieved `retrieval`.
///
/// `retrieval.call_id` is overwritten by the executor with the id of the call
/// that made the retrieval, so a tool leaves it empty. Returns `false`, and
/// records nothing, when the tool is not running under an executor.
pub fn record_memory_retrieval(retrieval: MemoryRetrieval) -> bool {
    record(|recorded| recorded.memory_retrievals.push(retrieval))
}

/// Records that the running tool call put the skill `load` describes into the
/// model's context. As for [`record_memory_retrieval`], the executor sets
/// `load.call_id`, and nothing is recorded outside an executor.
pub fn record_skill_load(load: SkillLoad) -> bool {
    record(|recorded| recorded.skill_loads.push(load))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn retrieval(query: &str) -> MemoryRetrieval {
        MemoryRetrieval {
            call_id: String::new(),
            query: query.to_string(),
            space_ids: vec!["space-1".to_string()],
            generation_id: "gen-a".to_string(),
            snapshot_id: None,
            results: Vec::new(),
        }
    }

    #[tokio::test]
    async fn a_retrieval_recorded_inside_the_scope_reaches_the_recorder() {
        let recorder = CallRecorder::new();
        let recorded = scope(recorder.clone(), async {
            record_memory_retrieval(retrieval("a"))
        })
        .await;
        assert!(recorded);
        assert_eq!(recorder.memory_retrievals()[0].query, "a");
    }

    #[tokio::test]
    async fn a_skill_load_is_kept_apart_from_the_retrievals() {
        let recorder = CallRecorder::new();
        scope(recorder.clone(), async {
            record_memory_retrieval(retrieval("a"));
            record_skill_load(SkillLoad {
                call_id: String::new(),
                command: "engineering/debug".to_string(),
                version: None,
                origin: atif::SkillOrigin::Project,
                skill_md_sha256: "0".repeat(64),
            })
        })
        .await;
        assert_eq!(recorder.memory_retrievals().len(), 1);
        assert_eq!(recorder.skill_loads()[0].command, "engineering/debug");
    }

    #[tokio::test]
    async fn recording_outside_a_scope_is_refused_and_keeps_nothing() {
        assert!(!record_memory_retrieval(retrieval("a")));
    }

    #[tokio::test]
    async fn two_scopes_do_not_see_each_others_records() {
        let (first, second) = (CallRecorder::new(), CallRecorder::new());
        let a = scope(first.clone(), async {
            record_memory_retrieval(retrieval("a"))
        });
        let b = scope(second.clone(), async {
            record_memory_retrieval(retrieval("b"))
        });
        tokio::join!(a, b);
        assert_eq!(first.memory_retrievals().len(), 1);
        assert_eq!(second.memory_retrievals()[0].query, "b");
    }
}
