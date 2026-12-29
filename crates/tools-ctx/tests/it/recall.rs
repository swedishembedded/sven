// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that can quote exactly
// what they saw hours ago for its clients. If your team needs expertise in
// exact recall over long agent sessions then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Recall by id (SL-SPEC-002 CTX-3, CTX-4, CTX-5): content comes back as it
//! was kept, and what is not there is answered in words that say why.

use serde_json::json;
use sven_journal::{Body, Content, Journal, Writer, INLINE_LIMIT};
use sven_tool_api::tool::ToolCall;
use sven_tool_api::PathScope;
use sven_tools_ctx::JournalRecall;
use sven_vocab::{FileVersion, OutputCut};

fn call(args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: "r".into(),
        name: "context".into(),
        args,
    }
}

fn result(call_id: &str, output: &str, is_error: bool) -> Body {
    result_with(call_id, output, is_error, None, None)
}

fn result_with(
    call_id: &str,
    output: &str,
    is_error: bool,
    cut: Option<OutputCut>,
    file: Option<FileVersion>,
) -> Body {
    Body::ToolResult {
        call_id: call_id.into(),
        tool: "shell".into(),
        is_error,
        output: Content::text(output),
        shown: None,
        images: Vec::new(),
        artifacts: Vec::new(),
        cut,
        file,
        failure: None,
        entities: Vec::new(),
    }
}

#[test]
fn what_cannot_be_recalled_is_answered_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "c1", Writer::host("h")).unwrap();
    journal.record(result("a", "fine", false)).unwrap(); // 1
    let big = "q".repeat(INLINE_LIMIT + 1);
    let stored = journal.record(result("b", &big, false)).unwrap(); // 2
    journal
        .record(Body::ToolCall {
            call_id: "c".into(),
            tool: "shell".into(),
            arguments: Content::text("{}"),
        })
        .unwrap(); // 3
    journal
        .record(result_with(
            "d",
            "head ... tail",
            true,
            Some(OutputCut {
                total_bytes: 50_000,
                kept_bytes: 8_000,
                rest: "the session's output buffer b4 (it ends with the session)".into(),
            }),
            None,
        ))
        .unwrap(); // 4
    let Body::ToolResult {
        output: Content::Stored { digest, .. },
        ..
    } = &stored.body
    else {
        panic!("stored by digest")
    };
    std::fs::remove_file(dir.path().join("c1/payloads").join(digest)).unwrap();
    let recall = JournalRecall::new(journal.reader());
    let ask = |id: &str| recall.recall(&call(json!({"action": "recall", "id": id})), None);

    let missing = ask("c1#99");
    assert!(missing.is_error);
    assert!(
        missing.content.contains("never captured") && missing.content.contains("4 entries"),
        "{}",
        missing.content
    );
    let other = ask("c2#1");
    assert!(other.is_error && other.content.contains("not an entry of this conversation"));
    let unknown = ask("call-that-never-was");
    assert!(unknown.is_error && unknown.content.contains("never captured"));
    let unfinished = ask("c");
    assert!(
        unfinished.is_error && unfinished.content.contains("no result of it was recorded"),
        "{}",
        unfinished.content
    );
    let deleted = ask("c1#2");
    assert!(
        deleted.is_error && deleted.content.contains("deleted by retention"),
        "{}",
        deleted.content
    );
    let cut = ask("d");
    assert!(!cut.is_error, "{}", cut.content);
    assert!(
        cut.content.contains("CUT by the tool")
            && cut.content.contains("8000 of 50000 bytes")
            && cut.content.contains("output buffer b4"),
        "{}",
        cut.content
    );
    let fine = ask("a");
    assert!(!fine.is_error);
    assert!(
        fine.content.ends_with("--- output (4 bytes) ---\nfine"),
        "{}",
        fine.content
    );
}

/// A result that was lost on its way (an event stream that lagged) is waited
/// for once, within a bound, and not again by every later recall.
#[tokio::test(start_paused = true)]
async fn a_result_that_never_reaches_the_journal_is_waited_for_once() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();
    let recall = JournalRecall::new(journal.reader());
    journal.reader().due().expect("lost");

    let started = tokio::time::Instant::now();
    recall.settled().await;
    let waited = started.elapsed();
    assert!(waited > std::time::Duration::ZERO);
    recall.settled().await;
    assert_eq!(started.elapsed(), waited);
}

