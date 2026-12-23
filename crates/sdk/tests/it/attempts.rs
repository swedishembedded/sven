// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for sampling and selecting among
// independent agent attempts for its clients. If your team needs expertise in
// verified best-of-k agent runs then you can procure our services by sending
// an email to info@swedishembedded.com.
//! Spec: k independent attempts at one task, each in a workspace of its own,
//! all handed to the host to choose from.
//!
//! The search facility is the mechanism: best-of-N whose proposer gives back
//! the task itself, numbered, and an environment that runs each attempt in a
//! fresh directory and verifies it there, outside the agent. The report holds
//! every attempt with its verdict and trajectory, in order, so a selector the
//! host writes chooses among all of them; the same seed gives the same report.

use std::collections::BTreeMap;
use std::sync::Arc;

use sven_model::ResponseEvent;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::search::{
    search, CandidateEnvironment, EvalLimits, Proposal, ProposalStep, Proposer, SearchBudget,
    SearchError, SearchEvaluation, SearchReport, SearchRng, Strategy, TrajectoryRef,
    VerifierVerdict,
};
use sven_sdk::{Engine, Toolset};

/// One attempt at the task: the task, and which attempt it is.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
struct Attempt {
    task: String,
    number: u64,
}

/// Gives back the task itself for every attempt: the attempts are
/// independent, none derived from another's result.
struct Again;

impl Proposer<Attempt> for Again {
    async fn propose(
        &self,
        parent: &Attempt,
        step: &ProposalStep,
        _rng: &mut SearchRng,
    ) -> Result<Proposal<Attempt>, SearchError> {
        Ok(Proposal::free(Attempt {
            task: parent.task.clone(),
            number: step.index,
        }))
    }
}

/// The infrastructure failed around `attempt`.
fn failed(attempt: &Attempt, error: impl std::fmt::Display) -> SearchError {
    SearchError::Environment {
        index: attempt.number,
        source: error.to_string().into(),
    }
}

/// Runs an attempt in a directory of its own and verifies the file it left
/// there. The model stands for a sampled policy: odd attempts get it right.
struct Workspaces;

impl CandidateEnvironment<Attempt> for Workspaces {
    async fn evaluate(
        &self,
        attempt: &Attempt,
        _limits: &EvalLimits,
    ) -> Result<SearchEvaluation, SearchError> {
        let workspace = tempfile::tempdir().map_err(|e| failed(attempt, e))?;
        let answer = if attempt.number % 2 == 1 { "42" } else { "41" };
        let model = ScriptedMockProvider::new(vec![
            vec![
                ResponseEvent::ToolCall {
                    index: 0,
                    id: "w1".into(),
                    name: "write_file".into(),
                    arguments: format!(r#"{{"path":"answer.txt","text":"{answer}"}}"#),
                },
                ResponseEvent::Done,
            ],
            vec![
                ResponseEvent::TextDelta("written".into()),
                ResponseEvent::Done,
            ],
        ]);
        let engine = Engine::builder()
            .model_provider(Arc::new(model))
            .toolset(Toolset::coding())
            .project_root(workspace.path())
            .build()
            .map_err(|e| failed(attempt, e))?;
        let mut agent = engine.agent("agent");
        agent
            .send(&attempt.task)
            .await
            .map_err(|e| failed(attempt, e))?;
        // The workspace holds this attempt's work and nothing of another's.
        let entries = std::fs::read_dir(workspace.path())
            .map_err(|e| failed(attempt, e))?
            .count();
        let written = std::fs::read_to_string(workspace.path().join("answer.txt")).ok();
        let passed = entries == 1 && written.as_deref() == Some("42");
        let trajectory = agent.trajectory();
        Ok(SearchEvaluation {
            terminal: Some(if passed {
                VerifierVerdict::Passed
            } else {
                VerifierVerdict::Failed {
                    reason: format!("answer.txt holds {written:?}"),
                }
            }),
            utility: f64::from(u8::from(passed)),
            signals: BTreeMap::from([("steps".to_string(), trajectory.steps.len() as f64)]),
            tokens: 0,
            trajectories: vec![TrajectoryRef {
                run_id: format!("attempt-{}", attempt.number),
                location: None,
            }],
        })
    }
}

async fn attempts(k: u64, seed: u64) -> SearchReport<Attempt> {
    let budget = SearchBudget {
        max_evaluations: k,
        max_tokens: None,
        max_wall: None,
        stop_on_verified: false,
        parallelism: 1,
    };
    let task = Attempt {
        task: "Write the answer to answer.txt.".into(),
        number: 0,
    };
    search(Strategy::BestOfN, task, &Again, &Workspaces, &budget, seed)
        .await
        .expect("the attempts run")
}

#[tokio::test]
async fn every_attempt_and_its_verdict_reach_the_host_s_selector() {
    let report = attempts(4, 7).await;
    assert_eq!(report.trace.len(), 4, "every attempt is reported");
    let verdicts: Vec<bool> = report
        .trace
        .iter()
        .map(|e| matches!(e.evaluation.terminal, Some(VerifierVerdict::Passed)))
        .collect();
    assert!(
        verdicts.iter().any(|v| *v) && verdicts.iter().any(|v| !*v),
        "{verdicts:?}"
    );
    assert!(
        report
            .trace
            .iter()
            .all(|e| e.candidate.task == report.trace[0].candidate.task),
        "every attempt is at the same task"
    );
    // A selector of the host's own: the first verified attempt.
    let chosen = report
        .trace
        .iter()
        .find(|e| matches!(e.evaluation.terminal, Some(VerifierVerdict::Passed)))
        .expect("an attempt passed");
    assert_eq!(chosen.evaluation.trajectories.len(), 1);

    let again = attempts(4, 7).await;
    let outcome = |r: &SearchReport<Attempt>| {
        r.trace
            .iter()
            .map(|e| (e.candidate.clone(), e.evaluation.terminal.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        outcome(&again),
        outcome(&report),
        "the same seed, the same attempts"
    );
}
