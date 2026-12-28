// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The model-free parts of keeping a conversation inside its window: the
//! emergency trim that is the last resort, the todo list every compaction
//! carries over.
//! The summary-based compaction is in `fork`.
use sven_model::{Message, Role};
use sven_vocab::{TodoItem, TodoStatus};

/// The todo list as the compaction re-injects it, or `None` when it is empty.
/// Ids, statuses and contents are copied as they are.
#[must_use]
pub fn todo_block(todos: &[TodoItem]) -> Option<String> {
    if todos.is_empty() {
        return None;
    }
    let lines: Vec<String> = todos
        .iter()
        .map(|t| {
            let status = match t.status {
                TodoStatus::Pending => "pending",
                TodoStatus::InProgress => "in_progress",
                TodoStatus::Completed => "completed",
                TodoStatus::Cancelled => "cancelled",
            };
            format!("- [{status}] {}: {}", t.id, t.content)
        })
        .collect();
    Some(format!(
        "## Todo list (kept verbatim across compaction)\n{}",
        lines.join("\n")
    ))
}

fn first_user_message(messages: &[Message]) -> Option<Message> {
    messages.iter().find(|m| m.role == Role::User).cloned()
}

/// Advance `start` (an index into `messages`, already at `len - keep`) past
/// any leading `ToolResult`/`ToolCall` messages so a preserved slice always
/// begins at a clean boundary - i.e. not inside a tool-call/tool-result
/// group. Sending a `ToolResult` without its preceding assistant `ToolCall`
/// (or vice versa) causes a 400 error from most provider APIs.
fn clean_boundary_start(messages: &[Message], keep_n: usize) -> usize {
    use sven_model::MessageContent;

    let keep = keep_n.min(messages.len());
    let mut start = messages.len().saturating_sub(keep);
    while start < messages.len() {
        match &messages[start].content {
            MessageContent::ToolResult { .. } | MessageContent::ToolCall { .. } => {
                start += 1;
            }
            _ => break,
        }
    }
    start
}

