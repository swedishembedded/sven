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
pub(crate) mod chat;
pub(crate) mod library;
pub(crate) mod viewer;
pub(crate) mod work;
pub(crate) mod work_loop;

#[cfg(test)]
pub(crate) mod testing;

use sven_interaction::actions::Capabilities;

use crate::keymap::Scope;
use crate::windows::registry::{Place, ViewRegistry, ViewSpec};

/// What the terminal itself carries out of the model's actions: it steers
/// and stops its own agent, controls the goal, and holds the conversation's
/// loop on a host of its own (SL-SPEC-014 TRM-8): open, start, pause, fill,
/// run again and close are commands to it.
pub(crate) const TERMINAL_CAPABILITIES: Capabilities = Capabilities {
    steer: true,
    loops: false,
    resolve: false,
    goals: true,
    // A running conversation is not forked from the terminal yet; the
    // session library forks a saved one.
    fork: false,
    conversation_loops: true,
};

/// Every view of the terminal, by its registered name. Adding a view is one
/// entry here (SL-SPEC-012 section 17.2).
pub(crate) fn registry() -> ViewRegistry {
    ViewRegistry::new(vec![
        ViewSpec {
            name: "chat",
            description: "Open a chat: the conversation and its input box",
            scopes: &[
                Scope::Chat,
                Scope::Input,
                Scope::Queue,
                Scope::Search,
                Scope::Edit,
                Scope::Completion,
            ],
            all_conversations: false,
            place: Place::Auto,
            share: 50,
            make: chat::ChatView::boxed,
        },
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

#[cfg(test)]
mod a_view_added_later {
    use ratatui::{
        buffer::Buffer,
        layout::{Position, Rect},
        text::Line,
        widgets::Widget,
    };

    use crate::app::App;
    use crate::keymap::Scope;
    use crate::keys::Action;
    use crate::windows::registry::{Place, ViewRegistry, ViewSpec};
    use crate::windows::view::{Effect, Reply, Title, View, ViewContext};

    /// A view no code of the window system or the app knows: it counts the
    /// lines it is asked to move and draws the count.
    #[derive(Default)]
    struct Counter {
        moved: usize,
    }

    impl View for Counter {
        fn name(&self) -> &'static str {
            "counter"
        }
        fn title(&self, _cx: &ViewContext) -> Title {
            Title {
                name: "counter".into(),
                state: format!("{} moved", self.moved),
                lit: false,
            }
        }
        fn min_size(&self) -> (u16, u16) {
            (10, 1)
        }
        fn scope(&self) -> Scope {
            Scope::Pager
        }
        fn draw(
            &mut self,
            area: Rect,
            buf: &mut Buffer,
            _cx: &ViewContext,
            _focused: bool,
        ) -> Option<Position> {
            Line::from(format!("counter moved {}", self.moved)).render(area, buf);
            None
        }
        fn act(&mut self, action: &Action, _cx: &ViewContext) -> Reply {
            match action {
                Action::PagerLineDown => {
                    self.moved += 1;
                    Reply::took()
                }
                Action::PagerClose => Reply::effect(Effect::Close),
                _ => Reply::NotMine,
            }
        }
    }

    /// SL-SPEC-012 ARC-5 (as far as W1 goes): a view added by one entry of
    /// the registry is opened by its name, drawn, given its keys and closed
    /// with no change to the window system, the key routing or the host.
    #[tokio::test]
    async fn a_view_registered_in_a_test_works_with_no_other_change() {
        let (mut app, _rx) = App::for_testing();
        let mut specs = super::registry().into_specs();
        specs.push(ViewSpec {
            name: "counter",
            description: "a view of the test",
            scopes: &[Scope::Pager],
            all_conversations: false,
            place: Place::Auto,
            share: 50,
            make: || Box::new(Counter::default()),
        });
        app.views = ViewRegistry::new(specs);
        app.open_view("counter").await;
        app.view_action(Action::PagerLineDown).await;
        app.view_action(Action::PagerLineDown).await;
        assert!(app.screen_text(60, 10).contains("counter moved 2"));
        app.view_action(Action::PagerClose).await;
        assert!(app.view_named("counter").is_none());
    }
}

#[cfg(test)]
mod scopes {
    use crate::keymap::{Scope, PANE_SCOPES};

    /// SL-SPEC-012 KEYW-5: every scope a registered view can be in is one
    /// the key map's conflict test checks with the global scope, or the
    /// chat's own; a view added with a new scope fails here until the key
    /// map knows it.
    #[test]
    fn every_scope_of_a_registered_view_is_checked_for_conflicts() {
        let chat = [
            Scope::Chat,
            Scope::Input,
            Scope::Queue,
            Scope::Search,
            Scope::Edit,
            Scope::Completion,
        ];
        for spec in super::registry().specs() {
            for scope in spec.scopes {
                assert!(
                    PANE_SCOPES.contains(scope) || (spec.name == "chat" && chat.contains(scope)),
                    "{} {:?}",
                    spec.name,
                    scope
                );
            }
        }
    }
}

#[cfg(test)]
mod placeholders {
    use crate::keymap::{Keymap, Profile, Scope};
    use crate::keys::Action;
    use crate::views::testing::Context;
    use crate::windows::view::Next;

    /// SL-SPEC-012 PH-1, PH-2, PH-6: every registered view but the chat
    /// says what it shows when it has nothing yet, and every action a
    /// placeholder names has a key, or the palette has one, in both
    /// profiles.
    #[test]
    fn every_view_says_what_it_shows_and_how_to_get_it() {
        let context = Context::of(sven_interaction::Model::main(
            sven_interaction::Source::Events,
        ));
        context.with(|cx| {
            for spec in super::registry()
                .specs()
                .iter()
                .filter(|s| s.name != "chat" && s.name != "viewer")
            {
                let view = (spec.make)();
                let placeholder = view
                    .placeholder(cx)
                    .unwrap_or_else(|| panic!("{} has a placeholder", spec.name));
                assert!(!placeholder.what.is_empty(), "{}", spec.name);
                if let Some(Next::Do { action, scope, .. }) = placeholder.next {
                    for profile in [Profile::Vim, Profile::Cua] {
                        let map = Keymap::of(profile);
                        let reachable = map.keys_for(scope, &action).is_some()
                            || map.keys_for(Scope::Global, &action).is_some()
                            || map.keys_for(Scope::Global, &Action::OpenPalette).is_some();
                        assert!(reachable, "{}: {action:?} in {profile:?}", spec.name);
                    }
                }
            }
        });
    }
}
