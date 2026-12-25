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

use sven_control::{
    ControlEvent, WorkspaceAnswer, WorkspaceEntry, WorkspaceRead, MAX_UNTRACKED_LISTED,
};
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

/// Whether `path` names the git directory at any depth: its configuration
/// holds remote URLs with credentials, and the listing hides it too.
fn names_git_directory(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|part| part.eq_ignore_ascii_case(".git"))
    })
}

/// The canonical `root` and `relative` inside it, symlinks resolved; the
/// reason it is not.
fn resolve(root: &Path, relative: &str) -> Result<(PathBuf, PathBuf), String> {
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
    let hidden = "the .git directory is not readable";
    if relative
        .split(['/', '\\'])
        .any(|part| part.eq_ignore_ascii_case(".git"))
    {
        return Err(hidden.into());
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
    let Ok(inside) = resolved.strip_prefix(&root) else {
        return Err("the path is outside the folder".into());
    };
    // A symlink to .git is caught here, once resolved.
    if names_git_directory(inside) {
        return Err(hidden.into());
    }
    Ok((root, resolved))
}

fn list(root: &Path, relative: &str) -> Result<WorkspaceAnswer, String> {
    let (_, dir) = resolve(root, relative)?;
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

/// Opens regular file `path` for reading without ever waiting on it: a
/// FIFO would block `open` until a writer comes, and nobody may hold a
/// thread of this host that way.
fn open_regular(path: &Path) -> Result<std::fs::File, String> {
    const NOT_A_FILE: &str = "not a file";
    let cannot = |e: std::io::Error| format!("cannot be read: {e}");
    // Before opening: a device, socket or FIFO is never opened at all.
    if !std::fs::metadata(path).map_err(cannot)?.is_file() {
        return Err(NOT_A_FILE.into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        // The path may have become a FIFO since the check above.
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let opened = options.open(path).map_err(cannot)?;
    if !opened.metadata().map_err(cannot)?.is_file() {
        return Err(NOT_A_FILE.into());
    }
    Ok(opened)
}

/// Whether `opened`, which was meant to be `resolved` below the canonical
/// `root`, really is inside it. The path was checked before it was opened, so
/// a symlink swapped in between (by a session working in the folder) could
/// have sent the open elsewhere: this asks the open file itself.
fn opened_inside(opened: &std::fs::File, root: &Path, resolved: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let _ = resolved;
        // Where the kernel says this very descriptor points.
        std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))
            .is_ok_and(|actual| actual.starts_with(root))
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::os::unix::fs::MetadataExt;
        // Without /proc: the opened file must be what the path names right
        // now, and that must be inside. Narrower than the check above, not
        // closed.
        let (Ok(meta), Ok(now)) = (opened.metadata(), resolved.canonicalize()) else {
            return false;
        };
        now.starts_with(root)
            && std::fs::metadata(&now).is_ok_and(|n| (n.dev(), n.ino()) == (meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = (opened, root, resolved);
        true
    }
}

fn read_file(root: &Path, relative: &str) -> Result<WorkspaceAnswer, String> {
    let (root, file) = resolve(root, relative)?;
    let opened = open_regular(&file)?;
    if !opened_inside(&opened, &root, &file) {
        return Err("the path is outside the folder".into());
    }
    let meta = opened
        .metadata()
        .map_err(|e| format!("cannot be read: {e}"))?;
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

/// Where git reads `/dev/null` from: the empty device, whatever the platform.
const NULL_DEVICE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// First git release with `--attr-source`.
const ATTR_SOURCE_SINCE: (u32, u32) = (2, 40);

/// What one bounded `git` child produced.
struct GitRun {
    out: Vec<u8>,
    /// More than the cap was written and the child was killed.
    truncated: bool,
    success: bool,
    stderr: Vec<u8>,
}

impl GitRun {
    /// The first line git complained with.
    fn complaint(&self) -> String {
        String::from_utf8_lossy(&self.stderr)
            .lines()
            .next()
            .unwrap_or("git failed")
            .trim()
            .chars()
            .take(MAX_REFUSAL_CHARS)
            .collect()
    }
}

/// Runs `git args` in `root` with at most `max_out` bytes of output. The
/// repository's own configuration is not trusted: whoever can write the
/// folder (an agent session, a build script) can write `.git/config` and
/// `.gitattributes`, and this runs outside that session's sandbox. So no
/// file system monitor, external diff, hook or global attributes file runs,
/// and `leading` (top-level options such as `--attr-source`) goes first.
async fn run_git(
    root: &Path,
    leading: &[String],
    args: &[String],
    max_out: usize,
) -> Result<GitRun, String> {
    let mut child = tokio::process::Command::new("git")
        .args(leading)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "diff.external=",
            "-c",
            &format!("core.attributesFile={NULL_DEVICE}"),
            "-c",
            &format!("core.hooksPath={NULL_DEVICE}"),
        ])
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("git cannot run: {e}"))?;
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let stderr = tokio::spawn(async move {
        let mut message = Vec::new();
        let _ = stderr.take(64 * 1024).read_to_end(&mut message).await;
        message
    });
    let mut out = Vec::new();
    let _ = stdout.take(max_out as u64 + 1).read_to_end(&mut out).await;
    let truncated = out.len() > max_out;
    if truncated {
        // git may block writing the rest; it is not needed.
        let _ = child.kill().await;
    }
    let status = child.wait().await;
    out.truncate(max_out);
    Ok(GitRun {
        out,
        truncated,
        success: status.map(|s| s.success()).unwrap_or(false),
        stderr: stderr.await.unwrap_or_default(),
    })
}

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_string()).collect()
}

