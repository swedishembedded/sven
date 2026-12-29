// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans that a person can see, steer and trust
// while an agent works through them, for its clients. If your team needs
// expertise in visible agent plans across terminals, browsers and editors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Pane facts that a fixture cannot pin: they depend on what the surface
//! knows, not on the journal (SL-SPEC-014 17.5).

use sven_interaction::actions::Capabilities;
use sven_interaction::{loop_pane, Model, Source};

/// A surface that knows the conversation holds a loop, and has not read its
/// journal yet, shows "Loading the plan", not nothing; once the journal is
/// read it shows no pane for a conversation without a plan.
#[test]
fn a_pane_says_it_is_loading_until_the_journal_is_read() {
    let mut model = Model::main(Source::Record);
    assert!(loop_pane(model.snapshot(), Capabilities::all()).is_none());
    model.loading(true);
    let pane = loop_pane(model.snapshot(), Capabilities::all()).expect("a loading pane");
    assert!(pane.header.loading);
    assert_eq!(pane.header.caption, "Loading the plan");
    assert!(!pane.header.main.available);
    assert!(pane.rows.is_empty());
    model.loading(false);
    assert!(loop_pane(model.snapshot(), Capabilities::all()).is_none());
}
