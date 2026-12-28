// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Skills a server offers: resources whose URI is `skill://<path>`, each a
//! file of a skill directory (`skill://case-manager/SKILL.md`,
//! `skill://case-manager/references/intake.md`). sven writes them into a
//! directory of their own per server, which the session then reads as a
//! skills root of the lowest precedence: a skill the person has locally of
//! the same name wins. A path must be plain names, and the whole set is
//! bounded; what the server stopped offering is removed. A skill is taken
//! whole or not at all: one with a file that cannot be read, or that would
//! go past the bounds, is left out with a warning, and the others are kept.
//!
//! Swedish Embedded AB implements solutions for distributing agent skills
//! from a service to every agent of its users for its clients. If your team
//! needs expertise in MCP integrations then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use futures::StreamExt as _;
use rmcp::model::{ReadResourceRequestParams, ResourceContents};

use crate::connection::Connection;

/// The URI scheme of a served skill file.
pub const SKILL_SCHEME: &str = "skill://";
/// The most files a server's skills hold.
pub const MAX_FILES: usize = 512;
/// The most bytes a server's skills hold together.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
/// The most files read from the server at once.
const CONCURRENT_READS: usize = 8;

/// The relative path `uri` names, when it is a served skill file whose path
/// is plain names.
#[must_use]
pub fn skill_path(uri: &str) -> Option<&str> {
    let path = uri.strip_prefix(SKILL_SCHEME)?;
    let plain = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    (path.split('/').count() >= 2 && path.split('/').all(plain)).then_some(path)
}

/// A file of a skill: its relative path and its bytes.
type SkillFile = (String, Vec<u8>);

/// The directory of the skill that the file at `path` is part of.
fn skill_of(path: &str) -> &str {
    path.split('/').next().unwrap_or(path)
}

/// The files of the skills, taken whole in the server's order, that are at
/// most [`MAX_FILES`] together.
fn within_file_bound(offered: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut sizes: HashMap<String, usize> = HashMap::new();
    for (path, _) in &offered {
        *sizes.entry(skill_of(path).to_owned()).or_default() += 1;
    }
    let mut room = MAX_FILES;
    let mut taken: HashMap<String, bool> = HashMap::new();
    offered
        .into_iter()
        .filter(|(path, _)| {
            let name = skill_of(path);
            *taken.entry(name.to_owned()).or_insert_with(|| {
                let size = sizes.get(name).copied().unwrap_or_default();
                let fits = size <= room;
                if fits {
                    room -= size;
                } else {
                    tracing::warn!(skill = %name, "a served skill is left out: the server offers more than {MAX_FILES} skill files");
                }
                fits
            })
        })
        .collect()
}

/// The files of every skill that was read whole and fits in [`MAX_BYTES`]
/// with those before it, in the server's order.
fn whole_skills(reads: Vec<(String, Result<Vec<u8>>)>) -> Vec<SkillFile> {
    let mut order: Vec<String> = Vec::new();
    let mut skills: HashMap<String, Result<Vec<SkillFile>>> = HashMap::new();
    for (path, read) in reads {
        let name = skill_of(&path).to_owned();
        let skill = skills.entry(name.clone()).or_insert_with(|| {
            order.push(name);
            Ok(Vec::new())
        });
        match (skill.as_mut(), read) {
            (Ok(files), Ok(bytes)) => files.push((path, bytes)),
            (Ok(_), Err(error)) => *skill = Err(error),
            (Err(_), _) => {}
        }
    }
    let mut kept = Vec::new();
    let mut total = 0usize;
    for name in order {
        match skills.remove(&name) {
            Some(Ok(files)) => {
                let bytes: usize = files.iter().map(|(_, bytes)| bytes.len()).sum();
                if total + bytes > MAX_BYTES {
                    tracing::warn!(skill = %name, "a served skill is left out: the server's skills are larger than {MAX_BYTES} bytes together");
                    continue;
                }
                total += bytes;
                kept.extend(files);
            }
            Some(Err(error)) => {
                tracing::warn!(skill = %name, "a served skill is left out: {error:#}");
            }
            None => {}
        }
    }
    kept
}

