// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The concrete views of sven's terminal and the one function that
//! registers them (SL-SPEC-012 REG-3). Each implements the view contract
//! (`windows::view::View`); the window system knows none of them by type.

// A view waits for no file, program or blocking receive: it asks by a load
// effect (SL-SPEC-012 RSP-3, RSP-5, `clippy.toml`).
#![deny(clippy::disallowed_methods)]

pub(crate) mod attention;
pub(crate) mod changes;
pub(crate) mod library;
pub(crate) mod viewer;
pub(crate) mod work;

#[cfg(test)]
pub(crate) mod testing;

use sven_interaction::actions::Capabilities;

use crate::keymap::Scope;
use crate::windows::registry::{Place, ViewRegistry, ViewSpec};

/// What the terminal itself carries out of the model's actions: it steers
/// and stops its own agent and controls the goal; loop commands do not
/// reach a loop from here.
pub(crate) const TERMINAL_CAPABILITIES: Capabilities = Capabilities {
    steer: true,
    loops: false,
    resolve: false,
    goals: true,
    // A running conversation is not forked from the terminal yet; the
    // session library forks a saved one.
    fork: false,
};

/// Every view of the terminal, by its registered name. Adding a view is one
/// entry here (SL-SPEC-012 section 17.2).
pub(crate) fn registry() -> ViewRegistry {
    ViewRegistry::new(vec![
        ViewSpec {
            name: "work",
            description: "Open the work view: runs, steps and agents",
            scopes: &[Scope::Work],
            all_conversations: false,
            place: Place::Auto,
            share: 50,
            make: work::WorkView::boxed,
        },
        ViewSpec {
            name: "attention",
            description: "Open the attention view: what waits for you in every conversation",
            scopes: &[Scope::Attention],
            all_conversations: true,
            place: Place::Auto,
            share: 50,
            make: attention::AttentionView::boxed,
        },
        ViewSpec {
            name: "changes",
            description:
                "Open the changes view: the files the conversation changed, with their diffs",
            scopes: &[Scope::Changes],
            all_conversations: false,
            place: Place::Auto,
            share: 50,
            make: changes::ChangesView::boxed,
        },
        ViewSpec {
            name: "library",
            description: "Open the library: every saved conversation",
            scopes: &[Scope::Picker, Scope::PickerText],
            all_conversations: true,
            place: Place::Auto,
            share: 50,
            make: library::LibraryView::boxed,
        },
        ViewSpec {
            name: "viewer",
            description: "Open the viewer: the whole transcript, read as in less",
            scopes: &[Scope::Pager, Scope::Search],
            all_conversations: false,
            place: Place::Auto,
            share: 50,
            make: viewer::ViewerView::boxed,
        },
    ])
}

#[cfg(test)]
mod tests {
    /// SL-SPEC-012 RSP-5, VER-W15: the window system and the views deny the
    /// methods that would make the drawing task wait, so a view that reads a
    /// file fails the lint gate (`make check` runs clippy with `-D warnings`).
    #[test]
    fn the_drawing_task_cannot_read_a_file_or_run_a_program() {
        let refused = include_str!("../../clippy.toml");
        for method in [
            "std::fs::read\"",
            "std::fs::write\"",
            "std::process::Command::new\"",
            "sven_session_store::load_session_from\"",
            "futures::executor::block_on\"",
        ] {
            assert!(refused.contains(method), "clippy.toml refuses {method}");
        }
        for module in [include_str!("mod.rs"), include_str!("../windows/mod.rs")] {
            assert!(module.contains("#![deny(clippy::disallowed_methods)]"));
        }
    }
}
