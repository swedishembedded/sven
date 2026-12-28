// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent platforms that show what each
// computer can run and why, for its clients. If your team needs expertise in
// agent runtimes and their packaging then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The catalog commands of the command line.

use sven_catalog::{Entry, Facts, Generation, Kind, Readiness, ALL_EFFECTS, HOSTED_EFFECTS};
use sven_frontend::commands::catalog::{move_hint, resolve_session};

use crate::cli::CatalogTarget;

/// The generation of a session in this project for `target`, and what
/// discovery refused.
fn generation(target: CatalogTarget) -> (Generation, Vec<sven_workspace::Refused>) {
    let project_root = sven_workspace::find_project_root().ok();
    let found = sven_bootstrap::catalog::discover(project_root.as_deref(), false);
    resolved(found, target)
}

fn resolved(
    found: sven_workspace::Definitions,
    target: CatalogTarget,
) -> (Generation, Vec<sven_workspace::Refused>) {
    let facts = match target {
        CatalogTarget::Local => found.probe_facts(&ALL_EFFECTS),
        CatalogTarget::Hosted => Facts {
            effects: HOSTED_EFFECTS.map(String::from).into(),
            hosted: true,
            remote: true,
            signed_in: true,
            ..Facts::default()
        },
    };
    let generation = resolve_session(&found, Vec::new(), &facts, 1);
    (generation, found.refused)
}

fn state(entry: &Entry) -> String {
    match &entry.readiness {
        Readiness::Ready => "ready".to_string(),
        Readiness::NeedsInput => "needs input".to_string(),
        Readiness::Review => "review".to_string(),
        Readiness::Hidden => "hidden".to_string(),
        Readiness::Unavailable { reason, r#move } => match r#move {
            Some(mv) => format!("not here: {reason}. {}", move_hint(mv)),
            None => format!("not here: {reason}"),
        },
    }
}

fn print(entries: &[&Entry], json: bool) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(entries)?);
        return Ok(());
    }
    for e in entries {
        let name = if e.kind == Kind::Command {
            format!("/{}", e.qualified)
        } else {
            e.qualified.clone()
        };
        println!("{:<8} {:<40} {}", e.kind.as_str(), name, state(e));
        let description = e.description.lines().next().unwrap_or_default();
        if !description.is_empty() {
            println!("         {description}");
        }
    }
    Ok(())
}

fn parse_kind(kind: &str) -> anyhow::Result<Kind> {
    Ok(match kind {
        "command" => Kind::Command,
        "skill" => Kind::Skill,
        "agent" => Kind::Agent,
        "loop" => Kind::Loop,
        other => anyhow::bail!("unknown kind {other:?}: command, skill, agent or loop"),
    })
}

/// `sven commands list`: the commands that can run here.
pub(crate) fn commands_list(json: bool, target: CatalogTarget) -> anyhow::Result<()> {
    let (generation, _) = generation(target);
    let lines = sven_catalog::menu(&generation, "", &[]);
    let entries: Vec<&Entry> = lines
        .iter()
        .filter(|l| l.readiness.can_run())
        .filter_map(|l| generation.get(&l.id))
        .collect();
    print(&entries, json)
}

/// `sven skills list`: the skills agents can load here.
pub(crate) fn skills_list(json: bool, target: CatalogTarget) -> anyhow::Result<()> {
    let (generation, _) = generation(target);
    let entries: Vec<&Entry> = generation
        .of_kind(Kind::Skill)
        .filter(|e| e.readiness.can_run())
        .collect();
    print(&entries, json)
}

/// `sven catalog list`: everything, with reasons.
pub(crate) fn catalog_list(
    json: bool,
    target: CatalogTarget,
    kind: Option<&str>,
) -> anyhow::Result<()> {
    let kind = kind.map(parse_kind).transpose()?;
    let (generation, _) = generation(target);
    let mut entries: Vec<&Entry> = generation
        .entries
        .iter()
        .filter(|e| !e.readiness.is_hidden())
        .filter(|e| kind.is_none_or(|k| e.kind == k))
        .collect();
    entries.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.qualified.cmp(&b.qualified)));
    print(&entries, json)
}

/// `sven catalog inspect <name>`.
pub(crate) fn catalog_inspect(name: &str, json: bool, target: CatalogTarget) -> anyhow::Result<()> {
    let (generation, _) = generation(target);
    let entry = [Kind::Command, Kind::Skill, Kind::Agent, Kind::Loop]
        .into_iter()
        .find_map(|k| generation.find(k, name))
        .ok_or_else(|| {
            anyhow::anyhow!("no command, skill, agent or loop is named {name:?} here")
        })?;
    if json {
        println!("{}", serde_json::to_string_pretty(entry)?);
        return Ok(());
    }
    println!("id:          {}", entry.id);
    println!("name:        {}", entry.qualified);
    println!("origin:      {}", entry.origin.as_str());
    println!("revision:    {}", entry.revision);
    println!("state:       {}", state(entry));
    println!("description: {}", entry.description.trim());
    if let Some(outcome) = &entry.outcome {
        println!("outcome:     {outcome}");
    }
    if !entry.needs.is_empty() {
        println!("needs:       {}", serde_json::to_string(&entry.needs)?);
    }
    if !entry.references.is_empty() {
        println!("refers to:   {}", serde_json::to_string(&entry.references)?);
    }
    for a in &entry.arguments {
        let required = if a.required { "required" } else { "optional" };
        println!("argument:    {} ({:?}, {required})", a.name, a.kind);
    }
    Ok(())
}

