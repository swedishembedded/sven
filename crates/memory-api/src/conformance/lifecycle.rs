// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Cases about a unit's evidence and the state its host gives it.

use super::fixtures::{owner_of, source_with, space};
use crate::{
    AccessContext, EvidenceOutcome, MemoryError, MemoryStore, NewUnitEvidence, Origin, Permission,
    RetrievalRequest, RevisionId, StateChange, UnitAnchor, UnitState, VerdictStrength,
};

/// The host: reads, writes, records evidence and decides states.
fn curator(space_id: &str) -> AccessContext {
    owner_of(&[space_id]).writing(
        space(space_id),
        &[Permission::RecordEvidence, Permission::Curate],
    )
}

/// An agent: may record evidence, may not decide.
fn recorder(space_id: &str) -> AccessContext {
    AccessContext::new("agent").writing(space(space_id), &[Permission::RecordEvidence])
}

fn evidence(
    target: &UnitAnchor,
    outcome: EvidenceOutcome,
    strength: VerdictStrength,
) -> NewUnitEvidence {
    NewUnitEvidence {
        target: target.clone(),
        outcome,
        strength,
        trajectory_id: "trajectory-1".to_owned(),
        environment_fingerprint: "sha256:env".to_owned(),
    }
}

fn change(target: &UnitAnchor, to: UnitState, expected_revision: u64) -> StateChange {
    StateChange {
        target: target.clone(),
        to,
        expected_revision,
    }
}

async fn unit_of<S: MemoryStore>(store: &S, origin: Origin) -> UnitAnchor {
    let ctx = curator("s");
    store
        .ingest(
            &ctx,
            source_with("s", "doc", "bisect before guessing", &[], origin),
        )
        .await
        .expect("ingest");
    store
        .retrieve(&ctx, RetrievalRequest::new("bisect", 1))
        .await
        .expect("retrieve")
        .hits[0]
        .unit
        .to_anchor()
}

/// Evidence is appended and moves the lifecycle revision on; a state change
/// made on an older revision is refused with the current one, so a host never
/// decides on evidence it did not read.
pub async fn evidence_moves_the_revision_a_state_change_must_have_read<S: MemoryStore>(store: &S) {
    let target = unit_of(store, Origin::User).await;
    let fresh = store
        .unit_lifecycle(&curator("s"), &space("s"), &target)
        .await
        .expect("lifecycle");
    assert_eq!((fresh.state, fresh.revision), (UnitState::Candidate, 0));
    assert!(fresh.evidence.is_empty());

    let recorded = store
        .append_unit_evidence(
            &recorder("s"),
            &space("s"),
            evidence(&target, EvidenceOutcome::Helped, VerdictStrength::Observed),
        )
        .await
        .expect("an agent records evidence");
    assert_eq!(
        (recorded.author.as_str(), recorded.resulting_revision),
        ("agent", 1)
    );

    match store
        .set_unit_state(
            &curator("s"),
            &space("s"),
            change(&target, UnitState::Provisional, 0),
        )
        .await
    {
        Err(MemoryError::Conflict { current }) => assert_eq!(current, RevisionId::new("1")),
        other => panic!("a decision on revision 0 is refused, got {other:?}"),
    }
    let moved = store
        .set_unit_state(
            &curator("s"),
            &space("s"),
            change(&target, UnitState::Provisional, 1),
        )
        .await
        .expect("a decision on the revision read");
    assert_eq!((moved.state, moved.revision), (UnitState::Provisional, 2));
    assert_eq!(moved.evidence.len(), 1);

    for bad in ["", &"x".repeat(crate::MAX_EVIDENCE_REF_BYTES + 1)] {
        let mut e = evidence(&target, EvidenceOutcome::Hurt, VerdictStrength::Verified);
        e.trajectory_id = bad.to_owned();
        assert!(matches!(
            store
                .append_unit_evidence(&recorder("s"), &space("s"), e)
                .await,
            Err(MemoryError::InvalidInput(_))
        ));
    }
}

/// Only a caller granted `Curate` decides a state; evidence needs
/// `RecordEvidence`; a space the caller cannot read does not exist for it;
/// retired is final.
pub async fn only_a_curator_decides_and_retired_is_final<S: MemoryStore>(store: &S) {
    let target = unit_of(store, Origin::User).await;
    assert!(matches!(
        store
            .set_unit_state(
                &recorder("s"),
                &space("s"),
                change(&target, UnitState::Active, 0)
            )
            .await,
        Err(MemoryError::Forbidden(_))
    ));
    let reader = AccessContext::new("reader").reading(space("s"));
    assert!(matches!(
        store
            .append_unit_evidence(
                &reader,
                &space("s"),
                evidence(&target, EvidenceOutcome::Helped, VerdictStrength::Verified),
            )
            .await,
        Err(MemoryError::Forbidden(_))
    ));
    assert!(matches!(
        store
            .unit_lifecycle(&AccessContext::new("stranger"), &space("s"), &target)
            .await,
        Err(MemoryError::NotFound)
    ));

    let retired = store
        .set_unit_state(
            &curator("s"),
            &space("s"),
            change(&target, UnitState::Retired, 0),
        )
        .await
        .expect("retire");
    assert!(matches!(
        store
            .set_unit_state(
                &curator("s"),
                &space("s"),
                change(&target, UnitState::Active, retired.revision),
            )
            .await,
        Err(MemoryError::Forbidden(_))
    ));
}

