// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The keys a configuration section recognises, read from the section's own
//! type, and the report of every key in a document that none recognises.
//!
//! A section's type derives [`schemars::JsonSchema`] beside its
//! `Deserialize`, so the keys it reads are declared once, by its fields:
//! renamed, tagged, untagged and flattened ones as serde reads them. A key
//! sven accepts but no longer acts on is declared on the type that would hold
//! it, with the reason the report gives, and a key accepted in silence
//! though no field reads it is named beside it:
//!
//! ```ignore
//! #[derive(Deserialize, JsonSchema)]
//! #[schemars(extend(
//!     "x-ignored" = { "old_key": "what replaces it" },
//!     "x-accepted" = ["quiet_key"],
//! ))]
//! struct Section { /* ... */ }
//! ```
//!
//! The program that loads a document asks it which of its keys the type of
//! the whole file does not know ([`crate::ConfigDocument::unknown_keys`]).
//! Only mappings are looked into: a value whose type takes any mapping (a
//! `serde_json::Value`, a map of free-form values) and every list are
//! accepted as written. A serde `alias` is not part of the type's JSON
//! Schema; a section that adds one declares the alias as a property too.
//! This crate knows no section itself.

use schemars::JsonSchema;
use serde_json::Value as Json;
use serde_yaml::Value;

/// The extension a section's type names its ignored keys under: an object
/// of key to the reason it is ignored.
const IGNORED: &str = "x-ignored";

/// The extension a section's type names the keys it accepts without a
/// field under: a list of keys, reported never and looked into never.
const ACCEPTED: &str = "x-accepted";

/// The schema of any value at all.
static ANY: Json = Json::Bool(true);

/// The keys of a configuration value, as its type declares them.
#[derive(Clone, Debug)]
pub struct Schema {
    /// The JSON Schema of the type: the root, with its `$defs`.
    root: Json,
}

/// What a set of schemas, taken together, says about the keys of a mapping.
#[derive(Default)]
struct Keys<'a> {
    /// Whether any of them names its keys; without that, any key is accepted.
    named: bool,
    /// Each key named, with every schema it is described by.
    fields: Vec<(&'a str, Vec<&'a Json>)>,
    /// Keys accepted but acted on by nothing, with the reason.
    ignored: Vec<(&'a str, &'a str)>,
    /// The schemas of a key no field names (a map's entries), if any.
    entries: Vec<&'a Json>,
}

impl Schema {
    /// The keys `T` reads.
    #[must_use]
    pub fn of<T: JsonSchema>() -> Self {
        Self {
            root: schemars::schema_for!(T).to_value(),
        }
    }

    /// This schema with `key` also recognised at the root and not looked
    /// into: a section another program reads from the same file.
    ///
    /// # Panics
    ///
    /// If the root is not a mapping of named keys - a composition error in
    /// the program, not in the user's file.
    #[must_use]
    pub fn allowing(mut self, key: &str) -> Self {
        let properties = self
            .root
            .get_mut("properties")
            .and_then(Json::as_object_mut)
            .unwrap_or_else(|| panic!("`{key}` allowed beside a type that names no keys"));
        properties.insert(key.to_string(), Json::Bool(true));
        self
    }

    /// Records a warning for every key under `value` this schema does not
    /// recognise, and one for every ignored key present.
    pub(crate) fn report(&self, value: &Value, warnings: &mut Vec<String>) {
        self.report_at(&[&self.root], value, "", warnings);
    }

    /// [`Self::report`] for `value` described by `schemas` (a key is known
    /// when any of them knows it), at the dotted `path` (empty at the root).
    fn report_at(&self, schemas: &[&Json], value: &Value, path: &str, warnings: &mut Vec<String>) {
        let Value::Mapping(map) = value else {
            return;
        };
        let mut keys = Keys::default();
        for schema in schemas {
            self.collect(schema, &mut keys);
        }
        if !keys.named && keys.entries.is_empty() {
            return;
        }
        for (key, value) in map {
            let Value::String(key) = key else {
                continue;
            };
            let full_path = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            if let Some((_, reason)) = keys.ignored.iter().find(|(name, _)| name == key) {
                warnings.push(format!("Config section `{full_path}` is ignored: {reason}"));
            } else if let Some((_, field)) = keys.fields.iter().find(|(name, _)| name == key) {
                self.report_at(field, value, &full_path, warnings);
            } else if !keys.entries.is_empty() {
                self.report_at(&keys.entries, value, &format!("{path}.{key}"), warnings);
            } else {
                warnings.push(format!(
                    "Unrecognised config field `{path}.{key}` - check spelling or update sven"
                ));
            }
        }
    }

