// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Reads of the folder this host serves, for a server that shows a person its
//! files and changes ([`ControlCommand::ReadWorkspace`]).
//!
//! The request comes from across a trust boundary, so it can only read, only
//! inside the folder, and only so much: a path is relative and free of `..`,
//! what it resolves to (symlinks followed) must still be inside the folder,
//! and every answer is capped. File access runs off the async executor and
//! the diff is a bounded `git` child with a deadline.
//!
//! Swedish Embedded AB implements solutions for safe remote access to a
//! developer's working tree for its clients. If your team needs expertise in
//! secure remote tooling then you can procure our services by sending an
//! email to info@swedishembedded.com.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use sven_control::{ControlEvent, WorkspaceAnswer, WorkspaceEntry, WorkspaceRead};
use tokio::io::AsyncReadExt;

use super::upload::Upload;
use super::SessionContext;

/// Longest request id answered (and echoed).
const MAX_REQUEST_ID_CHARS: usize = 100;
const MAX_PATH_CHARS: usize = 1000;
/// Entries of one listing.
const MAX_ENTRIES: usize = 1000;
/// Bytes of one file read.
const MAX_FILE_BYTES: usize = 256 * 1024;
/// Bytes of one diff.
const MAX_DIFF_BYTES: usize = 512 * 1024;
const MAX_BASE_CHARS: usize = 200;
const MAX_REFUSAL_CHARS: usize = 300;
const GIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Answers `read` in the background and uploads the answer. Never waits: the
/// router calls this and must not stall on a slow disk or on uploads.
pub(super) fn spawn(context: &SessionContext, request_id: String, read: WorkspaceRead) {
    if request_id.chars().count() > MAX_REQUEST_ID_CHARS {
        // It cannot be echoed, so there is nobody to tell.
        tracing::warn!("a workspace read with an overlong request id is dropped");
        return;
    }
    let root = context.working_dir.clone();
    let uploads = context.uploads.clone();
    tokio::spawn(async move {
        let answer = answer(&root, &read).await;
        let event = ControlEvent::WorkspaceRead { request_id, answer };
        if uploads.try_send(Upload::Event(Box::new(event))).is_err() {
            tracing::warn!("the uploader is full or stopped; a workspace read answer is dropped");
        }
    });
}

/// What `read` finds under `root`.
pub(super) async fn answer(root: &Path, read: &WorkspaceRead) -> WorkspaceAnswer {
    match read {
        WorkspaceRead::List { path } => blocking(root, path, list).await,
        WorkspaceRead::File { path } => blocking(root, path, read_file).await,
        WorkspaceRead::Diff { base } => diff(root, base.as_deref().unwrap_or("HEAD")).await,
    }
}

fn refused(message: impl Into<String>) -> WorkspaceAnswer {
    WorkspaceAnswer::Refused {
        message: message.into(),
    }
}

async fn blocking(
    root: &Path,
    path: &str,
    read: fn(&Path, &str) -> Result<WorkspaceAnswer, String>,
) -> WorkspaceAnswer {
    let (root, path) = (root.to_path_buf(), path.to_string());
    match tokio::task::spawn_blocking(move || read(&root, &path)).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(message)) => refused(message),
        Err(_) => refused("the read failed"),
    }
}

/// `relative` inside `root`, symlinks resolved; the reason it is not.
fn resolve(root: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative.chars().count() > MAX_PATH_CHARS {
        return Err("the path is too long".into());
    }
    if relative.contains('\0') {
        return Err("the path holds a NUL byte".into());
    }
    if relative.starts_with('/') || relative.starts_with('\\') || relative.contains(':') {
        return Err("the path must be relative to the folder".into());
    }
    if relative.split(['/', '\\']).any(|part| part == "..") {
        return Err("the path must not contain '..'".into());
    }
    let root = root
        .canonicalize()
        .map_err(|e| format!("the folder cannot be read: {e}"))?;
    let resolved = root
        .join(relative)
        .canonicalize()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("no such path: {relative}"),
            _ => format!("the path cannot be read: {e}"),
        })?;
    if resolved.starts_with(&root) {
        Ok(resolved)
    } else {
        Err("the path is outside the folder".into())
    }
}

