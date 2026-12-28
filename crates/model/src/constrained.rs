// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent steps whose answers are checked by the
// machine and constrained by the model server where it can, for its clients.
// If your team needs expertise in schema-constrained model output then you
// can procure our services by sending an email to info@swedishembedded.com.
//! Two facts of a served model about constrained answers, and what a request
//! asks for given them (SL-SPEC-014 CON-2 to CON-5).
//!
//! * **Strict tool schemas**: the server holds a call's arguments to the
//!   tool's schema. Yes, no, or not reported; not reported is treated as no
//!   when a request is built (CON-2a), but stays apart from no here, so a
//!   surface can say "not reported".
//! * **Structured output**: the server holds the answer to a JSON schema
//!   ([`StructuredOutput::Schema`]), to valid JSON ([`StructuredOutput::Json`])
//!   or to nothing ([`StructuredOutput::None`]); or does not say.
//!
//! The model layer applies them in one place, [`ModelFacts::apply`], so no
//! driver decides a level itself and no driver names a service. sven
//! validates every constrained answer whatever the level (CON-4).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CompletionRequest, ResponseFormat};

/// What a server holds an answer to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructuredOutput {
    /// A JSON schema the request names.
    Schema,
    /// Valid JSON, with no schema.
    Json,
    /// Nothing: the answer is free text.
    None,
}

impl StructuredOutput {
    /// Reads the word of a configuration: `schema`, `json` or `none`.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "schema" => Some(Self::Schema),
            "json" => Some(Self::Json),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// The two facts of a served model. `None` is "not reported", never "no".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModelFacts {
    pub strict_tools: Option<bool>,
    pub structured_output: Option<StructuredOutput>,
}

impl ModelFacts {
    /// Nothing is known.
    pub const NOT_REPORTED: Self = Self {
        strict_tools: None,
        structured_output: None,
    };

    /// These facts where they are set, else `other`'s: how a person's
    /// configuration, the server's list and a driver's statement stack.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        Self {
            strict_tools: self.strict_tools.or(other.strict_tools),
            structured_output: self.structured_output.or(other.structured_output),
        }
    }

    /// Sets what `req` asks for by these facts:
    ///
    /// * A tool that asks for `strict` keeps it only when the fact is yes and
    ///   its schema is in the strict subset ([`is_strict_subset`]); otherwise
    ///   the tool is sent as it always was.
    /// * A response format with a schema is sent as the fact says (CON-3):
    ///   `schema` holds the server to it (`strict`), `json` asks for a JSON
    ///   object, `none` asks for no format, and not reported sends the schema
    ///   without `strict`, as before. The caller describes the schema in its
    ///   prompt and validates the answer at every level.
    pub fn apply(&self, req: &mut CompletionRequest) {
        self.apply_parts(&mut req.tools, &mut req.response_format);
    }

    /// [`Self::apply`] for a caller that holds the tools and the response
    /// format apart from the request they will be sent in.
    ///
    /// A schema outside the strict subset ([`is_strict_subset`]) cannot be
    /// held by a server that enforces a schema, so a model at the level
    /// `schema` is asked for a JSON object instead and the answer is
    /// validated as ever (FIL-5).
    pub fn apply_parts(
        &self,
        tools: &mut [crate::ToolSchema],
        response_format: &mut Option<ResponseFormat>,
    ) {
        for tool in tools {
            tool.strict = tool.strict
                && self.strict_tools == Some(true)
                && is_strict_subset(&tool.parameters);
        }
        if self.structured_output == Some(StructuredOutput::None) {
            *response_format = None;
            return;
        }
        *response_format = match response_format.take() {
            Some(ResponseFormat::JsonSchema { name, schema, .. }) => match self.structured_output {
                Some(StructuredOutput::Schema) if is_strict_subset(&schema) => {
                    Some(ResponseFormat::JsonSchema {
                        name,
                        schema,
                        strict: true,
                    })
                }
                Some(StructuredOutput::Schema) | Some(StructuredOutput::Json) => {
                    Some(ResponseFormat::JsonObject)
                }
                Some(StructuredOutput::None) | None => Some(ResponseFormat::JsonSchema {
                    name,
                    schema,
                    strict: false,
                }),
            },
            other => other,
        };
    }
}

