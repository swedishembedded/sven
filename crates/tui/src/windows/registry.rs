// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The registry of views by name (SL-SPEC-012 section 6.2). Every list of
//! views comes from here: the names a key or the palette opens, the scopes
//! the conflict test checks, the views the snapshot tests draw (REG-2). A
//! view added later is one entry here and is then usable everywhere.

use crate::keymap::Scope;

use super::view::View;

/// Where a new pane of a view opens by default (OPEN-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// By the shape of the pane in focus (OPEN-3).
    Auto,
    /// Across the whole bottom edge (a dock, OPEN-4).
    FarBelow,
}

/// One kind of view.
pub(crate) struct ViewSpec {
    pub name: &'static str,
    /// A line for the palette.
    pub description: &'static str,
    /// Every key scope the view can be in.
    pub scopes: &'static [Scope],
    /// Whether it shows all open conversations rather than one.
    pub all_conversations: bool,
    pub place: Place,
    /// The share of a new pane, in hundredths of the split.
    pub share: u16,
    /// Makes a view.
    pub make: fn() -> Box<dyn View>,
}

/// Every kind of view, by its registered name.
pub(crate) struct ViewRegistry {
    specs: Vec<ViewSpec>,
}

impl ViewRegistry {
    pub(crate) fn new(specs: Vec<ViewSpec>) -> Self {
        let mut names: Vec<&str> = specs.iter().map(|s| s.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(
            names.len(),
            specs.len(),
            "two views registered under one name"
        );
        Self { specs }
    }

    pub(crate) fn get(&self, name: &str) -> Option<&ViewSpec> {
        self.specs.iter().find(|s| s.name == name)
    }

    /// A new view of `name`, when one is registered.
    pub(crate) fn make(&self, name: &str) -> Option<Box<dyn View>> {
        self.get(name).map(|s| (s.make)())
    }

    pub(crate) fn specs(&self) -> &[ViewSpec] {
        &self.specs
    }

    /// The entries, to make a registry with one more (a test's view).
    #[cfg(test)]
    pub(crate) fn into_specs(self) -> Vec<ViewSpec> {
        self.specs
    }
}
