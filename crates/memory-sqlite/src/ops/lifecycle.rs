// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A unit's evidence log and the state its host gave it.
//!
//! One row per unit that anything was recorded about holds its state and
//! lifecycle revision; a unit without a row is a candidate at revision 0.
//! Evidence rows are only ever inserted. Every write runs in one immediate
//! transaction that reads the revision it checks, so two writers cannot both
//! act on the same one.

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use sven_memory_api::{
    AccessContext, MemoryError, NewUnitEvidence, Origin, Permission, RevisionId, SpaceId,
    StateChange, UnitAnchor, UnitEvidence, UnitLifecycle, UnitState,
};

use crate::{
    ops::annotate::head_of,
    rows::{collect_rows, from_json},
    storage,
};

fn state_name(state: UnitState) -> Result<String, MemoryError> {
    serde_json::to_string(&state).map_err(|e| MemoryError::Storage(e.to_string()))
}

/// The state and revision of `target`, `(Candidate, 0)` without a row.
fn current(
    conn: &Connection,
    space: &SpaceId,
    target: &UnitAnchor,
) -> Result<(UnitState, u64), MemoryError> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT state, revision FROM mem_unit_lifecycle
              WHERE space_id = ?1 AND source_id = ?2 AND unit_id = ?3",
            params![
                space.as_str(),
                target.source_id.as_str(),
                target.unit_id.as_str()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    match row {
        None => Ok((UnitState::Candidate, 0)),
        Some((state, revision)) => Ok((
            from_json(&state, "unit state")?,
            u64::try_from(revision)
                .map_err(|_| MemoryError::Storage("negative revision".into()))?,
        )),
    }
}

fn store_state(
    tx: &Transaction<'_>,
    space: &SpaceId,
    target: &UnitAnchor,
    state: UnitState,
    revision: u64,
) -> Result<(), MemoryError> {
    tx.execute(
        "INSERT INTO mem_unit_lifecycle (space_id, source_id, unit_id, state, revision)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (space_id, source_id, unit_id)
         DO UPDATE SET state = excluded.state, revision = excluded.revision",
        params![
            space.as_str(),
            target.source_id.as_str(),
            target.unit_id.as_str(),
            state_name(state)?,
            i64::try_from(revision)
                .map_err(|_| MemoryError::Storage("revision overflow".into()))?
        ],
    )
    .map_err(storage)?;
    Ok(())
}

fn evidence_of(
    conn: &Connection,
    space: &SpaceId,
    target: &UnitAnchor,
) -> Result<Vec<UnitEvidence>, MemoryError> {
    let mut statement = conn
        .prepare(
            "SELECT author, content, resulting_revision FROM mem_unit_evidence
              WHERE space_id = ?1 AND source_id = ?2 AND unit_id = ?3 ORDER BY id",
        )
        .map_err(storage)?;
    let raw = statement
        .query_map(
            params![
                space.as_str(),
                target.source_id.as_str(),
                target.unit_id.as_str()
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .map_err(storage)?;
    collect_rows(raw)?
        .into_iter()
        .map(|(author, content, revision)| {
            Ok(UnitEvidence {
                author,
                content: from_json(&content, "unit evidence")?,
                resulting_revision: u64::try_from(revision)
                    .map_err(|_| MemoryError::Storage("negative revision".into()))?,
            })
        })
        .collect()
}

fn lifecycle_of(
    conn: &Connection,
    space: &SpaceId,
    target: &UnitAnchor,
) -> Result<UnitLifecycle, MemoryError> {
    let (state, revision) = current(conn, space, target)?;
    Ok(UnitLifecycle {
        target: target.clone(),
        state,
        revision,
        evidence: evidence_of(conn, space, target)?,
    })
}

pub(crate) fn unit_lifecycle(
    conn: &Connection,
    ctx: &AccessContext,
    space: &SpaceId,
    target: &UnitAnchor,
) -> Result<UnitLifecycle, MemoryError> {
    if !ctx.can_read(space) {
        return Err(MemoryError::NotFound);
    }
    head_of(conn, space, target)?;
    lifecycle_of(conn, space, target)
}

pub(crate) fn append_unit_evidence(
    conn: &mut Connection,
    ctx: &AccessContext,
    space: &SpaceId,
    evidence: &NewUnitEvidence,
) -> Result<UnitEvidence, MemoryError> {
    ctx.require(space, Permission::RecordEvidence)?;
    evidence.validate()?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(storage)?;
    head_of(&tx, space, &evidence.target)?;
    let (state, revision) = current(&tx, space, &evidence.target)?;
    let resulting_revision = revision + 1;
    let content =
        serde_json::to_string(evidence).map_err(|e| MemoryError::Storage(e.to_string()))?;
    tx.execute(
        "INSERT INTO mem_unit_evidence
             (space_id, source_id, unit_id, author, content, resulting_revision)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            space.as_str(),
            evidence.target.source_id.as_str(),
            evidence.target.unit_id.as_str(),
            ctx.principal,
            content,
            i64::try_from(resulting_revision)
                .map_err(|_| MemoryError::Storage("revision overflow".into()))?
        ],
    )
    .map_err(storage)?;
    store_state(&tx, space, &evidence.target, state, resulting_revision)?;
    tx.commit().map_err(storage)?;
    Ok(UnitEvidence {
        author: ctx.principal.clone(),
        content: evidence.clone(),
        resulting_revision,
    })
}

/// Whether what the unit's source says is trusted: only what a person stated.
fn source_is_untrusted(
    conn: &Connection,
    space: &SpaceId,
    target: &UnitAnchor,
) -> Result<bool, MemoryError> {
    let origin: String = conn
        .query_row(
            "SELECT origin FROM mem_sources WHERE space_id = ?1 AND source_id = ?2",
            params![space.as_str(), target.source_id.as_str()],
            |row| row.get(0),
        )
        .map_err(storage)?;
    Ok(from_json::<Origin>(&origin, "origin")?.is_untrusted())
}

pub(crate) fn set_unit_state(
    conn: &mut Connection,
    ctx: &AccessContext,
    space: &SpaceId,
    change: &StateChange,
) -> Result<UnitLifecycle, MemoryError> {
    ctx.require(space, Permission::Curate)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(storage)?;
    head_of(&tx, space, &change.target)?;
    let lifecycle = lifecycle_of(&tx, space, &change.target)?;
    if lifecycle.revision != change.expected_revision {
        return Err(MemoryError::Conflict {
            current: RevisionId::new(lifecycle.revision.to_string()),
        });
    }
    if lifecycle.state == UnitState::Retired && change.to != UnitState::Retired {
        return Err(MemoryError::Forbidden(
            "a retired unit stays retired".into(),
        ));
    }
    if change.to == UnitState::Active
        && source_is_untrusted(&tx, space, &change.target)?
        && !lifecycle.verified_to_help()
    {
        return Err(MemoryError::Forbidden(
            "a unit of an untrusted origin becomes active only on a verified verdict that it \
             helped"
                .into(),
        ));
    }
    let revision = lifecycle.revision + 1;
    store_state(&tx, space, &change.target, change.to, revision)?;
    tx.commit().map_err(storage)?;
    Ok(UnitLifecycle {
        state: change.to,
        revision,
        ..lifecycle
    })
}