#[test]
fn a_recalled_file_read_says_whether_the_file_changed_since() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), "now").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "c1", Writer::host("h")).unwrap();
    let read = |sha256: &str| {
        let file = FileVersion {
            path: "a.txt".into(),
            sha256: sha256.into(),
            bytes: 4,
            modified_ms: None,
        };
        result_with("x", "L1:then", false, None, Some(file))
    };
    journal.record(read(&"0".repeat(64))).unwrap();
    journal
        .record(read(
            "ed5eb9a37e2d8231af3388319b941995f6dc8755c56043d0cc52b5fe405a87de",
        ))
        .unwrap();
    let recall =
        JournalRecall::new(journal.reader()).with_scope(PathScope::confined(root.path()).unwrap());
    let ask = |id: &str| recall.recall(&call(json!({"id": id})), None).content;

    let stale = ask("c1#1");
    assert!(
        stale.contains("STALE: the file has changed since") && stale.ends_with("L1:then"),
        "{stale}"
    );
    assert!(ask("c1#2").contains("The file is unchanged since."));
    std::fs::remove_file(root.path().join("a.txt")).unwrap();
    assert!(ask("c1#2").contains("STALE: the file no longer exists"));
}

#[test]
fn the_journal_is_listed_by_exact_filters_a_page_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "c1", Writer::host("h")).unwrap();
    for n in 1..=5 {
        journal
            .record(result(&format!("k{n}"), &format!("FAIL {n}"), true))
            .unwrap();
    }
    let recall = JournalRecall::new(journal.reader());
    let page = recall
        .list(&call(
            json!({"action": "journal", "errors": true, "limit": 2}),
        ))
        .content;
    assert_eq!(
        page,
        "5 entries match\n\
         c1#1 main tool_result shell call k1 failed 6 B: FAIL 1\n\
         c1#2 main tool_result shell call k2 failed 6 B: FAIL 2\n\
         ... 3 more: list them with after=2"
    );
    let next = recall
        .list(&call(json!({"errors": true, "after": 4})))
        .content;
    assert!(next.starts_with("1 entries match\nc1#5 "), "{next}");
}

/// A command whose whole output the journal keeps: one of up to 64 KB comes
/// back whole with how the command ended, a longer one in parts (see
/// `a_long_output_is_recalled_in_parts_to_its_end`), and one of a background
/// command under its own entry.
#[test]
fn a_commands_whole_output_is_recalled_within_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "c1", Writer::host("h")).unwrap();
    let shown = "row 1\n[... lines omitted ...]\n\n[output truncated]\nLines: 9\n\
                 Exit: 3 | Duration: 1.0s | Buffer: buf_0001\nUse task(...)";
    let kept = |id: &str, whole: String| {
        let mut body = result(id, &whole, true);
        let Body::ToolResult { shown: s, .. } = &mut body else {
            unreachable!()
        };
        *s = Some(Content::text(shown));
        body
    };
    let long = "row\n".repeat(10_000);
    let huge = "row\n".repeat(1_000_000);
    journal.record(kept("long", long.clone())).unwrap(); // 1
    journal.record(kept("huge", huge.clone())).unwrap(); // 2
    journal
        .record(result("job", "Started background job 1", false))
        .unwrap(); // 3
    journal
        .record(Body::CommandOutput {
            call_id: "job".into(),
            tool: "shell".into(),
            output: Content::text(huge),
            cut: Some(OutputCut {
                total_bytes: 9_000_000,
                kept_bytes: 4_000_000,
                rest: "not kept: the disk was low".into(),
            }),
        })
        .unwrap(); // 4
    let recall = JournalRecall::new(journal.reader());
    let ask = |id: &str| {
        let out = recall.recall(&call(json!({"action": "recall", "id": id})), None);
        assert!(!out.is_error, "{}", out.content);
        out.content
    };

    let whole = ask("long");
    assert!(whole.ends_with(&long));
    assert!(
        whole.contains("\nExit: 3 | Duration: 1.0s\n---"),
        "no buffer that is gone"
    );

    let first = ask("huge");
    assert!(
        first.contains("\nExit: 3 | Duration: 1.0s\n---"),
        "{}",
        &first[..300]
    );
    assert!(
        first.contains("--- output, bytes 0-65536 of 4000000 ---"),
        "{}",
        &first[..300]
    );

    assert!(ask("job").ends_with("What its command wrote is entry c1#4."));
    let written = ask("c1#4");
    assert!(
        written.contains("bytes 0-65536 of 4000000"),
        "{}",
        &written[..400]
    );
    assert!(
        written.contains("4000000 of 9000000 bytes are in the journal; the rest was not kept"),
        "{}",
        &written[..400]
    );

    let listed = recall.list(&call(json!({"action": "journal"}))).content;
    assert!(
        listed.contains("command_output shell call job cut 4000000 B: row"),
        "{listed}"
    );
}

