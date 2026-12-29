// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that can read back the plan they
// follow, in a bounded answer, for its clients. If your team needs expertise
// in agent context budgets then you can procure our services by sending an
// email to info@swedishembedded.com.

//! `read`: the conversation's loop as text, from the same pane the person
//! sees (CAP-2): at most [`MAX_ROWS`] steps, the steps around the current
//! one first, a count of the rest, and a count of items for a for-each.

use sven_interaction::pane::{FieldState, LoopPane, PaneRow, RowState};

/// The most steps one answer lists.
pub const MAX_ROWS: usize = 60;

fn state_word(state: RowState) -> &'static str {
    match state {
        RowState::Pending => "pending",
        RowState::WaitingForValues => "waiting for values",
        RowState::Running => "running",
        RowState::Checking => "checking",
        RowState::Repairing => "repairing",
        RowState::Blocked => "blocked",
        RowState::Completed => "completed",
        RowState::Failed => "failed",
        RowState::Skipped => "skipped",
    }
}

fn row_line(row: &PaneRow, indent: &str, out: &mut String) {
    out.push_str(&format!(
        "{indent}{}. {} [{}] {}{}{}",
        row.number,
        row.name,
        state_word(row.state),
        row.title,
        if row.attempt > 1 {
            format!(" (attempt {})", row.attempt)
        } else {
            String::new()
        },
        if row.stale { " (stale)" } else { "" },
    ));
    if row.protected {
        out.push_str(" (protected)");
    }
    out.push('\n');
    if let Some(verdict) = &row.verdict {
        out.push_str(&format!("{indent}   verdict: {}\n", verdict.text));
        if !verdict.needs.is_empty() {
            out.push_str(&format!("{indent}   needs: {}\n", verdict.needs));
        }
    }
    if let Some(counts) = &row.counts {
        out.push_str(&format!(
            "{indent}   items: {} in all, {} done, {} running, {} blocked, {} failed\n",
            counts.total, counts.done, counts.running, counts.blocked, counts.failed
        ));
        for item in row.items.iter().filter(|i| i.state == RowState::Running) {
            out.push_str(&format!("{indent}   current item: {}\n", item.id));
        }
    }
    for child in &row.body {
        row_line(child, &format!("{indent}   "), out);
    }
}

/// The rows to list: the window around `current` that fits `MAX_ROWS`.
fn window(rows: &[PaneRow], current: Option<usize>) -> (usize, usize) {
    if rows.len() <= MAX_ROWS {
        return (0, rows.len());
    }
    let at = current.map_or(0, |c| c.saturating_sub(1));
    let start = at.saturating_sub(MAX_ROWS / 2).min(rows.len() - MAX_ROWS);
    (start, start + MAX_ROWS)
}

/// The pane as the model reads it.
#[must_use]
pub fn render(pane: &LoopPane) -> String {
    let header = &pane.header;
    let mut out = format!(
        "Loop \"{}\": {:?}, {} steps{}\n",
        header.name,
        header.state,
        header.steps,
        header
            .current
            .map(|n| format!(", at step {n}"))
            .unwrap_or_default()
    );
    let (start, end) = window(&pane.rows, header.current);
    for row in &pane.rows[start..end] {
        row_line(row, "", &mut out);
    }
    let rest = pane.rows.len() - (end - start);
    if rest > 0 {
        out.push_str(&format!(
            "{rest} more steps not listed (steps {}..{} are shown); read(step) gives one in full\n",
            start + 1,
            end
        ));
    }
    if !pane.fields.is_empty() {
        out.push_str("Fields:\n");
    }
    for field in &pane.fields {
        match &field.state {
            FieldState::Filled { value, source, .. } => out.push_str(&format!(
                "- {} = {} ({:?}){}\n",
                field.name,
                value,
                source,
                if field.can_change { "" } else { " (frozen)" }
            )),
            FieldState::Waiting { who } => out.push_str(&format!(
                "- {}: no value yet ({who}); {}\n",
                field.name, field.description
            )),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_interaction::pane::{LoopState, PaneHeader};
    use sven_interaction::{Action, Availability};

    fn row(number: usize) -> PaneRow {
        PaneRow {
            number,
            name: format!("s{number}"),
            title: format!("Step {number}"),
            kind: sven_vocab::loop_plan::StepKind::Message,
            line: String::new(),
            prompt: String::new(),
            done: String::new(),
            state: RowState::Pending,
            attempt: 0,
            stale: false,
            protected: false,
            verdict: None,
            not_checked: false,
            checks: Vec::new(),
            attempts: Vec::new(),
            duration_ms: None,
            changed_by: None,
            changed_in: None,
            body: Vec::new(),
            items: Vec::new(),
            counts: None,
            actions: Vec::<Availability>::new(),
        }
    }

    #[test]
    fn a_long_plan_is_listed_around_the_current_step_with_a_count_of_the_rest() {
        let rows: Vec<_> = (1..=100).map(row).collect();
        let pane = LoopPane {
            header: PaneHeader {
                name: "big".into(),
                state: LoopState::Running,
                steps: 100,
                current: Some(50),
                caption: String::new(),
                main: sven_interaction::pane::Control {
                    action: Action::Pause,
                    label: "Pause".into(),
                    available: true,
                    reason: None,
                },
                building: false,
                loading: false,
                elapsed_ms: None,
            },
            revision: 1,
            by: None,
            source: None,
            differs_from_source: false,
            rows,
            fields: Vec::new(),
            menu: Vec::new(),
        };
        let text = render(&pane);
        assert!(text.contains("50. s50"), "{text}");
        assert!(!text.contains("100. s100"), "{text}");
        assert!(text.contains("40 more steps"), "{text}");
        assert_eq!(text.lines().filter(|l| l.contains("[pending]")).count(), 60);
    }
}