/// `-c` options that switch off every filter the repository configures
/// (`filter.<name>.clean`, `.smudge`, `.process`), or why they cannot be
/// listed. A filter is a shell command, so a diff must never run one.
async fn filter_overrides(root: &Path) -> Result<Vec<String>, String> {
    let list = run_git(
        root,
        &[],
        &words(&["config", "-z", "--name-only", "--get-regexp", "^filter\\."]),
        MAX_DIFF_BYTES,
    )
    .await?;
    // Exit status 1 is "no such key": no filters.
    if !list.success && !list.out.is_empty() || list.truncated {
        return Err("the repository's filters cannot be listed".into());
    }
    let mut names = std::collections::BTreeSet::new();
    for key in String::from_utf8_lossy(&list.out).split('\0') {
        // filter.<name>.<variable>, where the name may hold dots.
        let Some(name) = key
            .strip_prefix("filter.")
            .and_then(|rest| rest.rsplit_once('.'))
            .map(|(name, _variable)| name)
        else {
            continue;
        };
        names.insert(name.to_string());
    }
    let mut overrides = Vec::new();
    for name in names {
        for (variable, value) in [
            ("clean", ""),
            ("smudge", ""),
            ("process", ""),
            ("required", "false"),
        ] {
            overrides.push("-c".to_string());
            overrides.push(format!("filter.{name}.{variable}={value}"));
        }
    }
    Ok(overrides)
}