    /// Adds what `schema` says about a mapping's keys to `keys`, following
    /// references and the branches of `allOf`, `anyOf` and `oneOf` (an
    /// enum's variants, an `Option`, a flattened type).
    fn collect<'a>(&'a self, schema: &'a Json, keys: &mut Keys<'a>) {
        let Json::Object(schema) = schema else {
            // `true`: any value at all.
            return;
        };
        if let Some(target) = schema.get("$ref").and_then(Json::as_str) {
            if let Some(target) = target.strip_prefix('#').and_then(|p| self.root.pointer(p)) {
                self.collect(target, keys);
            }
        }
        for branches in ["allOf", "anyOf", "oneOf"] {
            for branch in schema
                .get(branches)
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
            {
                self.collect(branch, keys);
            }
        }
        if let Some(properties) = schema.get("properties").and_then(Json::as_object) {
            keys.named = true;
            for (name, property) in properties {
                match keys.fields.iter_mut().find(|(known, _)| known == name) {
                    Some((_, described)) => described.push(property),
                    None => keys.fields.push((name, vec![property])),
                }
            }
        }
        if let Some(ignored) = schema.get(IGNORED).and_then(Json::as_object) {
            keys.named = true;
            keys.ignored.extend(
                ignored
                    .iter()
                    .filter_map(|(name, reason)| Some((name.as_str(), reason.as_str()?))),
            );
        }
        if let Some(accepted) = schema.get(ACCEPTED).and_then(Json::as_array) {
            keys.named = true;
            for name in accepted.iter().filter_map(Json::as_str) {
                keys.fields.push((name, vec![&ANY]));
            }
        }
        match schema.get("additionalProperties") {
            None | Some(Json::Bool(false)) => {}
            Some(entries) => keys.entries.push(entries),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use schemars::JsonSchema;

    use super::Schema;
    use crate::ConfigDocument;

    #[allow(dead_code)]
    #[derive(JsonSchema)]
    struct File {
        model: Model,
        servers: BTreeMap<String, Server>,
        memory: Option<Memory>,
        #[serde(flatten)]
        limits: Limits,
    }

    #[allow(dead_code)]
    #[derive(JsonSchema)]
    struct Model {
        provider: String,
        #[serde(rename = "name")]
        model_name: String,
    }

    #[allow(dead_code)]
    #[derive(JsonSchema)]
    struct Server {
        transport: Transport,
        env: BTreeMap<String, String>,
        options: serde_json::Value,
    }

    #[allow(dead_code)]
    #[derive(JsonSchema)]
    #[serde(tag = "type", rename_all = "lowercase")]
    enum Transport {
        Stdio { command: String },
        Http { url: String },
    }

    #[allow(dead_code)]
    #[derive(JsonSchema)]
    #[schemars(extend(
        "x-ignored" = { "learning": "nothing reads it" },
        "x-accepted" = ["legacy"],
    ))]
    struct Memory {
        file: String,
    }

    #[allow(dead_code)]
    #[derive(JsonSchema)]
    struct Limits {
        rounds: u32,
    }

    fn report(schema: &Schema, yaml: &str) -> Vec<String> {
        ConfigDocument::from_yaml(yaml)
            .unwrap()
            .unknown_keys(schema)
    }

    #[test]
    fn known_keys_earn_no_warning() {
        let yaml = "model: {provider: openai, name: gpt}\nrounds: 3\nservers:\n  a:\n    transport: {type: http, url: u}\n    env: {ANY: thing}\n    options: {any: {thing: 1}}\nmemory: {file: f}\n";
        assert_eq!(report(&Schema::of::<File>(), yaml), Vec::<String>::new());
    }

    #[test]
    fn an_unknown_key_is_named_by_its_path() {
        let warnings = report(
            &Schema::of::<File>(),
            "modle: x\nmodel: {model_name: y}\nservers: {a: {transport: {type: stdio, url: u, typ: http}}}\nmemory: {fil: f}\n",
        );
        assert_eq!(
            warnings,
            [
                "Unrecognised config field `.modle` - check spelling or update sven",
                "Unrecognised config field `model.model_name` - check spelling or update sven",
                "Unrecognised config field `servers.a.transport.typ` - check spelling or update sven",
                "Unrecognised config field `memory.fil` - check spelling or update sven",
            ]
        );
    }

    #[test]
    fn an_ignored_key_earns_one_warning_and_an_accepted_one_none() {
        let warnings = report(
            &Schema::of::<File>(),
            "memory:\n  file: f\n  legacy: {a: 1}\n  learning: {a: 1, b: 2}\n",
        );
        assert_eq!(
            warnings,
            ["Config section `memory.learning` is ignored: nothing reads it"]
        );
    }

    #[test]
    fn allowing_accepts_a_key_without_looking_into_it() {
        let schema = Schema::of::<Limits>().allowing("tui");
        assert_eq!(
            report(&schema, "rounds: 1\ntui: {anything: 1}\nother: 2\n"),
            ["Unrecognised config field `.other` - check spelling or update sven"]
        );
    }
}
