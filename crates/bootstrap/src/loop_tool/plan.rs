// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that change the plan they follow
// without weakening its checks, for its clients. If your team needs
// expertise in safe, reviewable agent plans then you can procure our
// services by sending an email to info@swedishembedded.com.

//! The plan actions of the `loop` tool: `write`, `edit`, `fill`, `control`
//! and `save` (SL-SPEC-014 11.1, 11.3, 11.4). Every refusal names the
//! argument and what to do (CAP-1), and a call that does not compile
//! changes nothing: the host is asked only with a revision that compiled.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use sven_harness_spec::plan_author::{
    self, describe, edit_ops, judge, step_count, step_names, Judgement, Problem, Standing, Turn,
};
use sven_harness_spec::plan_template;
use sven_harness_spec::{edit::apply_edits, edit::EditOp, edit::EditRefusal, HarnessBundle};
use sven_vocab::loop_plan::{ChangedBy, ValueSource};

use super::{bundle_of, text, Change, ChangeKind, Control, Held, LoopLibrary, LoopTool, PreFill};

fn by_of(turn: Turn) -> ChangedBy {
    match turn {
        Turn::Person => ChangedBy::ModelInPersonTurn,
        Turn::Loop => ChangedBy::ModelInLoopTurn,
    }
}

fn plain(problems: &[Problem]) -> String {
    describe(problems)
}

/// What the plan says when no pane can be drawn.
pub(super) fn outline_text(held: &Held) -> String {
    format!(
        "Loop plan (no run view here): steps {}",
        step_names(&held.bundle).join(", ")
    )
}

pub(super) fn step_text(bundle: &HarnessBundle, step: &str) -> Result<String, String> {
    plan_author::step_definition(bundle, step).ok_or_else(|| {
        format!(
            "`step`: no step is named `{step}`; the steps are: {}",
            step_names(bundle).join(", ")
        )
    })
}

pub(super) async fn write(tool: &LoopTool, args: &Value, turn: Turn) -> Result<String, String> {
    let port = tool.port()?;
    if turn == Turn::Loop {
        return Err(
            "`write`: a turn that a loop prompt started changes the plan with `edit` only; \
            a new plan is for the person's turn"
                .into(),
        );
    }
    let (from, document) = (text(args, "from"), text(args, "document"));
    let (bundle, source) = match (from, document) {
        (Some(_), Some(_)) | (None, None) => {
            return Err("`from`/`document`: give exactly one: `from` names a saved loop or template, `document` is a new plan"
                .into())
        }
        (Some(name), None) => {
            let found = tool.lookup(&name)?;
            let bundle = bundle_of(&found)?;
            bundle
                .compile()
                .map_err(|e| format!("`from`: \"{}\" does not compile: {e}", found.name))?;
            (bundle, Some(found.name))
        }
        (None, Some(document)) => (
            plan_author::compose(&document).map_err(|p| plain(&p))?,
            None,
        ),
    };
    let compiled = bundle.compile().map_err(|e| e.to_string())?;
    let replace = args.get("replace").and_then(Value::as_bool) == Some(true);
    let held = port.held().await;
    if let Some(held) = &held {
        if held.run_active {
            return Err("`write`: a run of the plan has not ended; only a person ends it (pause or cancel), then write again".into());
        }
        if !replace {
            return Err("`replace`: the conversation has a plan already; pass `replace: true` to replace it, or change it with `edit`".into());
        }
    }
    let mut fills = Vec::new();
    for field in args
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let fill = sven_harness_runtime::fill_for_plan(&compiled.plan, field)
            .map_err(|why| format!("`fields`: {why}"))?;
        fills.push(PreFill {
            name: fill.name,
            value: fill.value,
            source: ValueSource::Model,
            found_at: None,
        });
    }
    let operations = vec![match &source {
        Some(name) => format!("write from {name}"),
        None => "write a document".to_string(),
    }];
    let steps = step_names(&bundle);
    port.accept(Change {
        kind: ChangeKind::Write { replace },
        bundle,
        base: held.map(|h| h.digest),
        by: by_of(turn),
        source,
        operations,
    })
    .await?;
    for fill in fills {
        port.fill(fill).await?;
    }
    let missing: Vec<&String> = compiled
        .plan
        .inputs
        .iter()
        .flatten()
        .map(|(n, _)| n)
        .collect();
    Ok(format!(
        "Wrote the plan: {} steps ({}), Ready. {}Start it with `control` do=start when the person says go.",
        steps.len(),
        steps.join(", "),
        if missing.is_empty() {
            String::new()
        } else {
            format!(
                "Inputs: {}; fill what you can find with `fill`. ",
                missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            )
        }
    ))
}