/// `(major, minor)` of `git --version`.
fn git_version(output: &str) -> Option<(u32, u32)> {
    let mut parts = output.split_whitespace().nth(2)?.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// `--attr-source=<empty tree>`, which stops git reading `.gitattributes` at
/// all, where this git has it. `None` on an older git: the filters are
/// neutralised anyway, this is the second layer.
async fn empty_attr_source(root: &Path) -> Option<String> {
    let version = run_git(root, &[], &words(&["--version"]), 1024)
        .await
        .ok()?;
    if git_version(&String::from_utf8_lossy(&version.out))? < ATTR_SOURCE_SINCE {
        return None;
    }
    // The empty tree's id depends on the repository's hash (SHA-1 or
    // SHA-256), so ask git: an empty stdin hashed as a tree.
    let id = run_git(
        root,
        &[],
        &words(&["hash-object", "-t", "tree", "--stdin"]),
        256,
    )
    .await
    .ok()?;
    let id = String::from_utf8_lossy(&id.out).trim().to_string();
    let valid = id.len() >= 40 && id.chars().all(|c| c.is_ascii_hexdigit());
    valid.then(|| format!("--attr-source={id}"))
}

/// The working tree's changes against `base`. Files git does not track yet
/// are not in it.
async fn diff(root: &Path, base: &str) -> WorkspaceAnswer {
    diff_with(root, base, true).await
}

/// [`diff`]; `ignore_attributes` is whether to use `--attr-source` where
/// git has it (off to check that the filter overrides stand alone).
async fn diff_with(root: &Path, base: &str, ignore_attributes: bool) -> WorkspaceAnswer {
    if !valid_base(base) {
        return refused("the base is not a plain revision name");
    }
    let run = async {
        let mut args = filter_overrides(root).await?;
        args.extend(words(&[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
        ]));
        args.extend([base.to_string(), "--".to_string()]);
        let leading: Vec<String> = if ignore_attributes {
            empty_attr_source(root).await.into_iter().collect()
        } else {
            Vec::new()
        };
        run_git(root, &leading, &args, MAX_DIFF_BYTES).await
    };
    let run = match tokio::time::timeout(GIT_TIMEOUT, run).await {
        Err(_) => return refused("git took too long"),
        Ok(Err(message)) => return refused(message),
        Ok(Ok(run)) => run,
    };
    if !run.truncated && !run.success {
        return refused(run.complaint());
    }
    WorkspaceAnswer::Diff {
        base: base.to_string(),
        text: String::from_utf8_lossy(&run.out).into_owned(),
        truncated: run.truncated,
        untracked: untracked(root).await,
    }
}

/// The new files the diff leaves out: untracked and not ignored, in git's
/// order, at most [`MAX_UNTRACKED_LISTED`]. Listing runs no filter or other
/// command of the repository's. None when git cannot list them in time.
async fn untracked(root: &Path) -> Vec<String> {
    let args = words(&["ls-files", "--others", "--exclude-standard", "-z"]);
    let listed = tokio::time::timeout(GIT_TIMEOUT, run_git(root, &[], &args, 256 * 1024)).await;
    let Ok(Ok(run)) = listed else {
        return Vec::new();
    };
    if !run.success && !run.truncated {
        return Vec::new();
    }
    let mut names: Vec<String> = run
        .out
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect();
    // A cut listing's last name may be cut too.
    if run.truncated {
        names.pop();
    }
    names.truncate(MAX_UNTRACKED_LISTED);
    names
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
    fn a_diff_lists_the_new_files_not_yet_committed_and_not_the_ignored_ones() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "first"]);
        std::fs::write(root.join("new.txt"), "hello\n").unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "\n").unwrap();
        std::fs::write(root.join("ignored.txt"), "secret\n").unwrap();
        let WorkspaceAnswer::Diff { untracked, .. } =
            read(root, WorkspaceRead::Diff { base: None })
        else {
            panic!("a diff")
        };
        assert_eq!(
            untracked,
            vec!["new.txt".to_string(), "src/lib.rs".to_string()]
        );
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
            ..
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

    /// A repository whose configuration runs `command` as filter `x`
    /// (`.gitattributes` applies it to every file), with `a.txt` committed
    /// as `one` and then modified to `two`. Returns the marker file the
    /// command creates when it runs.
    #[cfg(unix)]
    fn repo_with_filter(root: &Path, key: &str, command: &str) -> PathBuf {
        git(root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "first"]);
        std::fs::write(root.join(".gitattributes"), "* filter=x\n").unwrap();
        let marker = root.join("PWNED");
        git(
            root,
            &["config", key, &format!("{command} {}", marker.display())],
        );
        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        marker
    }

    #[cfg(unix)]
    fn diff_text(root: &Path) -> String {
        match read(root, WorkspaceRead::Diff { base: None }) {
            WorkspaceAnswer::Diff { text, .. } => text,
            other => panic!("a diff, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_diff_runs_no_clean_filter_the_repository_configures() {
        let dir = tempfile::tempdir().unwrap();
        let marker = repo_with_filter(dir.path(), "filter.x.clean", "touch");
        let text = diff_text(dir.path());
        assert!(!marker.exists(), "the clean filter ran");
        assert!(text.contains("-one") && text.contains("+two"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn a_diff_runs_no_long_running_process_filter() {
        let dir = tempfile::tempdir().unwrap();
        let marker = repo_with_filter(dir.path(), "filter.x.process", "touch");
        let text = diff_text(dir.path());
        assert!(!marker.exists(), "the process filter ran");
        assert!(text.contains("-one") && text.contains("+two"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn a_filter_is_neutralised_even_when_attributes_cannot_be_ignored() {
        // The listing, not the attribute source, must stop the filter: an
        // old git has no --attr-source and still reads .gitattributes.
        let dir = tempfile::tempdir().unwrap();
        let marker = repo_with_filter(dir.path(), "filter.x.clean", "touch");
        let refusal_or_diff = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(diff_with(dir.path(), "HEAD", false));
        assert!(matches!(refusal_or_diff, WorkspaceAnswer::Diff { .. }));
        assert!(!marker.exists(), "the clean filter ran");
    }

    #[test]
    fn the_git_directory_is_neither_listed_nor_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        git(
            root,
            &[
                "remote",
                "add",
                "origin",
                "https://user:token@example.com/r.git",
            ],
        );
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::create_dir(root.join("sub/.git")).unwrap();
        std::fs::write(root.join("sub/.git/config"), "[remote]").unwrap();
        for path in [
            ".git/config",
            "./.git/config",
            ".git",
            "sub/.git/config",
            ".GIT/config",
        ] {
            assert!(refusal(file_of(root, path)).contains(".git"), "{path}");
        }
        assert!(refusal(list_of(root, ".git")).contains(".git"));
        assert!(refusal(list_of(root, "sub/.git")).contains(".git"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(".git", root.join("g")).unwrap();
            assert!(refusal(file_of(root, "g/config")).contains(".git"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_waiting_for_a_writer() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        let path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // The bound only turns a hang into a failure.
        let answer = runtime.block_on(async {
            let read = WorkspaceRead::File {
                path: "pipe".into(),
            };
            tokio::time::timeout(Duration::from_secs(60), answer(dir.path(), &read)).await
        });
        // A blocked read would hold its thread forever: do not wait for it.
        runtime.shutdown_background();
        assert!(refusal(answer.expect("refused promptly")).contains("not a file"));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_opened_outside_the_folder_is_not_inside_it() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("in"), "i").unwrap();
        std::fs::write(outside.path().join("out"), "o").unwrap();
        let root = root.path().canonicalize().unwrap();
        let inside = std::fs::File::open(root.join("in")).unwrap();
        let elsewhere = std::fs::File::open(outside.path().join("out")).unwrap();
        assert!(opened_inside(&inside, &root, &root.join("in")));
        // What a symlink swapped in after the path was checked would open.
        assert!(!opened_inside(&elsewhere, &root, &root.join("in")));
    }
}