/// The bytes of the file `uri`.
async fn read_file(connection: &Connection, uri: &str) -> Result<Vec<u8>> {
    let read = connection
        .read_resource(ReadResourceRequestParams::new(uri))
        .await
        .with_context(|| format!("reading {uri}"))?;
    for contents in read.contents {
        return match contents {
            ResourceContents::TextResourceContents { text, .. } => Ok(text.into_bytes()),
            ResourceContents::BlobResourceContents { blob, .. } => {
                base64::engine::general_purpose::STANDARD
                    .decode(blob.as_bytes())
                    .with_context(|| format!("{uri} is not base64"))
            }
            _ => continue,
        };
    }
    bail!("{uri} has no contents")
}

/// Writes every skill file the server behind `connection` offers into
/// `dest`, replacing what was there. Answers how many files it wrote.
pub async fn sync(connection: &Connection, dest: &Path) -> Result<usize> {
    let started = std::time::Instant::now();
    let offered: Vec<_> = connection
        .list_resources()
        .await?
        .into_iter()
        .filter_map(|resource| {
            let path = skill_path(&resource.uri)?.to_string();
            Some((path, resource.uri))
        })
        .collect();
    // Before anything is read: what is past the bound is not worth asking for.
    let offered = within_file_bound(offered);
    let listed = started.elapsed();
    // Together, a few at a time: a session waits for these before its first
    // turn, and a server with hundreds of files answers each in its own time.
    // `buffered` keeps the server's order, which decides what fits.
    let reads: Vec<(String, Result<Vec<u8>>)> =
        futures::stream::iter(offered.into_iter().map(|(path, uri)| async move {
            let read = read_file(connection, &uri).await;
            (path, read)
        }))
        .buffered(CONCURRENT_READS)
        .collect()
        .await;
    let read_in = started.elapsed() - listed;
    if !reads.is_empty() && reads.iter().all(|(_, read)| read.is_err()) {
        bail!("none of the skill files the server offers could be read");
    }
    let files = whole_skills(reads);
    // Written beside the old set and swapped in, so a session reading the
    // directory meanwhile sees one set or the other, never half of each.
    let staging = dest.with_extension("new");
    let _ = std::fs::remove_dir_all(&staging);
    for (path, bytes) in &files {
        let target = staging.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, bytes)?;
    }
    std::fs::create_dir_all(&staging)?;
    let _ = std::fs::remove_dir_all(dest);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&staging, dest)?;
    tracing::info!(
        files = files.len(),
        listed_ms = u64::try_from(listed.as_millis()).unwrap_or(u64::MAX),
        read_ms = u64::try_from(read_in.as_millis()).unwrap_or(u64::MAX),
        total_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "served skills synced"
    );
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_with_an_unreadable_file_or_past_the_bounds_does_not_cost_the_others() {
        let file = |path: &str, size: usize| (path.to_owned(), Ok(vec![b'x'; size]));
        let kept = whole_skills(vec![
            file("loops/SKILL.md", 10),
            file("broken/SKILL.md", 10),
            (
                "broken/references/a.md".to_owned(),
                Err(anyhow::anyhow!("gone")),
            ),
            file("huge/SKILL.md", MAX_BYTES),
            file("loops/references/b.md", 10),
            file("small/SKILL.md", 10),
        ]);
        let paths: Vec<&str> = kept.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(
            paths,
            ["loops/SKILL.md", "loops/references/b.md", "small/SKILL.md"]
        );
        let offer = |path: String| (path.clone(), format!("{SKILL_SCHEME}{path}"));
        let mut offered = vec![offer("loops/SKILL.md".into())];
        offered.extend((0..MAX_FILES).map(|n| offer(format!("many/{n}.md"))));
        offered.push(offer("small/SKILL.md".into()));
        let asked: Vec<String> = within_file_bound(offered)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        assert_eq!(asked, ["loops/SKILL.md", "small/SKILL.md"]);
    }

    #[test]
    fn a_skill_file_is_plain_names_under_a_skill() {
        assert_eq!(
            skill_path("skill://case-manager/SKILL.md"),
            Some("case-manager/SKILL.md")
        );
        assert_eq!(
            skill_path("skill://a/references/b.md"),
            Some("a/references/b.md")
        );
        for bad in [
            "skill://SKILL.md",
            "skill://../etc/passwd",
            "skill://a/../b",
            "skill:///abs/SKILL.md",
            "skill://a//b",
            "file:///a/SKILL.md",
            "skill://a b/SKILL.md",
        ] {
            assert_eq!(skill_path(bad), None, "{bad}");
        }
    }
}
