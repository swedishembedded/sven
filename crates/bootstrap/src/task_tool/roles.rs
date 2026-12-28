// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that compose specialist roles for
// the task at hand, for its clients. If your team needs expertise in
// multi-agent delegation then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Roles the conversation agent defines in its session (SL-SPEC-011
//! SUB-2): a persona, a read-only limit, a model and skills, under a name
//! the agent can start again. A defined role never takes the name of a
//! discovered one, and its mode is bounded like any other child's.

use serde_json::Value;
use sven_workspace::{AgentInfo, SharedAgents, SkillOrigin};

/// The longest role name.
const MAX_NAME_CHARS: usize = 64;
/// The longest role instructions.
const MAX_INSTRUCTIONS_CHARS: usize = 16 * 1024;

/// Defines the role `definition` describes in `agents` and returns its
/// name. A role of the same name the agent defined earlier is replaced.
///
/// # Errors
///
/// The reason, when the definition is malformed or names a discovered role.
pub(super) fn define(agents: &SharedAgents, definition: &Value) -> Result<String, String> {
    let text = |key: &str| definition.get(key).and_then(Value::as_str).map(str::trim);
    let name = text("name").ok_or("define needs a 'name'")?.to_lowercase();
    if name.is_empty()
        || name.len() > MAX_NAME_CHARS
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || matches!(name.as_str(), "research" | "plan" | "agent")
    {
        return Err(format!(
            "'{name}' is not a role name: use letters, digits, '-' or '_', at most \
             {MAX_NAME_CHARS}, and not research, plan or agent"
        ));
    }
    let instructions = text("instructions").ok_or("define needs 'instructions'")?;
    if instructions.is_empty() || instructions.len() > MAX_INSTRUCTIONS_CHARS {
        return Err(format!(
            "the instructions must be 1 to {MAX_INSTRUCTIONS_CHARS} characters"
        ));
    }
    let current = agents.get();
    if current
        .iter()
        .any(|a| a.name == name && a.origin != SkillOrigin::Session)
    {
        return Err(format!(
            "a role named '{name}' exists already; start it by name, or choose another name"
        ));
    }
    let skills = definition
        .get("skills")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let role = AgentInfo {
        name: name.clone(),
        description: text("description")
            .filter(|d| !d.is_empty())
            .unwrap_or("A role the agent defined in this session")
            .to_string(),
        model: text("model").filter(|m| !m.is_empty()).map(str::to_string),
        readonly: definition
            .get("readonly")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        origin: SkillOrigin::Session,
        needs: sven_catalog::Needs::default(),
        skills,
        outcome: None,
        content: instructions.to_string(),
        agent_md_path: std::path::PathBuf::from(format!("session:{name}")),
        knowledge: Vec::new(),
        activation: None,
    };
    let mut next: Vec<AgentInfo> = current.iter().filter(|a| a.name != name).cloned().collect();
    next.push(role);
    agents.set(next);
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_defined_role_is_kept_by_name_and_never_shadows_a_discovered_one() {
        let agents = SharedAgents::new(Vec::new());
        let name = define(
            &agents,
            &json!({"name": "Auditor", "instructions": "Audit.", "readonly": true, "skills": ["review"]}),
        )
        .unwrap();
        assert_eq!(name, "auditor");
        let role = agents.get()[0].clone();
        assert!(role.readonly);
        assert_eq!(role.origin, SkillOrigin::Session);
        assert_eq!(role.skills, ["review"]);

        // Defined again: replaced, not repeated.
        define(
            &agents,
            &json!({"name": "auditor", "instructions": "Audit twice."}),
        )
        .unwrap();
        assert_eq!(agents.get().len(), 1);
        assert_eq!(agents.get()[0].content, "Audit twice.");

        let mut discovered = role.clone();
        discovered.name = "reviewer".into();
        discovered.origin = SkillOrigin::Builtin;
        agents.set(vec![discovered]);
        assert!(define(&agents, &json!({"name": "reviewer", "instructions": "x"})).is_err());
        assert!(define(&agents, &json!({"name": "agent", "instructions": "x"})).is_err());
        assert!(define(&agents, &json!({"name": "bad name", "instructions": "x"})).is_err());
    }
}