fn list(root: &Path, relative: &str) -> Result<WorkspaceAnswer, String> {
    let dir = resolve(root, relative)?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("not a readable directory: {e}"))? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        // Not followed: a symlink is a plain file here, whatever it points at.
        let Ok(meta) = entry.path().symlink_metadata() else {
            continue;
        };
        let dir = meta.is_dir();
        entries.push(WorkspaceEntry {
            name,
            dir,
            size: if dir || meta.is_symlink() {
                0
            } else {
                meta.len()
            },
        });
    }
    entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
    let truncated = entries.len() > MAX_ENTRIES;
    entries.truncate(MAX_ENTRIES);
    Ok(WorkspaceAnswer::Listing {
        path: relative.to_string(),
        entries,
        truncated,
    })
}

fn read_file(root: &Path, relative: &str) -> Result<WorkspaceAnswer, String> {
    let file = resolve(root, relative)?;
    let opened = std::fs::File::open(&file).map_err(|e| format!("cannot be read: {e}"))?;
    let meta = opened
        .metadata()
        .map_err(|e| format!("cannot be read: {e}"))?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    let mut bytes = Vec::new();
    opened
        .take(MAX_FILE_BYTES as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot be read: {e}"))?;
    let truncated = meta.len() > bytes.len() as u64;
    Ok(WorkspaceAnswer::File {
        path: relative.to_string(),
        size: meta.len(),
        text: text_of(bytes, truncated),
        truncated,
    })
}

/// The bytes as text; `None` for binary. A read cut short may end inside a
/// multi-byte character, which is dropped rather than called binary.
fn text_of(bytes: Vec<u8>, truncated: bool) -> Option<String> {
    if bytes.contains(&0) {
        return None;
    }
    match String::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(e) => {
            let cut_short = truncated && e.utf8_error().error_len().is_none();
            let valid = e.utf8_error().valid_up_to();
            cut_short.then(|| {
                let mut bytes = e.into_bytes();
                bytes.truncate(valid);
                String::from_utf8(bytes).expect("a valid prefix")
            })
        }
    }
}

/// Whether `base` can be handed to git as a revision: a plain name, never an
/// option.
fn valid_base(base: &str) -> bool {
    (1..=MAX_BASE_CHARS).contains(&base.len())
        && !base.starts_with('-')
        && base
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/~^@{}-".contains(c))
}