/// What an agent wrote becomes active only when the newest verified verdict
/// says it helped: neither observation nor judgement nor an older verified
/// verdict overturned since is enough. What a person stated needs no verdict.
pub async fn an_untrusted_unit_is_active_only_on_a_verified_verdict_that_it_helped<
    S: MemoryStore,
>(
    store: &S,
) {
    let target = unit_of(
        store,
        Origin::Agent {
            run_id: "run-1".to_owned(),
        },
    )
    .await;
    let (ctx, agent, s) = (curator("s"), recorder("s"), space("s"));

    // Each step records one verdict, then tries to activate on the revision
    // it produced: `true` where activation must succeed.
    let steps = [
        (EvidenceOutcome::Helped, VerdictStrength::Observed, false),
        (EvidenceOutcome::Helped, VerdictStrength::Judged, false),
        (EvidenceOutcome::Hurt, VerdictStrength::Verified, false),
        (EvidenceOutcome::Helped, VerdictStrength::Verified, true),
    ];
    let mut revision = 0;
    assert!(
        matches!(
            store
                .set_unit_state(&ctx, &s, change(&target, UnitState::Active, revision))
                .await,
            Err(MemoryError::Forbidden(_))
        ),
        "no evidence, no activation"
    );
    for (outcome, strength, activates) in steps {
        revision = store
            .append_unit_evidence(&agent, &s, evidence(&target, outcome, strength))
            .await
            .expect("evidence")
            .resulting_revision;
        let result = store
            .set_unit_state(&ctx, &s, change(&target, UnitState::Active, revision))
            .await;
        if activates {
            assert_eq!(result.expect("activates").state, UnitState::Active);
        } else {
            assert!(
                matches!(result, Err(MemoryError::Forbidden(_))),
                "{outcome:?} {strength:?} must not activate: {result:?}"
            );
        }
    }

    // A verified verdict that it hurt, newer than the one that helped, ends
    // its claim to activation.
    let lifecycle = store
        .set_unit_state(
            &ctx,
            &s,
            change(&target, UnitState::Provisional, revision + 1),
        )
        .await
        .expect("back to trial");
    let hurt = store
        .append_unit_evidence(
            &agent,
            &s,
            evidence(&target, EvidenceOutcome::Hurt, VerdictStrength::Verified),
        )
        .await
        .expect("evidence");
    assert_eq!(hurt.resulting_revision, lifecycle.revision + 1);
    assert!(matches!(
        store
            .set_unit_state(
                &ctx,
                &s,
                change(&target, UnitState::Active, hurt.resulting_revision)
            )
            .await,
        Err(MemoryError::Forbidden(_))
    ));

    let stated = unit_of_other(store).await;
    store
        .set_unit_state(&ctx, &s, change(&stated, UnitState::Active, 0))
        .await
        .expect("what a person stated needs no verdict");
}

async fn unit_of_other<S: MemoryStore>(store: &S) -> UnitAnchor {
    let ctx = curator("s");
    store
        .ingest(
            &ctx,
            source_with(
                "s",
                "stated",
                "the release branch is frozen",
                &[],
                Origin::User,
            ),
        )
        .await
        .expect("ingest");
    store
        .retrieve(&ctx, RetrievalRequest::new("frozen", 1))
        .await
        .expect("retrieve")
        .hits[0]
        .unit
        .to_anchor()
}

/// Deleting a source deletes what was known about its units: ingested again,
/// a unit starts over as a candidate.
pub async fn a_deleted_source_takes_its_units_lifecycle_with_it<S: MemoryStore>(store: &S) {
    let target = unit_of(store, Origin::User).await;
    store
        .set_unit_state(
            &curator("s"),
            &space("s"),
            change(&target, UnitState::Active, 0),
        )
        .await
        .expect("activate");
    assert!(store
        .delete_source(&curator("s"), &space("s"), &target.source_id)
        .await
        .expect("delete"));
    let again = unit_of(store, Origin::User).await;
    let lifecycle = store
        .unit_lifecycle(&curator("s"), &space("s"), &again)
        .await
        .expect("lifecycle");
    assert_eq!(
        (lifecycle.state, lifecycle.revision),
        (UnitState::Candidate, 0)
    );
}
