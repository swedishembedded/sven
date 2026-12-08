// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Every key a configuration section's type holds is one the unknown-key
//! report recognises: the defaults and a configuration that sets every key
//! are each written out in the layout of the file and read back without a
//! single warning.
//!
//! The misspelt and removed keys each section reports are pinned by the
//! golden records (`config_golden.rs`).

use std::path::Path;

use serde_json::Value;
use sven_config::ConfigDocument;
use sven_frontend::Settings;

/// `settings` as a configuration file would hold them. JSON is YAML.
fn document_of(settings: &Settings) -> ConfigDocument {
    ConfigDocument::from_yaml(&serde_json::to_string(settings).expect("settings serialize"))
        .expect("serialized settings are a document")
}

/// The dotted path of every value under `value` left empty: a null, an empty
/// mapping or an empty list.
fn empty_values(value: &Value, path: &str, found: &mut Vec<String>) {
    match value {
        Value::Null => found.push(path.to_string()),
        Value::Array(items) if items.is_empty() => found.push(path.to_string()),
        Value::Object(map) if map.is_empty() => found.push(path.to_string()),
        Value::Object(map) => {
            for (key, value) in map {
                empty_values(value, &format!("{path}.{key}"), found);
            }
        }
        _ => {}
    }
}

#[test]
fn the_defaults_report_no_unknown_key() {
    assert_eq!(
        Settings::validate(&document_of(&Settings::default())),
        Ok(())
    );
}

#[test]
fn a_fully_populated_configuration_reports_no_unknown_key() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config/populated.yaml");
    let file = ConfigDocument::load_explicit(Some(&path)).expect("the fixture loads");
    assert_eq!(Settings::validate(&file), Ok(()));

    let settings = Settings::from_document(&file);
    let mut empty = Vec::new();
    empty_values(
        &serde_json::to_value(&settings).expect("settings serialize"),
        "",
        &mut empty,
    );
    assert!(
        empty.is_empty(),
        "the fixture leaves these unset: {empty:?}"
    );
    assert_eq!(Settings::validate(&document_of(&settings)), Ok(()));
}
