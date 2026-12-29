// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for starting agent work in the
// place a person already trusts, from any surface, for its clients. If your
// team needs expertise in terminal interfaces for agent runtimes then you
// can procure our services by sending an email to info@swedishembedded.com.
//! `/new --on [place]`: a conversation that every surface shows, started from
//! the terminal in a place the person chooses (SL-SPEC-004 TUI-27). `here`
//! is this computer: a new session that runs here and is recorded on the
//! server from its first entry, as `/share` records one. Any other place is
//! one the server lists (an environment of the account): the conversation is
//! made there and the terminal attaches to it as it does to one it opens from
//! the library (TUI-26). The server is asked off the drawing task (RSP-1).

use crate::app::service_conversations::{
    library_entry, ServiceConversation, ServicePlace, SharedServiceConversations,
};
use crate::app::view_host::Answer;
use crate::app::App;
use crate::ui::toast::Toast;

/// The place name for this computer.
const HERE: &str = "here";

const NOT_SIGNED_IN: &str = "not signed in: run `sven auth login --server URL`, then start sven again, to start a conversation every surface shows";

/// The place `wanted` names among `places`: by id or whole name, else the one
/// place whose name contains it, in any case.
fn choose<'a>(places: &'a [ServicePlace], wanted: &str) -> Result<&'a ServicePlace, String> {
    let lower = wanted.to_lowercase();
    if let Some(exact) = places
        .iter()
        .find(|p| p.id == wanted || p.name.to_lowercase() == lower)
    {
        return Ok(exact);
    }
    let partial: Vec<&ServicePlace> = places
        .iter()
        .filter(|p| p.name.to_lowercase().contains(&lower))
        .collect();
    match partial.as_slice() {
        [one] => Ok(one),
        [] => Err(format!(
            "no place named \"{wanted}\"; /new --on lists the places"
        )),
        many => Err(format!(
            "\"{wanted}\" names more than one place ({}); give the whole name",
            many.iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The text of the list `/new --on` shows.
fn list_of(places: &[ServicePlace]) -> String {
    let mut text = String::from(
        "Places for a new conversation that every surface shows:\n\n  here - this computer, recorded on the server from its first entry\n",
    );
    for place in places {
        text.push_str(&format!("  {} - {}\n", place.name, place.detail));
    }
    text.push_str("\n/new --on <place> starts one there.");
    text
}

impl App {
    /// `/new --on [place]`. Nothing here waits for the server.
    pub(crate) fn new_conversation_on(&mut self, place: Option<String>) {
        let Some(server) = self.service_conversations.clone() else {
            self.ui.push_toast(Toast::error(NOT_SIGNED_IN));
            return;
        };
        if place
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(HERE))
        {
            // The session is new, so the record starts from its first entry.
            self.new_session();
            self.share();
            return;
        }
        self.list_places(&server, place);
    }

    fn list_places(&mut self, server: &SharedServiceConversations, wanted: Option<String>) {
        let places = server.places();
        self.background.spawn_async(async move {
            Answer::Places {
                wanted,
                answer: places.await,
            }
        });
    }

    /// The server's places came back: show them, or start the conversation
    /// in the one the person named.
    pub(crate) fn places_listed(
        &mut self,
        wanted: Option<String>,
        answer: Result<Vec<ServicePlace>, String>,
    ) {
        let places = match answer {
            Ok(places) => places,
            Err(why) => {
                self.ui
                    .push_toast(Toast::error(format!("no places: {why}")));
                return;
            }
        };
        let Some(wanted) = wanted else {
            self.show_notice(&list_of(&places));
            return;
        };
        let Some(server) = self.service_conversations.clone() else {
            return;
        };
        match choose(&places, &wanted) {
            Ok(place) => {
                let started = server.start_in(&place.id);
                self.background
                    .spawn_async(async move { Answer::Started(started.await) });
            }
            Err(why) => self.ui.push_toast(Toast::error(why)),
        }
    }

    /// The conversation the server made: registered as the server's and
    /// shown here, attached to it as when the library opens one.
    pub(crate) fn server_conversation_started(
        &mut self,
        started: Result<ServiceConversation, String>,
    ) {
        match started {
            Ok(conversation) => {
                let id = self.sessions.ensure_registered(library_entry(conversation));
                self.show_conversation_here(id);
            }
            Err(why) => self
                .ui
                .push_toast(Toast::error(format!("not started: {why}"))),
        }
    }
}