/// The edit `args` ask for on `held`, judged: the new bundle, the engine's
/// summary and the judgement.
fn prepare(
    held: &Held,
    args: &Value,
    turn: Turn,
) -> Result<(HarnessBundle, String, Judgement, Vec<String>), String> {
    let ops = args
        .get("ops")
        .and_then(Value::as_array)
        .filter(|o| !o.is_empty())
        .ok_or("`ops`: give at least one operation, for example {op: \"add\", step: \"lint\", with: \"task: ...\", after: \"build\"}")?;
    let edits = edit_ops(ops, &held.bundle).map_err(|p| plain(&p))?;
    let moved: BTreeSet<String> = edits
        .iter()
        .filter_map(|e| match e {
            EditOp::Move { task, .. } => Some(task.clone()),
            _ => None,
        })
        .collect();
    let edited =
        apply_edits(&held.bundle, &edits, Some(&held.digest)).map_err(|refusal| match refusal {
            EditRefusal::Stale { current } => format!(
                "`ops`: the plan changed since you read it (now {current}); read it and edit again"
            ),
            EditRefusal::Invalid { errors } => errors
                .iter()
                .map(|e| {
                    format!(
                        "- ops{}: {}{}",
                        e.op.map(|i| format!("[{i}]")).unwrap_or_default(),
                        if e.path.is_empty() {
                            String::new()
                        } else {
                            format!("{}: ", e.path)
                        },
                        e.message
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        })?;
    let after = HarnessBundle {
        document: edited.document,
        ..held.bundle.clone()
    };
    let mut protected = held.protected.clone();
    protected.extend(plan_author::check_holders(&held.bundle));
    let judgement = judge(
        &held.bundle,
        &after,
        &moved,
        &Standing {
            protected: &protected,
            started: &held.started,
            turn,
        },
    );
    let operations = edits.iter().map(describe_edit).collect();
    Ok((after, edited.text, judgement, operations))
}

fn describe_edit(edit: &EditOp) -> String {
    match edit {
        EditOp::Set { path, .. } => format!("change {path}"),
        EditOp::Remove { path } => format!("remove {path}"),
        EditOp::Insert { task, .. } => format!(
            "add step {}",
            task.get("name").and_then(Value::as_str).unwrap_or("?")
        ),
        EditOp::Move { task, .. } => format!("move step {task}"),
        EditOp::Rename { task, to } => format!("rename step {task} to {to}"),
    }
}

/// Whether the edit `args` ask for needs the person's approval (EDT-4),
/// judged on what the plan stands on now.
pub(super) fn edit_needs_approval(tool: &LoopTool, args: &Value) -> bool {
    let Some(held) = tool.port.as_ref().and_then(|p| p.peek()) else {
        return false;
    };
    matches!(prepare(&held, args, Turn::Person), Ok((_, _, j, _)) if !j.needs_approval.is_empty())
}

pub(super) async fn edit(tool: &LoopTool, args: &Value, turn: Turn) -> Result<String, String> {
    let port = tool.port()?;
    let held = port
        .held()
        .await
        .ok_or("`edit`: the conversation has no plan to edit; make one with `write`")?;
    let (after, summary, judgement, operations) = prepare(&held, args, turn)?;
    if !judgement.refused.is_empty() {
        return Err(plain(&judgement.refused));
    }
    if !judgement.needs_approval.is_empty() && !edit_needs_approval(tool, args) {
        return Err(format!(
            "`ops`: needs the person's approval ({}); the call was not put to them, so nothing changed. Call again",
            judgement.needs_approval.join(", ")
        ));
    }
    port.accept(Change {
        kind: ChangeKind::Edit,
        bundle: after.clone(),
        base: Some(held.digest),
        by: by_of(turn),
        source: held.source,
        operations,
    })
    .await?;
    Ok(format!(
        "{summary}. The plan has {} steps: {}.",
        step_count(&after),
        step_names(&after).join(", ")
    ))
}

pub(super) async fn fill(tool: &LoopTool, args: &Value) -> Result<String, String> {
    let port = tool.port()?;
    let name = text(args, "name").ok_or("`name`: give the field's name")?;
    let mut fill_args = json!({
        "name": name,
        "value": args.get("value").cloned().unwrap_or(Value::Null),
        "found_at": args.get("where").cloned().unwrap_or(Value::Null),
        "source": args.get("source").cloned().unwrap_or(Value::Null),
    });
    // Only while a turn of the run is in flight does the desk take a value;
    // outside one it would be kept for no turn's end and the answer "filled"
    // would be false.
    if let Some(desk) = tool.desk().filter(|d| d.in_turn()) {
        // A field that a started step reads cannot change (FLD-10), told here
        // so the model learns it in the call.
        if let Some(pane) = port.pane().await {
            if let Some(each) = pane
                .fields
                .iter()
                .find(|f| f.name == name)
                .and_then(|f| f.frozen_by.as_deref())
            {
                return Err(format!(
                    "`name`: `{name}` is frozen: the for-each `{each}` began and read it as its list once. \
                     To handle more items, add a step after the for-each, for example a second for-each over a new field"
                ));
            }
        }
        let first = desk.fill(&fill_args);
        if first.is_err() {
            if let Some(parsed) = json_text(&fill_args) {
                fill_args["value"] = parsed;
                return desk.fill(&fill_args);
            }
        }
        return first;
    }
    if port.drives() {
        return Err(
            "`fill`: a run drives this plan and no turn of it is open to take the value; \
             fill in the turn the loop prompts, or ask the person"
                .into(),
        );
    }
    let held = port
        .held()
        .await
        .ok_or("`fill`: the conversation has no plan; make one with `write`")?;
    let compiled = held.bundle.compile().map_err(|e| e.to_string())?;
    let fill = match sven_harness_runtime::fill_for_plan(&compiled.plan, &fill_args) {
        Ok(fill) => fill,
        Err(first) => {
            let parsed = json_text(&fill_args).ok_or(first)?;
            fill_args["value"] = parsed;
            sven_harness_runtime::fill_for_plan(&compiled.plan, &fill_args)?
        }
    };
    let name = fill.name.clone();
    port.fill(PreFill {
        name: fill.name,
        value: fill.value,
        source: fill.source,
        found_at: fill.found_at,
    })
    .await?;
    Ok(format!("ok: `{name}` is filled"))
}

/// The value of a fill whose text is JSON, for a field of type `json`.
fn json_text(args: &Value) -> Option<Value> {
    let parsed: Value = serde_json::from_str(args.get("value")?.as_str()?).ok()?;
    (parsed.is_array() || parsed.is_object()).then_some(parsed)
}

pub(super) async fn control(tool: &LoopTool, args: &Value, turn: Turn) -> Result<String, String> {
    let port = tool.port()?;
    let action = text(args, "do").ok_or("`do`: say what to do: start, pause, resume or rerun")?;
    if turn == Turn::Loop && action != "pause" {
        return Err(format!(
            "`do`: `{action}` is the person's in a turn that a loop prompt started; only `pause` is yours"
        ));
    }
    let control = match action.as_str() {
        "start" => Control::Start,
        "pause" => Control::Pause,
        "resume" => Control::Resume,
        "rerun" => Control::Rerun {
            step: text(args, "step").ok_or("`step`: name the step to run again")?,
            item: text(args, "item"),
            with_stale: false,
        },
        other => {
            return Err(format!(
                "`do`: `{other}` is not one; use start, pause, resume or rerun"
            ))
        }
    };
    port.control(control).await
}

pub(super) async fn save(tool: &LoopTool, args: &Value, turn: Turn) -> Result<String, String> {
    let port = tool.port()?;
    if turn == Turn::Loop {
        return Err("`save`: only the person saves in a turn that a loop prompt started".into());
    }
    let held = port
        .held()
        .await
        .ok_or("`save`: the conversation has no plan to save")?;
    let library = tool
        .library
        .as_ref()
        .ok_or("`save`: this session has nowhere to keep a loop")?;
    let request = SaveRequest {
        name: text(args, "name"),
        as_new: args.get("as_new").and_then(Value::as_bool) == Some(true),
        template: args.get("template").and_then(Value::as_bool) == Some(true),
        keep_literals: args.get("keep_literals").and_then(Value::as_bool) == Some(true),
    };
    let fills = if request.template {
        port.fills().await?
    } else {
        BTreeMap::new()
    };
    let saved = save_plan(library.as_ref(), &held, &fills, &request).await?;
    // A plan saved as a loop is that loop from now on (SAV-1): "Update
    // <name>" is offered while it differs from it. A template is a new
    // loop that is not the plan.
    if !saved.template {
        port.saved(&saved.name).await?;
    }
    Ok(saved.kept)
}

/// What a save did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// The name it was saved under.
    pub name: String,
    /// Where it is kept, in words.
    pub kept: String,
    /// It was saved as a template.
    pub template: bool,
}

/// What a save asks (`save` of the tool, `save` of the wire).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveRequest {
    /// The name to save under; the plan's source or its own name when absent.
    pub name: Option<String>,
    /// Save as a new loop even though the plan came from a saved one.
    pub as_new: bool,
    /// Save as a template (SAV-7).
    pub template: bool,
    /// Keep literals that equal a filled value in a template.
    pub keep_literals: bool,
}

/// Saves the held plan through the library port: the one set of checks of
/// SAV-1, SAV-3 and SAV-7 for the model's `save` and a person's wire `save`.
/// `fills` are the values given to the plan's fields; a template checks
/// against them and carries none.
///
/// # Errors
///
/// Why nothing was saved.
pub async fn save_plan(
    library: &dyn LoopLibrary,
    held: &Held,
    fills: &BTreeMap<String, Value>,
    request: &SaveRequest,
) -> Result<Saved, String> {
    let name = match (&request.name, &held.source) {
        (Some(name), _) => name.clone(),
        (None, Some(source)) if !request.as_new => source.clone(),
        (None, _) => slug(&plan_name(&held.bundle)),
    };
    if !request.template {
        let kept = library.save(&name, &held.bundle).await?;
        return Ok(Saved {
            name,
            kept,
            template: false,
        });
    }
    // A template is a new loop: it never overwrites the one it came from
    // (SAV-8), carries no filled value and no conversation data (SAV-7).
    let name = match (&held.source, &request.name) {
        (Some(source), None) if *source == name => format!("{name}-template"),
        _ => name,
    };
    if held.source.as_deref() == Some(name.as_str()) {
        return Err(format!(
            "`name`: `{name}` is the loop this plan came from; a template is a new loop, give it another name"
        ));
    }
    let template = plan_template::template_of(&held.bundle, fills, request.keep_literals)
        .map_err(|p| format!("`template`: not saved as a template.\n{}", plain(&p)))?;
    let kept = library.save(&name, &template).await?;
    Ok(Saved {
        name,
        kept,
        template: true,
    })
}

fn plan_name(bundle: &HarnessBundle) -> String {
    serde_yaml::from_str::<serde_yaml::Value>(&bundle.document)
        .ok()
        .and_then(|v| v.get("name").and_then(|n| n.as_str().map(str::to_string)))
        .unwrap_or_else(|| "loop".into())
}

fn slug(name: &str) -> String {
    let slug: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "loop".into()
    } else {
        slug
    }
}
