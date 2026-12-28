// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that learn under their operator's
// control, for its clients. If your team needs expertise in self-improving
// agents with a human in the loop then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The memory tool's `propose_instinct` (SL-SPEC-011 LRN-1 to LRN-3): a habit
//! an agent learned, kept as a candidate until verified evidence shows it
//! helped.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sven_memory_api::{Origin, Provenance, SourceId, TrainingUse};
use sven_tool_api::tool::{ToolCall, ToolOutput};

use super::SemanticMemoryTool;

impl SemanticMemoryTool {
    /// Records a proposed habit (SL-SPEC-011 LRN-1): a candidate memory unit
    /// with the instinct tag, which the host makes active only on verified
    /// evidence that it helped (LRN-2).
    pub(super) async fn propose_instinct(&self, call: &ToolCall) -> ToolOutput {
        let Some(given) = call.args.get("instinct") else {
            return ToolOutput::err(&call.id, "propose_instinct requires 'instinct'");
        };
        let text = |key: &str| {
            given
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let list = |key: &str| -> Vec<String> {
            given
                .get(key)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let owner = Some(text("owner"))
            .filter(|o| !o.trim().is_empty())
            .unwrap_or_else(|| "the person of this session".to_string());
        let instinct = sven_memory_api::Instinct {
            trigger: text("trigger"),
            recommendation: text("recommendation"),
            exception: text("exception"),
            scope: text("scope"),
            sources: list("sources"),
            counterexamples: list("counterexamples"),
            owner,
            expires: Some(text("expires")).filter(|e| !e.trim().is_empty()),
        };
        if let Err(reason) = instinct.validate() {
            return ToolOutput::err(&call.id, reason);
        }
        // An instinct learned from nothing is not one: the agent's own words
        // never count as evidence (sven `.agents/roadmap/memory.md`).
        if instinct.sources.is_empty() {
            return ToolOutput::err(
                &call.id,
                "an instinct names the runs or records it was learned from",
            );
        }
        let id = SourceId::new(format!(
            "i-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..16]
        ));
        let provenance = Provenance {
            origin: Origin::Agent {
                run_id: self.run_id.clone(),
            },
            captured_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            training_use: TrainingUse::Unspecified,
        };
        let request = instinct.into_request(self.space.clone(), id.clone(), provenance);
        let texts: Vec<String> = request.units.iter().map(|u| u.text.clone()).collect();
        match self.store.ingest(&self.access, request).await {
            Ok(outcome) => {
                let _ = self.embed_units(outcome.units(), &texts).await;
                ToolOutput::ok(
                    &call.id,
                    format!("Proposed instinct {id}: a candidate until verified evidence shows it helped."),
                )
            }
            Err(e) => ToolOutput::err(&call.id, format!("propose_instinct failed: {e}")),
        }
    }
}
