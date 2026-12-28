// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents whose skills and habits a team
// shares and revokes in one knowledge layer, for its clients. If your team
// needs expertise in agent knowledge management then you can procure our
// services by sending an email to info@swedishembedded.com.

//! What sven publishes to the signed-in service's knowledge: a skill of
//! yours (`sven skills publish`) and an instinct an agent proposed (`sven
//! catalog inbox --share`, SL-SPEC-011 LRN-4), each an entity found again by
//! its identifier, so publishing again edits it (a new revision) and
//! revoking forgets it. Sharing with the organisation is a proposal its
//! administrators decide.

/// The identifier scheme of a skill published from sven.
pub(super) const SKILL_SCHEME: &str = "sven-skill";

/// Calls `tool` of the signed-in service: whether it refused, and its text.
async fn call_service(
    manager: &sven_mcp_client::McpManager,
    tool: &str,
    args: &serde_json::Value,
) -> anyhow::Result<(bool, String)> {
    let answer = manager
        .call_tool(sven_bootstrap::connectors::SERVER, tool, args)
        .await?;
    let text = answer
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n");
    let text = match answer.structured_content {
        Some(structured) if text.is_empty() => structured.to_string(),
        _ => text,
    };
    Ok((answer.is_error == Some(true), text))
}

/// The entity (`entity:<id>`) of `kind` published before with the
/// identifier `scheme` `value`, if there is one.
async fn entity_ref(
    manager: &sven_mcp_client::McpManager,
    kind: &str,
    scheme: &str,
    value: &str,
) -> anyhow::Result<Option<String>> {
    let search = serde_json::json!({"scheme": scheme, "value": value, "type": kind, "match": ["IDENTIFIER"], "limit": 1, "format": "json"});
    let (refused, text) = call_service(manager, "knowledge_search", &search).await?;
    anyhow::ensure!(
        !refused,
        "the service did not say whether {value} was published before: {text}"
    );
    Ok(serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|found| {
            data_of(&found)
                .pointer("/items/0/entity/ref")
                .and_then(|r| r.as_str())
                .map(str::to_owned)
        }))
}

/// The file blocks (`block:<id>` by path) of the entity `entity`.
async fn published_files(
    manager: &sven_mcp_client::McpManager,
    entity: &str,
) -> anyhow::Result<Vec<(String, String)>> {
    let (refused, text) = call_service(
        manager,
        "knowledge_get",
        &serde_json::json!({"ref": entity, "format": "json"}),
    )
    .await?;
    anyhow::ensure!(!refused, "the service did not give {entity}: {text}");
    let read: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| anyhow::anyhow!("the service's answer about {entity} does not read: {e}"))?;
    Ok(blocks_by_path(data_of(&read)))
}

/// What the service answered, inside its envelope (`data`) when it has one.
fn data_of(answer: &serde_json::Value) -> &serde_json::Value {
    answer.get("data").unwrap_or(answer)
}

/// The file blocks of an entity as `knowledge_get` describes it.
fn blocks_by_path(read: &serde_json::Value) -> Vec<(String, String)> {
    read.get("blocks")
        .and_then(|b| b.as_array())
        .into_iter()
        .flatten()
        .filter_map(|block| {
            let path = block.get("path")?.as_str()?;
            let id = block.get("ref")?.as_str()?;
            Some((path.to_owned(), id.to_owned()))
        })
        .collect()
}

/// The changes that make the published skill's files `files`: a file it has
/// is edited (the service leaves an unchanged one as it is), a new one added,
/// one no longer in the skill removed.
fn file_operations(
    files: &[(String, String)],
    published: &[(String, String)],
) -> Vec<serde_json::Value> {
    let mut operations = Vec::new();
    for (rel, text) in files {
        match published.iter().find(|(path, _)| path == rel) {
            Some((_, block)) => operations.push(serde_json::json!({"op": "edit_block", "block": block, "body": text})),
            None => operations.push(
                serde_json::json!({"op": "add_block", "entity": "$s", "kind": "file", "path": rel, "body": text}),
            ),
        }
    }
    for (path, block) in published {
        if !files.iter().any(|(rel, _)| rel == path) {
            operations.push(serde_json::json!({"op": "remove_block", "block": block}));
        }
    }
    operations
}

/// One entity to publish: its type, its identifier, its words and files,
/// the idempotency key of this revision and why it is written.
pub(super) struct Published<'a> {
    pub kind: &'a str,
    pub scheme: &'a str,
    pub value: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub files: &'a [(String, String)],
    pub key: &'a str,
    pub reason: &'a str,
}

