// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The contract of a harness's inputs and outputs: which inputs a run must be
//! given and what an optional one defaults to, and the JSON Schema a `json`
//! value must satisfy. The compiler checks the declarations; the host checks
//! a run's inputs before anything starts and its outputs when it returns.
//!
//! Swedish Embedded AB implements solutions for typed, validated contracts
//! between agent workflows and the systems that call them for its clients.
//! If your team needs expertise in reliable agent interfaces then you can
//! procure our services by sending an email to info@swedishembedded.com.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::error::HarnessError;
use crate::steps::InputValue;
use crate::value_type::IOType;

fn type_word(ty: &IOType) -> &'static str {
    match ty {
        IOType::String => "a string",
        IOType::Number => "a number",
        IOType::Boolean => "a boolean",
        IOType::Json => "any JSON value",
        IOType::File => "a workspace-relative file path",
        IOType::Artifact => "an artifact {id, digest}",
    }
}

impl InputValue {
    /// Whether `value` satisfies this field: its type, and its schema when it
    /// has one. The message names what is wrong, without the field's name.
    ///
    /// # Errors
    ///
    /// The value does not fit.
    pub fn check(&self, value: &Value) -> Result<(), String> {
        if !self.ty.matches(value) {
            return Err(format!("must be {}", type_word(&self.ty)));
        }
        if let Some(schema) = &self.schema {
            let validator = jsonschema::validator_for(schema)
                .map_err(|e| format!("has a schema that does not compile: {e}"))?;
            let first = validator
                .iter_errors(value)
                .next()
                .map(|error| (error.instance_path().to_string(), error.to_string()));
            if let Some((at, error)) = first {
                return Err(if at.is_empty() {
                    format!("does not match its schema: {error}")
                } else {
                    format!("does not match its schema at {at}: {error}")
                });
            }
        }
        Ok(())
    }

    /// The value an optional input takes when a run is not given it: its
    /// `default`, else `null`. `None` for a required input.
    #[must_use]
    pub fn absent_value(&self) -> Option<Value> {
        (!self.required).then(|| self.default.clone().unwrap_or(Value::Null))
    }
}

/// Checks the declared `inputs` and `outputs`: a `schema` only on a `json`
/// field, and one that compiles; a `default` that fits its field; no
/// `required` or `default` on an output.
///
/// # Errors
///
/// [`HarnessError::Invalid`] naming the field.
pub(crate) fn validate_declared(
    inputs: Option<&BTreeMap<String, InputValue>>,
    outputs: Option<&BTreeMap<String, InputValue>>,
) -> Result<(), HarnessError> {
    let invalid = |place: String, why: &str| HarnessError::Invalid(format!("{place}: {why}"));
    for (kind, fields) in [("inputs", inputs), ("outputs", outputs)] {
        for (name, field) in fields.into_iter().flatten() {
            let place = format!("{kind}.{name}");
            if let Some(schema) = &field.schema {
                if field.ty != IOType::Json {
                    return Err(invalid(place, "`schema` applies to a `json` field only"));
                }
                if let Err(e) = jsonschema::validator_for(schema) {
                    return Err(invalid(place, &format!("`schema` does not compile: {e}")));
                }
            }
            if kind == "outputs" && (!field.required || field.default.is_some()) {
                return Err(invalid(place, "an output has no `required` or `default`"));
            }
            if let Some(default) = &field.default {
                if let Err(why) = field.check(default) {
                    return Err(invalid(place, &format!("its `default` {why}")));
                }
            }
        }
    }
    Ok(())
}
