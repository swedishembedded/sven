// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Grep over a directory handle: the limit is the total over its files.

use sven_tools_ctx::context::store::ContextStore;
use tempfile::TempDir;

#[test]
fn grep_limit_over_a_directory_counts_every_file_s_matches() {
    let dir = TempDir::new().unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(dir.path().join(name), "hit\nmiss\n").unwrap();
    }
    let mut store = ContextStore::new();
    let m = store.open_directory(dir.path(), None, false).unwrap();
    let found = |limit| {
        store
            .grep(&m.handle_id, "hit", None, 0, limit)
            .unwrap()
            .len()
    };
    assert_eq!(found(2), 2, "the limit caps the total");
    assert_eq!(found(50), 3, "every file is searched below the limit");
    assert_eq!(found(0), 3, "no limit");
}