/// Whether `schema` is in the subset that a strict tool schema allows
/// (CON-5): every object has `additionalProperties: false` and lists every
/// property as required. A value that can be absent is written required and
/// nullable, so a schema that leaves a property out of `required` is not in
/// the subset. Every nested object, array item and union branch is checked.
#[must_use]
pub fn is_strict_subset(schema: &Value) -> bool {
    let Some(object) = schema.as_object() else {
        return true;
    };
    if let Some(properties) = object.get("properties").and_then(Value::as_object) {
        let required: Vec<&str> = object
            .get("required")
            .and_then(Value::as_array)
            .map(|r| r.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if object.get("additionalProperties") != Some(&Value::Bool(false))
            || !properties.keys().all(|k| required.contains(&k.as_str()))
        {
            return false;
        }
        if !properties.values().all(is_strict_subset) {
            return false;
        }
    } else if object.get("type").and_then(Value::as_str) == Some("object")
        && object.get("additionalProperties") != Some(&Value::Bool(false))
    {
        return false;
    }
    let nested = |key: &str| -> bool {
        match object.get(key) {
            Some(Value::Array(items)) => items.iter().all(is_strict_subset),
            Some(value) => is_strict_subset(value),
            None => true,
        }
    };
    ["items", "anyOf", "oneOf", "allOf"].into_iter().all(nested)
        && object
            .get("$defs")
            .and_then(Value::as_object)
            .is_none_or(|defs| defs.values().all(is_strict_subset))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolSchema;
    use serde_json::json;

    fn tool(parameters: Value, strict: bool) -> ToolSchema {
        ToolSchema {
            name: "t".into(),
            description: String::new(),
            parameters,
            strict,
            ..ToolSchema::default()
        }
    }

    fn strict_schema() -> Value {
        json!({
            "type": "object",
            "properties": {"action": {"type": "string"}, "name": {"type": ["string", "null"]}},
            "required": ["action", "name"],
            "additionalProperties": false
        })
    }

    fn schema_request() -> CompletionRequest {
        CompletionRequest {
            response_format: Some(ResponseFormat::JsonSchema {
                name: "verdict".into(),
                schema: strict_schema(),
                strict: false,
            }),
            ..CompletionRequest::default()
        }
    }

    fn sent(facts: ModelFacts) -> Option<ResponseFormat> {
        let mut req = schema_request();
        facts.apply(&mut req);
        req.response_format
    }

    fn facts(output: Option<StructuredOutput>) -> ModelFacts {
        ModelFacts {
            structured_output: output,
            ..ModelFacts::NOT_REPORTED
        }
    }

    /// Spec CON-3: what is sent for each level of the second fact.
    #[test]
    fn the_level_of_structured_output_decides_what_a_schema_request_sends() {
        let schema = strict_schema();
        let with = |strict| {
            Some(ResponseFormat::JsonSchema {
                name: "verdict".into(),
                schema: schema.clone(),
                strict,
            })
        };
        assert_eq!(sent(facts(Some(StructuredOutput::Schema))), with(true));
        assert_eq!(
            sent(facts(Some(StructuredOutput::Json))),
            Some(ResponseFormat::JsonObject)
        );
        assert_eq!(sent(facts(Some(StructuredOutput::None))), None);
        assert_eq!(sent(facts(None)), with(false), "not reported is as before");
    }

    /// Spec FIL-5: a schema the strict subset cannot express is sent at the
    /// level `json`, and validated by the caller.
    #[test]
    fn a_schema_outside_the_strict_subset_is_sent_as_a_json_object() {
        let mut req = CompletionRequest {
            response_format: Some(ResponseFormat::JsonSchema {
                name: "fill".into(),
                schema: json!({"type": "object", "properties": {"a": {"type": "string"}}}),
                strict: false,
            }),
            ..CompletionRequest::default()
        };
        facts(Some(StructuredOutput::Schema)).apply(&mut req);
        assert_eq!(req.response_format, Some(ResponseFormat::JsonObject));
    }

    #[test]
    fn a_json_object_request_is_left_alone_unless_the_server_has_no_format_at_all() {
        let mut req = CompletionRequest {
            response_format: Some(ResponseFormat::JsonObject),
            ..CompletionRequest::default()
        };
        facts(Some(StructuredOutput::Schema)).apply(&mut req);
        assert_eq!(req.response_format, Some(ResponseFormat::JsonObject));
        facts(Some(StructuredOutput::None)).apply(&mut req);
        assert_eq!(req.response_format, None);
    }

    /// Spec CON-2a, CON-2b: `strict` goes to a tool only for a model whose
    /// fact is yes and a tool whose schema is in the subset; not reported and
    /// no both send the tool without it.
    #[test]
    fn a_tool_is_strict_only_where_the_fact_says_yes_and_its_schema_fits() {
        for (fact, want) in [(Some(true), true), (Some(false), false), (None, false)] {
            let mut req = CompletionRequest {
                tools: vec![tool(strict_schema(), true), tool(strict_schema(), false)],
                ..CompletionRequest::default()
            };
            ModelFacts {
                strict_tools: fact,
                ..ModelFacts::NOT_REPORTED
            }
            .apply(&mut req);
            assert_eq!(req.tools[0].strict, want, "{fact:?}");
            assert!(!req.tools[1].strict, "a tool that did not ask stays plain");
        }
        let loose = json!({"type": "object", "properties": {"a": {"type": "string"}}});
        let mut req = CompletionRequest {
            tools: vec![tool(loose, true)],
            ..CompletionRequest::default()
        };
        ModelFacts {
            strict_tools: Some(true),
            ..ModelFacts::NOT_REPORTED
        }
        .apply(&mut req);
        assert!(
            !req.tools[0].strict,
            "a schema outside the subset is sent plain"
        );
    }

    /// Spec CON-5.
    #[test]
    fn the_strict_subset_requires_closed_objects_with_every_property_required() {
        assert!(is_strict_subset(&strict_schema()));
        assert!(!is_strict_subset(&json!({
            "type": "object",
            "properties": {"a": {"type": "string"}},
            "required": [],
            "additionalProperties": false
        })));
        assert!(!is_strict_subset(&json!({
            "type": "object",
            "properties": {"a": {"type": "string"}},
            "required": ["a"]
        })));
        // A nested object and an array's items are held to it too.
        assert!(!is_strict_subset(&json!({
            "type": "object",
            "properties": {"ops": {"type": "array", "items": {
                "type": "object", "properties": {"x": {"type": "string"}}, "required": ["x"]}}},
            "required": ["ops"],
            "additionalProperties": false
        })));
    }

    #[test]
    fn facts_stack_with_the_first_set_one_winning() {
        let configured = ModelFacts {
            strict_tools: Some(false),
            structured_output: None,
        };
        let stated = ModelFacts {
            strict_tools: Some(true),
            structured_output: Some(StructuredOutput::Schema),
        };
        assert_eq!(
            configured.or(stated),
            ModelFacts {
                strict_tools: Some(false),
                structured_output: Some(StructuredOutput::Schema)
            }
        );
    }

    #[test]
    fn a_configured_word_reads_into_a_level() {
        assert_eq!(
            StructuredOutput::from_word("Schema"),
            Some(StructuredOutput::Schema)
        );
        assert_eq!(
            StructuredOutput::from_word("none"),
            Some(StructuredOutput::None)
        );
        assert_eq!(StructuredOutput::from_word("maybe"), None);
    }
}
