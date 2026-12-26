// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent records that keep the
// whole output of every command without filling memory or disk, for its
// clients. If your team needs expertise in durable capture of long-running
// programs then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a process still records of its commands' outputs when it ends. Alone
//! in its process, since it ends every output of it.

use std::time::Duration;

use sven_journal::{finish_outputs, Body, Journal, Writer};

/// A process that ends takes its commands with it: what they wrote so far is
/// recorded, and their end is not waited for.
#[test]
fn a_command_still_running_when_the_process_ends_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "c1", Writer::host("h")).unwrap();
    let long = "line\n".repeat(40_000);
    let writer = journal.command_outputs().open("server", "shell").unwrap();
    writer.write(long.clone().into_bytes(), ());
    finish_outputs(Duration::from_secs(60));
    writer.write(b"after".to_vec(), ());
    drop(writer);
    let entries = journal.entries().unwrap();
    let [entry] = &entries[..] else {
        panic!("{entries:?}");
    };
    let Body::CommandOutput { output, .. } = &entry.body else {
        panic!("{entry:?}");
    };
    assert_eq!(journal.content(output).unwrap(), Some(long));
}