/// The working tree's changes against `base`. Files git does not track yet
/// are not in it.
async fn diff(root: &Path, base: &str) -> WorkspaceAnswer {
    if !valid_base(base) {
        return refused("the base is not a plain revision name");
    }
    let mut child = match tokio::process::Command::new("git")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "diff.external=",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            base,
            "--",
        ])
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return refused(format!("git cannot run: {e}")),
    };
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let run = async {
        let stderr = tokio::spawn(async move {
            let mut message = Vec::new();
            let _ = stderr.take(64 * 1024).read_to_end(&mut message).await;
            message
        });
        let mut out = Vec::new();
        let _ = stdout
            .take(MAX_DIFF_BYTES as u64 + 1)
            .read_to_end(&mut out)
            .await;
        let truncated = out.len() > MAX_DIFF_BYTES;
        if truncated {
            // git may block writing the rest; it is not needed.
            let _ = child.kill().await;
        }
        let status = child.wait().await;
        let message = stderr.await.unwrap_or_default();
        (out, truncated, status, message)
    };
    let Ok((mut out, truncated, status, message)) = tokio::time::timeout(GIT_TIMEOUT, run).await
    else {
        return refused("git took too long");
    };
    if !truncated && !status.map(|s| s.success()).unwrap_or(false) {
        let line = String::from_utf8_lossy(&message)
            .lines()
            .next()
            .unwrap_or("git failed")
            .trim()
            .chars()
            .take(MAX_REFUSAL_CHARS)
            .collect::<String>();
        return refused(line);
    }
    out.truncate(MAX_DIFF_BYTES);
    WorkspaceAnswer::Diff {
        base: base.to_string(),
        text: String::from_utf8_lossy(&out).into_owned(),
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(root: &Path, read: WorkspaceRead) -> WorkspaceAnswer {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(answer(root, &read))
    }

    fn list_of(root: &Path, path: &str) -> WorkspaceAnswer {
        read(root, WorkspaceRead::List { path: path.into() })
    }

    fn file_of(root: &Path, path: &str) -> WorkspaceAnswer {
        read(root, WorkspaceRead::File { path: path.into() })
    }

    fn refusal(answer: WorkspaceAnswer) -> String {
        match answer {
            WorkspaceAnswer::Refused { message } => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn git(root: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn a_listing_has_directories_first_then_names_and_hides_git() {
        let dir = tempfile::tempdir().unwrap();
        for d in ["zeta", "alpha", ".git"] {
            std::fs::create_dir(dir.path().join(d)).unwrap();
        }
        std::fs::write(dir.path().join("b.txt"), "xyz").unwrap();
        std::fs::write(dir.path().join("a.txt"), "").unwrap();
        let WorkspaceAnswer::Listing {
            path,
            entries,
            truncated,
        } = list_of(dir.path(), "")
        else {
            panic!("a listing")
        };
        let names: Vec<_> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.dir, e.size))
            .collect();
        assert_eq!(
            names,
            [
                ("alpha", true, 0),
                ("zeta", true, 0),
                ("a.txt", false, 0),
                ("b.txt", false, 3)
            ]
        );
        assert_eq!((path.as_str(), truncated), ("", false));
    }

    #[test]
    fn paths_that_leave_the_folder_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "s").unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
            std::os::unix::fs::symlink(outside.path().join("secret"), root.join("file")).unwrap();
            assert!(refusal(file_of(&root, "link/secret")).contains("outside the folder"));
            assert!(refusal(file_of(&root, "file")).contains("outside the folder"));
            assert!(refusal(list_of(&root, "link")).contains("outside the folder"));
            // A symlink is listed, not followed.
            let WorkspaceAnswer::Listing { entries, .. } = list_of(&root, "") else {
                panic!("a listing")
            };
            assert!(entries.iter().all(|e| !e.dir && e.size == 0));
        }
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "a\0b",
            &"a".repeat(1001),
        ] {
            assert!(!refusal(file_of(&root, bad)).is_empty(), "{bad:?}");
        }
        assert!(refusal(file_of(&root, "missing")).contains("no such path"));
    }

    #[test]
    fn a_file_is_text_unless_binary_and_is_cut_at_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.txt"), "héllo").unwrap();
        std::fs::write(dir.path().join("b.bin"), [1u8, 0, 2]).unwrap();
        std::fs::write(dir.path().join("big.txt"), "é".repeat(MAX_FILE_BYTES)).unwrap();
        assert_eq!(
            file_of(dir.path(), "t.txt"),
            WorkspaceAnswer::File {
                path: "t.txt".into(),
                size: 6,
                text: Some("héllo".into()),
                truncated: false
            }
        );
        assert!(matches!(
            file_of(dir.path(), "b.bin"),
            WorkspaceAnswer::File {
                text: None,
                size: 3,
                truncated: false,
                ..
            }
        ));
        // 256 KiB is an even byte count, so the cut falls between characters;
        // an odd cap would have split one. Either way the text stays text.
        let WorkspaceAnswer::File {
            size,
            text,
            truncated,
            ..
        } = file_of(dir.path(), "big.txt")
        else {
            panic!("a file")
        };
        assert_eq!(size, 2 * MAX_FILE_BYTES as u64);
        assert!(truncated);
        assert_eq!(text.unwrap().len(), MAX_FILE_BYTES);
        assert!(refusal(file_of(dir.path(), "")).contains("not a file"));
    }

    #[test]
    fn a_cut_multibyte_character_is_dropped_not_called_binary() {
        let mut bytes = b"ab".to_vec();
        bytes.push(0xC3); // first half of "é"
        assert_eq!(text_of(bytes.clone(), true).as_deref(), Some("ab"));
        assert_eq!(text_of(bytes, false), None);
        assert_eq!(text_of(vec![b'a', 0xFF, b'b'], true), None);
    }

    #[test]
    fn a_diff_shows_the_modified_line_and_bad_bases_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "first"]);
        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        let WorkspaceAnswer::Diff {
            base,
            text,
            truncated,
        } = read(root, WorkspaceRead::Diff { base: None })
        else {
            panic!("a diff")
        };
        assert_eq!(base, "HEAD");
        assert!(!truncated && text.contains("-one") && text.contains("+two"));
        for bad in ["--output=x", "a b", "a;b", "", &"a".repeat(201)] {
            let answer = read(
                root,
                WorkspaceRead::Diff {
                    base: Some(bad.into()),
                },
            );
            assert!(!refusal(answer).is_empty(), "{bad:?}");
        }
        let unknown = read(
            root,
            WorkspaceRead::Diff {
                base: Some("nosuchrev".into()),
            },
        );
        assert!(refusal(unknown).contains("nosuchrev"));
    }

    #[test]
    fn a_folder_that_is_no_git_repository_refuses_the_diff() {
        let dir = tempfile::tempdir().unwrap();
        // Keeps git from finding a repository above the temporary directory.
        let message = refusal(read(dir.path(), WorkspaceRead::Diff { base: None }));
        assert!(!message.is_empty() && message.chars().count() <= MAX_REFUSAL_CHARS);
    }
}
