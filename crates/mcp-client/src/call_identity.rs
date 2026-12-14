// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents whose actions on other
// systems happen once, however often they are interrupted, for its clients.
// If your team needs expertise in idempotent agent integrations then you can
// procure our services by sending an email to info@swedishembedded.com.
//! A stable identity for each tool call of a run, sent in the call's `_meta`
//! (`sven/call_id`) so a server can recognise a call it already carried out.
//!
//! A run that is interrupted and resumed asks its model again, so the model's
//! own call ids differ between attempts. The identity is therefore made from
//! what the call is: the run (the scope a host gives the server), the server,
//! the tool and its arguments, and how many identical calls this process has
//! made before it. A resumed run whose agent makes the same call again sends
//! the same identity, and the server answers it as the call it already ran;
//! two identical calls of one episode keep distinct identities.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// The `_meta` key of a call's identity.
pub const CALL_ID_META: &str = "sven/call_id";

/// How many identical calls each call digest has had in this process.
#[derive(Debug, Default)]
pub(crate) struct CallCounter {
    seen: Mutex<HashMap<String, u64>>,
}

impl CallCounter {
    /// The identity of the next call of `tool` with `args` on `server`, in
    /// the run `scope`: `<scope>:<digest>:<n>`, `n` counting earlier
    /// identical calls from 0.
    pub(crate) fn next(&self, scope: &str, server: &str, tool: &str, args: &Value) -> String {
        let mut hasher = Sha256::new();
        for part in [scope, server, tool] {
            hasher.update(part.len().to_le_bytes());
            hasher.update(part.as_bytes());
        }
        hasher.update(canonical(args).as_bytes());
        let digest: String = hasher
            .finalize()
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect();
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = seen.entry(digest.clone()).or_insert(0);
        let n = *count;
        *count += 1;
        format!("{scope}:{digest}:{n}")
    }
}

/// `value` as JSON with object keys sorted, so equal arguments digest alike
/// whatever order they were written in.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let fields: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}:{}", Value::String(k.clone()), canonical(&map[k])))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_identical_call_after_a_restart_has_the_same_identity_and_a_repeat_a_new_one() {
        let first_episode = CallCounter::default();
        let a = first_episode.next("run-1", "records", "create", &json!({ "b": 1, "a": [2] }));
        let again = first_episode.next("run-1", "records", "create", &json!({ "a": [2], "b": 1 }));
        assert_ne!(
            a, again,
            "a second identical call in one episode is a new call"
        );

        let resumed = CallCounter::default();
        assert_eq!(
            resumed.next("run-1", "records", "create", &json!({ "a": [2], "b": 1 })),
            a,
            "the same call after a restart is the call already made"
        );
        assert_ne!(
            resumed.next("run-2", "records", "create", &json!({ "a": [2], "b": 1 })),
            a
        );
        assert_ne!(
            resumed.next("run-1", "records", "create", &json!({ "a": [3], "b": 1 })),
            a
        );
    }
}