/// `sven catalog menu`: the command menu as the clients draw it.
pub(crate) fn catalog_menu(
    json: bool,
    target: CatalogTarget,
    builtin_only: bool,
) -> anyhow::Result<()> {
    let (generation, _) = if builtin_only {
        let found = sven_workspace::discover_definitions(&sven_workspace::Roots {
            builtin: Some(sven_bootstrap::catalog::builtin_content()),
            ..sven_workspace::Roots::default()
        });
        resolved(found, target)
    } else {
        generation(target)
    };
    let lines = sven_catalog::menu(&generation, "", &[]);
    if json {
        println!("{}", serde_json::to_string_pretty(&lines)?);
        return Ok(());
    }
    for line in &lines {
        let name = if line.bare {
            &line.path
        } else {
            &line.qualified
        };
        let shown = generation.get(&line.id).map(state).unwrap_or_default();
        println!("/{name:<38} [{}] {shown}", line.namespace);
    }
    Ok(())
}

/// `sven catalog doctor`.
pub(crate) fn catalog_doctor(json: bool, target: CatalogTarget) -> anyhow::Result<()> {
    let (generation, refused) = generation(target);
    let unavailable: Vec<&Entry> = generation
        .entries
        .iter()
        .filter(|e| matches!(e.readiness, Readiness::Unavailable { .. }))
        .collect();
    if json {
        let refused: Vec<_> = refused
            .iter()
            .map(|r| {
                serde_json::json!({
                    "kind": r.kind, "origin": r.origin.as_str(), "path": r.path, "reason": r.reason
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "generation": generation.number,
                "builtin_index": sven_content::index_digest(),
                "unavailable": unavailable,
                "refused": refused,
            }))?
        );
        return Ok(());
    }
    println!("Built-in index {}.", sven_content::index_digest());
    println!(
        "{} entries; {} cannot run here; {} definitions refused.",
        generation.entries.len(),
        unavailable.len(),
        refused.len()
    );
    print(&unavailable, false)?;
    for r in &refused {
        println!(
            "refused  {} {}:{}  {}",
            r.kind.as_str(),
            r.origin.as_str(),
            r.path,
            r.reason
        );
    }
    Ok(())
}

/// The most files a published skill may have, and the most characters of
/// one: what the service keeps in one block.
const MAX_PUBLISHED_FILES: usize = 64;
const MAX_PUBLISHED_CHARS: usize = 100_000;

/// A skill path a person names: plain parts only.
fn plain_path(path: &str) -> anyhow::Result<&str> {
    let path = path.trim().trim_matches('/');
    anyhow::ensure!(
        !path.is_empty()
            && path
                .split('/')
                .all(|p| !p.is_empty() && p != "." && p != ".."),
        "{path:?} is not a skill path"
    );
    Ok(path)
}

/// A connection to the signed-in service's MCP endpoint alone.
pub(super) async fn signed_in(
    mut config: sven_bootstrap::Config,
) -> anyhow::Result<std::sync::Arc<sven_mcp_client::McpManager>> {
    use sven_bootstrap::connectors::{add_signed_in, SERVER};
    add_signed_in(&mut config);
    let server = config
        .mcp_servers
        .get(SERVER)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("not signed in to a service: run `sven auth login`"))?;
    let (events, _) = tokio::sync::mpsc::channel(16);
    let manager =
        sven_mcp_client::McpManager::new([(SERVER.to_string(), server)].into(), events, false);
    manager.connect(SERVER).await?;
    Ok(manager)
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// `sven skills pull <path>`.
pub(crate) async fn skills_pull(
    config: sven_bootstrap::Config,
    path: &str,
    force: bool,
) -> anyhow::Result<()> {
    let path = plain_path(path)?;
    let manager = signed_in(config).await?;
    let cache = sven_bootstrap::connectors::served_skills_dir().ok_or_else(|| {
        anyhow::anyhow!("there is no data directory to read the served skills into")
    })?;
    manager
        .sync_served_skills(sven_bootstrap::connectors::SERVER, &cache)
        .await?;
    let source = cache.join(path);
    anyhow::ensure!(
        source.join("SKILL.md").is_file(),
        "the service serves no skill {path:?}; `sven catalog list --kind skill` lists what you have"
    );
    let home = sven_workspace::home_for_discovery()
        .ok_or_else(|| anyhow::anyhow!("there is no home directory to put the skill in"))?;
    let dest = home.join(".agents").join("skills").join(path);
    anyhow::ensure!(
        force || !dest.exists(),
        "{} exists; pass --force to replace it",
        dest.display()
    );
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    copy_dir(&source, &dest)?;
    println!(
        "Pulled {path} to {}. Your copy wins on this computer; `sven skills publish {path}` makes it win everywhere you are signed in.",
        dest.display()
    );
    Ok(())
}

