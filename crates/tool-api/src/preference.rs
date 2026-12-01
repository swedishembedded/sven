// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A model the person prefers for one kind of work (reading scanned pages),
//! as the service they use says it with each message: shared between the
//! host that hears it and the tool that uses it, so a change applies from
//! the next turn without rebuilding the session.

use std::sync::{Arc, RwLock};

/// The person's preferred model, if their service named one. Clones share
/// one value.
#[derive(Clone, Default)]
pub struct PreferredModel(Arc<RwLock<Option<String>>>);

impl PreferredModel {
    /// Names the preferred model; an empty or blank name clears it.
    pub fn set(&self, model: Option<&str>) {
        let model = model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned);
        *self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = model;
    }

    /// The preferred model, if one is named.
    #[must_use]
    pub fn get(&self) -> Option<String> {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl std::fmt::Debug for PreferredModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PreferredModel").field(&self.get()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clone_sees_what_was_set_and_a_blank_name_clears_it() {
        let held = PreferredModel::default();
        let seen = held.clone();
        held.set(Some(" qwen/qwen3-vl-30b-a3b-instruct "));
        assert_eq!(
            seen.get().as_deref(),
            Some("qwen/qwen3-vl-30b-a3b-instruct")
        );
        held.set(Some("  "));
        assert_eq!(seen.get(), None);
    }
}