/// Emergency fallback compaction used when the session is too large to fit even
/// a compaction prompt within the context window.
///
/// Drops all but the last `keep_n` non-system messages and prepends a canned
/// notice followed by the first user message (the task), unless that message
/// is already in the preserved tail.  No model call is made - this is a purely
/// deterministic operation that always succeeds regardless of session size.
///
/// The preserved slice is adjusted forward until it starts at a clean message
/// boundary - i.e. not inside a tool-call/tool-result group.  This prevents
/// sending orphaned `ToolResult` messages to the API without a preceding
/// assistant `ToolCall`, which causes a 400 error.
pub fn emergency_compact(
    messages: &mut Vec<Message>,
    system_msg: Option<Message>,
    keep_n: usize,
    todos: &[TodoItem],
) -> usize {
    let before = messages.len();
    let non_system: Vec<Message> = messages
        .iter()
        .filter(|m| m.role != Role::System)
        .cloned()
        .collect();
    let start = clean_boundary_start(&non_system, keep_n);
    let preserved: Vec<Message> = non_system[start..].to_vec();
    let task = first_user_message(&non_system[..start]);
    let notice = Message::assistant(
        "[Context emergency-compacted: earlier history was dropped to prevent a \
         context-window overflow. The original task message is kept below. \
         Continue from the most recent messages and re-check any earlier \
         decision before relying on it.]",
    );
    let notice = match todo_block(todos) {
        Some(block) => Message::assistant(format!(
            "{}\n\n{block}",
            notice.as_text().unwrap_or_default()
        )),
        None => notice,
    };
    messages.clear();
    if let Some(sys) = system_msg {
        messages.push(sys);
    }
    messages.push(notice);
    messages.extend(task);
    messages.extend(preserved);
    before
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_model::{Message, Role};

    fn make_history() -> Vec<Message> {
        vec![
            Message::system("You are a helpful assistant."),
            Message::user("What is Rust?"),
            Message::assistant("Rust is a systems programming language."),
            Message::user("Show me an example."),
            Message::assistant("fn main() { println!(\"Hello\"); }"),
        ]
    }

    fn recorded_run() -> Vec<Message> {
        vec![
            Message::system("You are Sven."),
            Message::user("Fix the flaky retry test in crates/net."),
            Message::assistant("I will read the test first."),
            Message::assistant("Decision: wait on the backoff signal."),
            Message::user("Continue."),
            Message::assistant("Tests now pass; clippy still has to run."),
        ]
    }

    fn todos() -> Vec<sven_vocab::TodoItem> {
        use sven_vocab::{TodoItem, TodoStatus};
        vec![
            TodoItem {
                id: "1".into(),
                content: "Read the retry test".into(),
                status: TodoStatus::Completed,
            },
            TodoItem {
                id: "2".into(),
                content: "Replace the sleep with the backoff signal".into(),
                status: TodoStatus::InProgress,
            },
        ]
    }

    #[test]
    fn the_todo_list_survives_an_emergency_compaction_with_the_task() {
        let mut msgs = recorded_run();
        emergency_compact(&mut msgs, None, 2, &todos());
        let text: Vec<&str> = msgs.iter().filter_map(Message::as_text).collect();
        assert!(
            text.iter().any(|t| t.contains("Fix the flaky retry test")),
            "{text:?}"
        );
        assert!(
            text.iter()
                .any(|t| t.contains("[in_progress] 2: Replace the sleep with the backoff signal")),
            "{text:?}"
        );
    }

    #[test]
    fn emergency_compact_returns_original_count() {
        let mut msgs = make_history();
        let before = emergency_compact(&mut msgs, None, 2, &[]);
        assert_eq!(before, 5);
    }

    #[test]
    fn emergency_compact_keeps_at_most_keep_n_non_system_messages() {
        let mut msgs = make_history();
        // 4 non-system messages; keep 2
        emergency_compact(&mut msgs, None, 2, &[]);
        // notice + the kept task + 2 preserved = 4 non-system messages
        let non_sys: Vec<_> = msgs.iter().filter(|m| m.role != Role::System).collect();
        assert_eq!(
            non_sys.len(),
            4,
            "notice + task + 2 preserved messages expected"
        );
    }

    #[test]
    fn emergency_compact_preserves_most_recent_messages() {
        let mut msgs = vec![
            Message::user("old message"),
            Message::assistant("old reply"),
            Message::user("recent message"),
            Message::assistant("recent reply"),
        ];
        emergency_compact(&mut msgs, None, 2, &[]);
        let text: Vec<String> = msgs
            .iter()
            .filter_map(|m| m.as_text().map(|t| t.to_string()))
            .collect();
        assert!(
            text.iter().any(|t| t.contains("recent message")),
            "most recent user message must be preserved"
        );
        assert!(
            text.iter().any(|t| t.contains("recent reply")),
            "most recent assistant reply must be preserved"
        );
    }

    #[test]
    fn emergency_compact_keeps_the_task_that_fell_out_of_the_tail() {
        let mut msgs = vec![
            Message::user("the task"),
            Message::assistant("old reply"),
            Message::user("later message"),
            Message::assistant("later reply"),
        ];
        emergency_compact(&mut msgs, None, 2, &[]);
        let text: Vec<&str> = msgs.iter().filter_map(Message::as_text).collect();
        assert_eq!(text.iter().filter(|t| **t == "the task").count(), 1);
        let task = text.iter().position(|t| *t == "the task").unwrap();
        let tail = text.iter().position(|t| *t == "later message").unwrap();
        assert!(
            task < tail,
            "the task precedes the preserved tail: {text:?}"
        );
        assert!(
            !text.iter().any(|t| t.contains("re-provide")),
            "nobody can answer in a headless run: {text:?}"
        );
    }

    #[test]
    fn emergency_compact_does_not_repeat_a_task_inside_the_tail() {
        let mut msgs = vec![
            Message::assistant("old"),
            Message::user("the task"),
            Message::assistant("reply"),
        ];
        emergency_compact(&mut msgs, None, 2, &[]);
        let tasks = msgs
            .iter()
            .filter(|m| m.as_text() == Some("the task"))
            .count();
        assert_eq!(tasks, 1, "{msgs:?}");
    }

    #[test]
    fn emergency_compact_with_system_message_puts_sys_first() {
        let mut msgs = make_history();
        let sys = Message::system("system content");
        emergency_compact(&mut msgs, Some(sys), 2, &[]);
        assert_eq!(msgs[0].role, Role::System);
        assert_eq!(msgs[0].as_text(), Some("system content"));
    }

    #[test]
    fn emergency_compact_notice_contains_warning_text() {
        let mut msgs = make_history();
        emergency_compact(&mut msgs, None, 2, &[]);
        let notice_text = msgs[0].as_text().unwrap();
        assert!(
            notice_text.contains("emergency-compacted"),
            "notice must mention emergency compaction"
        );
    }
}
