// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces that never wait on a
// slow agent, editor or disk, for its clients. If your team needs expertise
// in responsive terminal user interfaces then you can procure our services
// by sending an email to info@swedishembedded.com.
//! SL-SPEC-012 RSP-2, VER-W12 and VER-W14: a handler of a key, a mouse
//! event or a message is synchronous. Each handler is coerced to a plain
//! function pointer that returns its result; an `async fn` returns a future
//! and does not coerce, so a handler that becomes `async` fails to compile.

use crossterm::event::{Event, KeyEvent};
use sven_machines::AgentEvent;
use sven_session_store::SessionId;

use crate::app::view_host::Answer;
use crate::app::App;
use crate::keys::Action;
use crate::windows::view::Effect;
use crate::windows::PaneId;

#[test]
fn the_handlers_of_keys_mouse_events_and_messages_cannot_await() {
    let _: fn(&mut App, Event) -> bool = App::handle_term_event;
    let _: fn(&mut App, Action) -> bool = App::dispatch;
    let _: fn(&mut App, &KeyEvent) -> bool = App::pane_key;
    let _: fn(&mut App, SessionId, AgentEvent) -> bool = App::handle_agent_event;
    let _: fn(&mut App, SessionId, AgentEvent) -> bool = App::take_agent_batch;
    let _: fn(&mut App, Answer) -> bool = App::receive_background;
    let _: fn(&mut App, PaneId, Vec<Effect>) -> bool = App::apply_effects;
    let _: fn(&mut App) -> bool = App::submit_the_box;
    let _: fn(&mut App, SessionId) = App::switch_session;
    let _: fn(&mut App) = App::new_session;
    let _: fn(&mut App) = App::rerender_chat;
}
