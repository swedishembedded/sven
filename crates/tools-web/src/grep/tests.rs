// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec of the `grep` tool.

use serde_json::json;

use super::*;
use sven_tool_api::tool::{Tool, ToolCall};

fn call(args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: "g1".into(),
        name: "grep".into(),
        args,
    }
}

/// A search that finds nothing says what the searched directory holds, so
/// the model has something to try other than the same call again.
#[tokio::test]
async fn no_match_names_the_top_level_and_the_files_near_the_root() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("pkg")).unwrap();
    std::fs::write(dir.path().join("pkg/cache.py"), "def get(): pass\n").unwrap();
    let scope = PathScope::confined(dir.path()).unwrap();
    let out = GrepTool::new(scope)
        .execute(&call(json!({"pattern": "evicts the oldest", "path": "."})))
        .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(out.content.starts_with("(no matches)"), "{}", out.content);
    assert!(out.content.contains("pkg/cache.py"), "{}", out.content);
}

/// A pattern or path that looks like an option is searched for, never
/// obeyed: `rg --pre=<cmd>` runs a command, and the model supplies both.
#[tokio::test]
async fn a_pattern_or_path_shaped_like_an_option_is_not_an_option() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("flags.txt"), "use --version here\n").unwrap();
    let scope = PathScope::confined(dir.path()).unwrap();

    let out = GrepTool::new(scope.clone())
        .execute(&call(json!({"pattern": "--version", "path": "."})))
        .await;
    assert!(out.content.contains("flags.txt"), "{}", out.content);

    std::fs::create_dir(dir.path().join("--files")).unwrap();
    let out = GrepTool::new(scope)
        .execute(&call(json!({"pattern": "zzz", "path": "--files"})))
        .await;
    assert!(!out.content.contains("flags.txt"), "{}", out.content);
}

#[tokio::test]
async fn finds_pattern_in_file() {
    // An isolated fixture, not a live crate source file: grepping
    // tool.rs itself broke the moment ToolCall/ToolOutput moved to a
    // separate crate, which the pattern this test greps for had nothing
    // to do with -- it only ever needed *a* file with *some* matches.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.rs");
    std::fs::write(
        &path,
        "pub struct Alpha;\npub struct Beta;\nfn not_matched() {}\n",
    )
    .unwrap();
    let out = GrepTool::default()
        .execute(&call(json!({
            "pattern": "pub struct",
            "path": path.to_str().unwrap(),
        })))
        .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(out.content.contains("Alpha") && out.content.contains("Beta"));
}

#[tokio::test]
async fn no_match_returns_no_matches() {
    let dir = tempfile::tempdir().unwrap();
    let out = GrepTool::default()
        .execute(&call(json!({
            "pattern": "xyzzy_nonexistent_pattern_12345",
            "path": dir.path().to_str().unwrap()
        })))
        .await;
    assert!(!out.is_error);
    assert!(out.content.contains("no matches"));
}

#[tokio::test]
async fn missing_pattern_is_error() {
    let out = GrepTool::default().execute(&call(json!({}))).await;
    assert!(out.is_error);
    assert!(out.content.contains("missing required parameter 'pattern'"));
}

#[tokio::test]
async fn case_insensitive_search() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let path = dir.path().join("grep_test.txt");
    std::fs::write(&path, "Hello World\n").unwrap();

    let out = GrepTool::default()
        .execute(&call(json!({
            "pattern": "hello",
            "path": path,
            "case_sensitive": false
        })))
        .await;
    assert!(!out.is_error);
    assert!(out.content.contains("Hello"));
}

/// At most `limit` lines come back, and the rest are counted, so a broad
/// search costs the model a bounded answer.
#[tokio::test]
async fn limit_keeps_at_most_limit_lines_and_counts_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("many.txt"), "pub\n".repeat(10)).unwrap();
    let out = in_dir(&dir, json!({"pattern": "pub", "limit": 2})).await;
    assert!(!out.is_error, "{}", out.content);
    assert_eq!(
        out.content
            .lines()
            .filter(|l| l.starts_with("many.txt:"))
            .count(),
        2
    );
    assert!(
        out.content.contains("[8 more matches not shown") && out.content.contains("limit=10"),
        "{}",
        out.content
    );
}

#[tokio::test]
async fn a_path_that_does_not_exist_is_an_error_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let out = in_dir(&dir, json!({"pattern": "anything", "path": "no_such_dir"})).await;
    assert!(out.is_error, "{}", out.content);
    assert!(out.content.contains("no_such_dir"), "{}", out.content);
}

/// Runs the tool confined to `dir`, as an agent's project root confines it.
async fn in_dir(dir: &tempfile::TempDir, args: serde_json::Value) -> ToolOutput {
    GrepTool::new(PathScope::confined(dir.path()).unwrap())
        .execute(&call(args))
        .await
}