/// `sven skills publish <path>`: the files of the person's skill as their
/// own `agent_skill` on the signed-in service, found again by the same path
/// when it is published again.
pub(crate) async fn skills_publish(
    config: sven_bootstrap::Config,
    path: &str,
) -> anyhow::Result<()> {
    use sha2::{Digest, Sha256};
    let path = plain_path(path)?;
    let project_root = sven_workspace::find_project_root().ok();
    let found = sven_bootstrap::catalog::discover(project_root.as_deref(), false);
    let skill = found
        .skills
        .iter()
        .find(|s| {
            s.command == path
                && matches!(
                    s.origin,
                    sven_workspace::SkillOrigin::Home | sven_workspace::SkillOrigin::Project
                )
        })
        .ok_or_else(|| anyhow::anyhow!("no skill {path:?} in your home or project skills"))?;
    let mut files: Vec<(String, String)> = Vec::new();
    for entry in walk(&skill.skill_dir)? {
        let rel = entry
            .strip_prefix(&skill.skill_dir)?
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let text = std::fs::read_to_string(&entry)
            .map_err(|e| anyhow::anyhow!("{rel} cannot be read as text: {e}"))?;
        anyhow::ensure!(
            text.chars().count() <= MAX_PUBLISHED_CHARS,
            "{rel} has more than {MAX_PUBLISHED_CHARS} characters"
        );
        files.push((rel, text));
    }
    anyhow::ensure!(
        files.len() <= MAX_PUBLISHED_FILES,
        "the skill has more than {MAX_PUBLISHED_FILES} files"
    );
    files.sort();
    let mut hash = Sha256::new();
    for (rel, text) in &files {
        hash.update(rel.as_bytes());
        hash.update([0]);
        hash.update(text.as_bytes());
    }
    let digest = format!("{:x}", hash.finalize());
    let manager = signed_in(config).await?;
    let text = super::published::publish_entity(
        &manager,
        &super::published::Published {
            kind: "agent_skill",
            scheme: super::published::SKILL_SCHEME,
            value: path,
            name: &skill.name,
            description: &skill.description,
            files: &files,
            key: &format!("sven-skill-{}", &digest[..32]),
            reason: &format!("published from sven: the skill {path}"),
        },
    )
    .await
    .map_err(|e| anyhow::anyhow!("the service refused the skill: {e}"))?;
    println!(
        "Published {path} as your own skill: it reaches every place you are signed in.\n{text}"
    );
    Ok(())
}

/// Every file under `dir`, links not followed.
fn walk(dir: &std::path::Path) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            out.extend(walk(&entry.path())?);
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
    Ok(out)
}

/// What `sven catalog inbox` changes before it lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InboxChange {
    Reject(String),
    Share { id: String, organisation: bool },
    Revoke(String),
}

/// `sven catalog inbox`: `runtime` is given for a change that reaches the
/// signed-in service.
pub(crate) async fn catalog_inbox(
    json: bool,
    change: Option<InboxChange>,
    runtime: Option<sven_bootstrap::Config>,
) -> anyhow::Result<()> {
    let home = sven_workspace::home_for_discovery()
        .ok_or_else(|| anyhow::anyhow!("there is no home directory with a memory"))?;
    match change {
        Some(InboxChange::Reject(id)) => {
            sven_bootstrap::inbox::reject(&home, &id).await?;
            println!("Rejected instinct {id}: it is removed from your memory.");
            return Ok(());
        }
        Some(InboxChange::Share { id, organisation }) => {
            let item = sven_bootstrap::inbox::instincts(&home)
                .await?
                .into_iter()
                .find(|item| item.id == id)
                .ok_or_else(|| anyhow::anyhow!("no instinct {id} in your memory"))?;
            let manager = signed_in(
                runtime.ok_or_else(|| anyhow::anyhow!("sharing needs the configuration"))?,
            )
            .await?;
            super::published::share_instinct(&manager, &item, organisation).await?;
            if organisation {
                println!("Shared {:?}: it is in your knowledge, and your organisation's administrators are asked to take it.", item.label);
            } else {
                println!(
                    "Shared {:?}: it is in your knowledge wherever you are signed in.",
                    item.label
                );
            }
            return Ok(());
        }
        Some(InboxChange::Revoke(id)) => {
            let manager = signed_in(
                runtime.ok_or_else(|| anyhow::anyhow!("revoking needs the configuration"))?,
            )
            .await?;
            if super::published::revoke_instinct(&manager, &id).await? {
                println!("Revoked instinct {id}: the service forgot it.");
            } else {
                println!("Instinct {id} was not shared.");
            }
            return Ok(());
        }
        None => {}
    }
    let items = sven_bootstrap::inbox::instincts(&home).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&items)?);
    } else if items.is_empty() {
        println!("Nothing proposed. An agent proposes an instinct with the memory tool's propose_instinct.");
    } else {
        for item in &items {
            println!("{}  {}\n{}\n", item.id, item.label, item.text);
        }
    }
    Ok(())
}