/// The text and the offset of the next part of a recalled output, from what
/// recall answered: `--- output, bytes a-b of N ---`, the part, and the call
/// that gives the next one (absent in the last part).
fn part(answer: &str, id: &str) -> (u64, u64, u64, String, Option<u64>) {
    let (head, rest) = answer
        .split_once("--- output, bytes ")
        .unwrap_or_else(|| panic!("no part header in {}", &answer[..answer.len().min(300)]));
    let _ = head;
    let (range, rest) = rest.split_once(" ---\n").expect("a header line");
    let (span, total) = range.split_once(" of ").expect("of N");
    let (a, b) = span.split_once('-').expect("a-b");
    let call = format!("\n[call context(action=\"recall\", id=\"{id}\", offset=");
    let (text, next) = match rest.split_once(&call) {
        Some((text, tail)) => {
            let n: u64 = tail.split_once(')').unwrap().0.parse().unwrap();
            assert!(tail.contains(") for the next part]"), "{tail}");
            (text, Some(n))
        }
        None => (
            rest.strip_suffix("\n[end of the output]")
                .expect("an end mark"),
            None,
        ),
    };
    (
        a.parse().unwrap(),
        b.parse().unwrap(),
        total.parse().unwrap(),
        text.to_string(),
        next,
    )
}

/// An output longer than a part is read to its end, part by part, by the
/// call each part names; the parts together are the output, and no part
/// splits a character.
#[test]
fn a_long_output_is_recalled_in_parts_to_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "c1", Writer::host("h")).unwrap();
    // Two-byte characters, so that a cut at a round number would split one.
    let output: String = (0..300_000)
        .map(|n| if n % 7 == 0 { 'é' } else { 'a' })
        .collect();
    journal.record(result("big", &output, false)).unwrap(); // c1#1
    let recall = JournalRecall::new(journal.reader());
    let ask = |args: serde_json::Value| {
        let out = recall.recall(&call(args), None);
        assert!(!out.is_error, "{}", out.content);
        out.content
    };

    let mut joined = String::new();
    let mut offset = 0;
    let mut parts = 0;
    loop {
        let answer = ask(json!({"action": "recall", "id": "c1#1", "offset": offset}));
        let (start, end, total, text, next) = part(&answer, "c1#1");
        assert_eq!(start, offset, "a part starts where the last one ended");
        assert_eq!(total, output.len() as u64);
        assert_eq!(text.len() as u64, end - start);
        assert!(text.len() <= 65_536, "a part is about 64 KB");
        joined.push_str(&text);
        parts += 1;
        match next {
            Some(n) => offset = n,
            None => break,
        }
    }
    assert!(parts >= 3, "{parts}");
    assert_eq!(joined, output);

    // An offset inside a character starts at the next one.
    let inside = ask(json!({"action": "recall", "id": "c1#1", "offset": 1}));
    assert!(
        inside.contains("--- output, bytes 2-"),
        "{}",
        &inside[..200]
    );

    let past = recall.recall(
        &call(json!({"action": "recall", "id": "c1#1", "offset": 10_000_000})),
        None,
    );
    assert!(
        past.is_error
            && past.content.contains("past the end")
            && past.content.contains("of 342858"),
        "{}",
        past.content
    );
}