fn write(dir: &tempfile::TempDir, path: &str, contents: &[u8]) {
    let path = dir.path().join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// What the project's ignore files exclude, and hidden paths, are not
/// searched, whether or not the tree is a git checkout: a workspace holding a
/// VM image or a virtualenv it ignores is searched as its sources alone.
#[tokio::test]
async fn ignored_and_hidden_paths_are_not_searched() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir, ".gitignore", b"vm/\n*.log\n");
    write(&dir, ".ignore", b"scratch/\n");
    write(&dir, "src/lib.rs", b"needle\n");
    write(&dir, "vm/disk.raw", b"needle\n");
    write(&dir, "run.log", b"needle\n");
    write(&dir, "scratch/notes.txt", b"needle\n");
    write(&dir, ".venv/site.py", b"needle\n");
    let out = in_dir(
        &dir,
        json!({"pattern": "needle", "output_mode": "files_with_matches"}),
    )
    .await;
    assert_eq!(out.content.trim(), "src/lib.rs", "{}", out.content);

    // A path the agent names is searched all the same.
    for (path, file) in [
        ("vm", "vm/disk.raw"),
        ("run.log", "run.log"),
        (".venv", ".venv/site.py"),
    ] {
        let out = in_dir(
            &dir,
            json!({"pattern": "needle", "path": path, "output_mode": "files_with_matches"}),
        )
        .await;
        assert_eq!(out.content.trim(), file, "{path}: {}", out.content);
    }
}

/// A binary file is skipped at its first NUL byte instead of being read to
/// its end, and a search that found nothing says what it looked at.
#[tokio::test]
async fn a_binary_file_is_skipped_and_the_empty_result_says_what_was_searched() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir, "disk.img", b"\0\0\0needle\n");
    write(&dir, "a.txt", b"hay\n");
    write(&dir, "b.txt", b"hay\n");
    let out = in_dir(&dir, json!({"pattern": "needle"})).await;
    assert!(!out.is_error, "{}", out.content);
    assert!(out.content.starts_with("(no matches)"), "{}", out.content);
    assert!(out.content.contains("2 files searched"), "{}", out.content);
    assert!(
        out.content.contains("1 binary file skipped"),
        "{}",
        out.content
    );
}

/// Content lines are `path:line:column:text`, one per match, paths as the
/// agent names them; the other modes are one line per file.
#[tokio::test]
async fn each_mode_reports_in_its_format() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir, "src/a.rs", b"fn a() {}\nlet x = foo + foo;\n");
    write(&dir, "src/b.rs", b"foo\n");
    let content = in_dir(&dir, json!({"pattern": "foo"})).await;
    assert_eq!(
        content.content,
        "src/a.rs:2:9:let x = foo + foo;\nsrc/a.rs:2:15:let x = foo + foo;\nsrc/b.rs:1:1:foo"
    );
    let files = in_dir(
        &dir,
        json!({"pattern": "foo", "output_mode": "files_with_matches"}),
    )
    .await;
    assert_eq!(files.content, "src/a.rs\nsrc/b.rs");
    let count = in_dir(&dir, json!({"pattern": "foo", "output_mode": "count"})).await;
    assert_eq!(count.content, "src/a.rs:1\nsrc/b.rs:1");
    let context = in_dir(
        &dir,
        json!({"pattern": "foo", "path": "src/a.rs", "context_lines": 1}),
    )
    .await;
    assert_eq!(
        context.content,
        "src/a.rs-1-fn a() {}\nsrc/a.rs:2:9:let x = foo + foo;\nsrc/a.rs:2:15:let x = foo + foo;"
    );
}

#[tokio::test]
async fn include_and_whole_project_narrow_the_search() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir, "src/a.rs", b"foo\n");
    write(&dir, "src/a.py", b"foo\n");
    write(&dir, "target/debug/gen.rs", b"foo\n");
    let rust = in_dir(
        &dir,
        json!({"pattern": "foo", "include": "*.rs", "output_mode": "files_with_matches"}),
    )
    .await;
    assert_eq!(rust.content, "src/a.rs\ntarget/debug/gen.rs");
    let project = in_dir(
        &dir,
        json!({"pattern": "foo", "whole_project": true, "output_mode": "files_with_matches"}),
    )
    .await;
    assert_eq!(project.content, "src/a.py\nsrc/a.rs");
}

#[tokio::test]
async fn a_bad_pattern_or_output_mode_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = in_dir(&dir, json!({"pattern": "(unclosed"})).await;
    assert!(out.is_error, "{}", out.content);
    let out = in_dir(&dir, json!({"pattern": "x", "output_mode": "everything"})).await;
    assert!(out.is_error, "{}", out.content);
}

/// The executor ends a call by dropping it; the guard the call holds raises
/// the search's stop, and a stopped search reads nothing more.
#[test]
fn a_raised_stop_ends_the_search() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir, "a.txt", b"needle\n");
    let stop = search::Stop::default();
    drop(stop.on_drop());
    let query = search::Query {
        pattern: "needle".into(),
        case_sensitive: true,
        include: None,
        whole_project: false,
        mode: search::Mode::Content,
        context_lines: 0,
        limit: 10,
    };
    assert_eq!(
        search::search(Some(dir.path()), ".", &query, &stop),
        Err(search::Failed::Stopped)
    );
}
