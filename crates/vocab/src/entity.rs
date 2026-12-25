// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Typed objects a tool result names, which clients show as cards.
//!
//! Swedish Embedded AB implements agent interfaces that show work as
//! actionable objects rather than walls of text for its clients. If your team
//! needs expertise in structured agent output then you can procure our
//! services by sending an email to info@swedishembedded.com.
//!
//! A tool can return entities beside its text ([`EntityRef`]): a loop it
//! found, a run it started, a result it measured, or an object of a service
//! that the client knows only by the label the service gives it. Every field
//! is bounded by a constant here, so a tool cannot fill an event or a record
//! with them ([`bounded`]). A client that does not know an entity's kind
//! shows it as a reference with its title and link; it never drops it.

use serde::{Deserialize, Serialize};

/// Most entities one tool result carries.
pub const MAX_ENTITIES: usize = 20;
/// Most fields one entity carries.
pub const MAX_ENTITY_FIELDS: usize = 12;
/// Most actions one entity offers (a card's primary actions).
pub const MAX_ENTITY_ACTIONS: usize = 3;
/// Longest text of any field of an entity, in characters.
pub const MAX_ENTITY_TEXT: usize = 240;

/// One labelled value an entity shows when its card is opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityField {
    pub label: String,
    pub value: String,
}

/// One typed object a tool result names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityRef {
    /// What it is: a kind clients know (`loop`, `loop_run`, `artifact`,
    /// `result`, `repository`, `code_changes`, `plan`) or any other word,
    /// which a client shows as a reference.
    pub kind: String,
    /// Stable for the object, so two results naming it name one card.
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// One word for its state.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state: String,
    /// The label a service gives a kind the client does not know.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<EntityField>,
    /// Actions a client may offer for it, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// Where it is: a URL or a path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

fn cut(text: &mut String) {
    if let Some((at, _)) = text.char_indices().nth(MAX_ENTITY_TEXT) {
        text.truncate(at);
    }
}

impl EntityRef {
    /// The entity with every field within its bound.
    #[must_use]
    pub fn bounded(mut self) -> Self {
        for text in [
            &mut self.kind,
            &mut self.id,
            &mut self.title,
            &mut self.summary,
            &mut self.state,
            &mut self.label,
        ] {
            cut(text);
        }
        if let Some(link) = &mut self.link {
            cut(link);
        }
        self.fields.truncate(MAX_ENTITY_FIELDS);
        for field in &mut self.fields {
            cut(&mut field.label);
            cut(&mut field.value);
        }
        self.actions.truncate(MAX_ENTITY_ACTIONS);
        for action in &mut self.actions {
            cut(action);
        }
        self
    }
}

/// The first [`MAX_ENTITIES`] of `entities`, each within its bounds.
#[must_use]
pub fn bounded(entities: Vec<EntityRef>) -> Vec<EntityRef> {
    entities
        .into_iter()
        .take(MAX_ENTITIES)
        .map(EntityRef::bounded)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity(n: usize) -> EntityRef {
        EntityRef {
            kind: "loop".into(),
            id: format!("l{n}"),
            title: "x".repeat(1000),
            summary: String::new(),
            state: String::new(),
            label: String::new(),
            fields: (0..50)
                .map(|i| EntityField {
                    label: format!("f{i}"),
                    value: "v".into(),
                })
                .collect(),
            actions: vec!["open".into(), "run".into(), "inspect".into(), "copy".into()],
            link: None,
        }
    }

    #[test]
    fn a_tool_cannot_carry_more_than_the_bounds() {
        let shown = bounded((0..30).map(entity).collect());
        assert_eq!(shown.len(), MAX_ENTITIES);
        let first = &shown[0];
        assert_eq!(first.title.chars().count(), MAX_ENTITY_TEXT);
        assert_eq!(first.fields.len(), MAX_ENTITY_FIELDS);
        assert_eq!(first.actions, ["open", "run", "inspect"]);
    }

    #[test]
    fn an_entity_is_written_without_its_empty_fields() {
        let json = serde_json::to_value(EntityRef {
            title: "t".into(),
            fields: Vec::new(),
            actions: Vec::new(),
            ..entity(1)
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"kind": "loop", "id": "l1", "title": "t"})
        );
    }
}