/// Writes `entity` to the service's knowledge: created the first time,
/// edited after (each file of it a block, edited in place; the service
/// keeps an unchanged one as it is). The service's answer.
///
/// # Errors
///
/// The service refused a read or the change; the error carries its words.
pub(super) async fn publish_entity(
    manager: &sven_mcp_client::McpManager,
    entity: &Published<'_>,
) -> anyhow::Result<String> {
    let published = match entity_ref(manager, entity.kind, entity.scheme, entity.value).await? {
        Some(found) => published_files(manager, &found).await?,
        None => Vec::new(),
    };
    let mut operations = vec![serde_json::json!({
        "op": "upsert_entity",
        "handle": "$s",
        "type": entity.kind,
        "name": entity.name,
        "description": entity.description,
        "identifiers": [{"scheme": entity.scheme, "value": entity.value}],
    })];
    operations.extend(file_operations(entity.files, &published));
    let args = serde_json::json!({"idempotencyKey": entity.key, "reason": entity.reason, "operations": operations});
    let (refused, text) = call_service(manager, "knowledge_change", &args).await?;
    anyhow::ensure!(!refused, "{text}");
    Ok(text)
}

/// The identifier scheme of an instinct shared from sven.
pub(super) const INSTINCT_SCHEME: &str = "sven-instinct";
/// The type of a shared instinct in the service's knowledge.
const INSTINCT_TYPE: &str = "agent_instinct";

/// Shares the instinct `item` through the service (LRN-4): your own
/// knowledge, found again by its id, so sharing it again is its next
/// revision; with `organisation`, also proposed to your organisation, whose
/// administrators decide. It stays a candidate wherever it goes (LRN-2).
///
/// # Errors
///
/// The service refused the change or the proposal.
pub(super) async fn share_instinct(
    manager: &sven_mcp_client::McpManager,
    item: &sven_bootstrap::inbox::InboxItem,
    organisation: bool,
) -> anyhow::Result<String> {
    use sha2::{Digest, Sha256};
    let files = vec![("INSTINCT.md".to_owned(), item.text.clone())];
    let digest = format!(
        "{:x}",
        Sha256::digest(format!("{}\0{}", item.id, item.text))
    );
    let text = publish_entity(
        manager,
        &Published {
            kind: INSTINCT_TYPE,
            scheme: INSTINCT_SCHEME,
            value: &item.id,
            name: &item.label,
            description:
                "A habit an agent proposed: a candidate until verified evidence shows it helped.",
            files: &files,
            key: &format!("sven-instinct-{}", &digest[..32]),
            reason: &format!("shared from sven: the instinct {}", item.label),
        },
    )
    .await?;
    if !organisation {
        return Ok(text);
    }
    let entity = entity_ref(manager, INSTINCT_TYPE, INSTINCT_SCHEME, &item.id)
        .await?
        .ok_or_else(|| {
            anyhow::anyhow!("the service kept the instinct but does not find it again")
        })?;
    let propose = serde_json::json!({
        "idempotencyKey": format!("sven-instinct-share-{}", &digest[..32]),
        "action": "propose",
        "entities": [entity],
        "note": "An instinct an agent proposed; a candidate until verified evidence shows it helped.",
    });
    let (refused, answer) = call_service(manager, "knowledge_share", &propose).await?;
    anyhow::ensure!(
        !refused,
        "the instinct is yours now, but the organisation was not asked: {answer}"
    );
    Ok(answer)
}

/// Revokes the instinct `id` shared before (LRN-4): it is forgotten by the
/// service, so no search and no future run finds it. Whether there was one.
///
/// # Errors
///
/// The service refused the read or the erasure.
pub(super) async fn revoke_instinct(
    manager: &sven_mcp_client::McpManager,
    id: &str,
) -> anyhow::Result<bool> {
    let Some(entity) = entity_ref(manager, INSTINCT_TYPE, INSTINCT_SCHEME, id).await? else {
        return Ok(false);
    };
    let forget =
        serde_json::json!({"idempotencyKey": format!("sven-instinct-revoke-{id}"), "ref": entity});
    let (refused, text) = call_service(manager, "knowledge_forget", &forget).await?;
    anyhow::ensure!(!refused, "the service did not forget it: {text}");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A skill published before keeps its blocks: each of its files is
    /// edited, a new file added, a file no longer in it removed (the service
    /// refuses a second block of one path).
    #[test]
    fn a_republished_skill_edits_its_files() {
        let read = serde_json::json!({"data": {"kind": "entity", "blocks": [
            {"ref": "block:1", "kind": "file", "path": "SKILL.md", "body": "old"},
            {"ref": "block:2", "kind": "file", "path": "gone.md", "body": "x"},
            {"ref": "block:3", "kind": "paragraph", "path": null, "body": "a note"}
        ]}});
        let published = blocks_by_path(data_of(&read));
        assert_eq!(published.len(), 2, "only file blocks: {published:?}");
        let files = vec![
            ("SKILL.md".to_owned(), "new".to_owned()),
            ("extra.md".to_owned(), "more".to_owned()),
        ];
        let ops: Vec<String> = file_operations(&files, &published)
            .iter()
            .map(|op| {
                format!(
                    "{} {}",
                    op["op"].as_str().unwrap(),
                    op.get("block")
                        .or(op.get("path"))
                        .unwrap()
                        .as_str()
                        .unwrap()
                )
            })
            .collect();
        assert_eq!(
            ops,
            [
                "edit_block block:1",
                "add_block extra.md",
                "remove_block block:2"
            ]
        );
        assert!(
            file_operations(&files, &[])
                .iter()
                .all(|op| op["op"] == "add_block"),
            "a first publish adds every file"
        );
    }
}
