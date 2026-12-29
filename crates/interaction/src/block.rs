// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that know the plan they are working
// through without carrying it in every request, for its clients. If your team
// needs expertise in agent context budgets then you can procure our services
// by sending an email to info@swedishembedded.com.

//! The loop block of a person's turn (SL-SPEC-014 AWR-2): at most
//! [`MAX_CHARS`] characters that tell the model what the conversation's loop
//! is and where it stands, made from the pane for that request. The host puts
//! it on the request only; it is never written into the history, so it does
//! not accumulate and a compaction or a restart cannot lose it.

use crate::pane::{FieldState, LoopPane, RowState};

/// The longest block.
pub const MAX_CHARS: usize = 1200;

fn cut(text: &str, limit: usize) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= limit {
        one
    } else {
        let mut short: String = one.chars().take(limit.saturating_sub(1)).collect();
        short.push('…');
        short
    }
}

/// The block for `pane`: the name, the state, "step n of m", the current
/// step's title and state, the reason when Blocked, the count of fields
/// without a value, and the line that says where the rest is.
#[must_use]
pub fn loop_block(pane: &LoopPane) -> String {
    let header = &pane.header;
    let mut block = format!(
        "[Loop \"{}\": {:?}, {} steps",
        cut(&header.name, 80),
        header.state,
        header.steps
    );
    let current = header
        .current
        .and_then(|n| pane.rows.iter().find(|r| r.number == n));
    if let Some(row) = current {
        block.push_str(&format!(
            ", step {} of {}: {} ({})",
            row.number,
            header.steps,
            cut(&row.title, 120),
            format!("{:?}", row.state).to_lowercase()
        ));
        if row.state == RowState::Blocked {
            if let Some(verdict) = &row.verdict {
                block.push_str(&format!("; blocked: {}", cut(&verdict.text, 300)));
            }
        }
    }
    let waiting = pane
        .fields
        .iter()
        .filter(|f| matches!(f.state, FieldState::Waiting { .. }))
        .count();
    if waiting > 0 {
        block.push_str(&format!("; {waiting} fields without a value"));
    }
    block.push_str(". `loop` with action read gives the rest.]");
    cut(&block, MAX_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::{Control, LoopState, PaneField, PaneHeader, PaneRow};
    use crate::snapshot::VerdictView;
    use crate::Action;
    use sven_vocab::loop_plan::{StepKind, ValueSource, VerdictStatus};

    fn row(number: usize, state: RowState) -> PaneRow {
        PaneRow {
            number,
            name: format!("s{number}"),
            title: format!("Step {number}"),
            kind: StepKind::Message,
            line: String::new(),
            prompt: String::new(),
            done: String::new(),
            state,
            attempt: 1,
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
            actions: Vec::new(),
        }
    }

    fn pane(state: LoopState, rows: Vec<PaneRow>, current: usize) -> LoopPane {
        LoopPane {
            header: PaneHeader {
                name: "refactor".into(),
                state,
                steps: rows.len(),
                current: Some(current),
                caption: String::new(),
                main: Control {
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
            fields: vec![
                PaneField {
                    name: "a".into(),
                    description: String::new(),
                    required: true,
                    state: FieldState::Waiting { who: "sven".into() },
                    can_change: true,
                    frozen_by: None,
                },
                PaneField {
                    name: "b".into(),
                    description: String::new(),
                    required: false,
                    state: FieldState::Filled {
                        value: "1".into(),
                        source: ValueSource::Model,
                        found_at: None,
                    },
                    can_change: true,
                    frozen_by: None,
                },
            ],
            menu: Vec::new(),
        }
    }

    #[test]
    fn the_block_says_where_the_loop_stands_and_where_to_read_more() {
        let block = loop_block(&pane(
            LoopState::Running,
            vec![row(1, RowState::Completed), row(2, RowState::Running)],
            2,
        ));
        for want in [
            "refactor",
            "Running",
            "step 2 of 2",
            "Step 2",
            "1 fields without a value",
            "read",
        ] {
            assert!(block.contains(want), "{want}: {block}");
        }
    }

    #[test]
    fn a_blocked_step_gives_its_reason_and_the_block_is_bounded() {
        let mut blocked = row(1, RowState::Blocked);
        blocked.verdict = Some(VerdictView {
            status: VerdictStatus::Blocked,
            text: "the repository is private ".repeat(200),
            needs: String::new(),
        });
        let block = loop_block(&pane(LoopState::Blocked, vec![blocked], 1));
        assert!(
            block.contains("blocked: the repository is private"),
            "{block}"
        );
        assert!(
            block.chars().count() <= MAX_CHARS,
            "{}",
            block.chars().count()
        );
    }
}
