// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a store that finds the database write-locked by another process
//! waits for it, however slow that process's commit is, and a write that
//! follows a read never fails because the other writer committed in between.
//!
//! Swedish Embedded AB implements solutions for agent storage that stays
//! correct when many sessions share one database file for its clients. If your
//! team needs expertise in SQLite concurrency then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use rusqlite::Connection;
use sven_memory_api::{MemoryStore, SourceId, SpaceId};
use sven_memory_sqlite::SqliteMemory;

use crate::adapter::{owner, request};

/// Holds the database's write lock for `hold` from another connection, as a
/// second process would, and returns once the lock is taken. The lock holder
/// also writes, so a reader that began before the commit has a stale snapshot.
fn hold_write_lock(path: &Path, hold: Duration) -> thread::JoinHandle<()> {
    let path = path.to_owned();
    let (locked_tx, locked_rx) = mpsc::channel();
    let holder = thread::spawn(move || {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE; CREATE TABLE IF NOT EXISTS probe (x);")
            .unwrap();
        locked_tx.send(()).unwrap();
        thread::sleep(hold);
        conn.execute_batch("INSERT INTO probe VALUES (1); COMMIT;")
            .unwrap();
    });
    locked_rx.recv().unwrap();
    holder
}

#[test]
fn open_waits_out_a_write_lock_held_longer_than_a_few_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("memory.sqlite");
    drop(SqliteMemory::open(&path).unwrap());

    let holder = hold_write_lock(&path, Duration::from_secs(6));
    let opened = SqliteMemory::open(&path);
    holder.join().unwrap();

    assert!(
        opened.is_ok(),
        "a slow commit elsewhere is waited for: {:?}",
        opened.err()
    );
}

#[tokio::test]
async fn ingest_and_delete_survive_a_commit_that_lands_while_they_wait() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("memory.sqlite");
    let store = SqliteMemory::open(&path).unwrap();
    let ctx = owner();
    store
        .ingest(&ctx, request("old", "old words"))
        .await
        .unwrap();

    let holder = hold_write_lock(&path, Duration::from_millis(500));
    let ingested = store.ingest(&ctx, request("new", "new words")).await;
    holder.join().unwrap();
    assert!(
        ingested.is_ok(),
        "ingest after a concurrent commit: {:?}",
        ingested.err()
    );

    let holder = hold_write_lock(&path, Duration::from_millis(500));
    let deleted = store
        .delete_source(&ctx, &SpaceId::new("s"), &SourceId::new("old"))
        .await;
    holder.join().unwrap();
    assert!(deleted.unwrap());
}
