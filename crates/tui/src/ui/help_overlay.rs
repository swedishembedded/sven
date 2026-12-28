// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Help overlay - the keys of the pane in focus and the global ones, shown
//! on F1: as large as the screen, in two columns when they fit, each
//! description wrapped under itself rather than cut, and a last line saying
//! how many keys are left out when the screen is too small for all of them.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Widget},
};

use super::centered_popup;
use crate::theme::{border_type, BAR_AGENT, BAR_TOOL, BG_ELEVATED, BORDER_FOCUS, TEXT, TEXT_DIM};
use crate::width_utils::{display_width, fit_to_width, truncate_to_width_exact};

/// The keys of the pane in focus and the global ones, from the key map;
/// every key is in the key reference.
pub struct HelpOverlay<'a> {
    pub ascii: bool,
    pub keymap: &'a crate::keymap::Keymap,
    /// The scope of the pane in focus.
    pub scope: crate::keymap::Scope,
}

/// The widest key column; a longer key is cut there.
const MAX_KEY_WIDTH: usize = 22;
/// A column narrower than this for its descriptions takes the whole width.
const MIN_DESC_WIDTH: usize = 28;

impl Widget for HelpOverlay<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        // As large as the screen allows: the descriptions wrap, never cut.
        let width = area.width.saturating_sub(4).max(20);
        let height = area.height.saturating_sub(2).max(4);
        let popup_area = centered_popup(area, width, height);

        Clear.render(popup_area, buf);

        let bt = border_type(self.ascii);
        let block = Block::default()
            .title(Span::styled(
                "  Keys here  (any key closes; every key: docs/reference/keys.md)  ",
                Style::default().fg(BAR_AGENT).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(bt)
            .border_style(Style::default().fg(BORDER_FOCUS))
            .style(Style::default().bg(BG_ELEVATED));

        let inner = block.inner(popup_area);
        block.render(popup_area, buf);

        if inner.width < 20 || inner.height < 4 {
            return;
        }

        let mut entries: Vec<Entry> = Vec::new();
        for scope in [self.scope, crate::keymap::Scope::Global] {
            entries.push(Entry::Heading(format!("── {} ──", scope.name())));
            entries.extend(
                self.keymap
                    .in_scope(scope)
                    .into_iter()
                    .map(|(key, desc)| Entry::Key { key, desc }),
            );
        }
        let key_width = entries
            .iter()
            .map(|e| match e {
                Entry::Key { key, .. } => display_width(key),
                Entry::Heading(_) => 0,
            })
            .max()
            .unwrap_or(0)
            .min(MAX_KEY_WIDTH);
        let columns = layout(
            &entries,
            key_width,
            inner.width as usize,
            inner.height as usize,
        );
        let count = columns.len().max(1) as u16;
        let column_width = inner.width / count;
        for (i, lines) in (0u16..).zip(columns) {
            let x = inner.x + column_width * i;
            // The last column takes what the division left over.
            let width = if i + 1 == count {
                inner.right() - x
            } else {
                column_width
            };
            Paragraph::new(lines)
                .style(Style::default().bg(BG_ELEVATED))
                .render(
                    Rect {
                        x,
                        y: inner.y,
                        width,
                        height: inner.height,
                    },
                    buf,
                );
        }
    }
}

/// One row of the overlay: a scope's heading or a key with what it does.
enum Entry {
    Heading(String),
    Key { key: String, desc: String },
}

/// The lines of each column: two columns when each leaves room for the
/// descriptions, else one. A description wraps under itself, never cut.
/// Lines that do not fit end in a line saying how many keys are left out and
/// where they all are.
fn layout(
    entries: &[Entry],
    key_width: usize,
    width: usize,
    height: usize,
) -> Vec<Vec<Line<'static>>> {
    let two = width / 2 >= key_width + 2 + MIN_DESC_WIDTH && height > 0;
    let column_width = if two { width / 2 } else { width };
    let desc_width = column_width.saturating_sub(key_width + 3).max(1);
    let blocks: Vec<Vec<Line<'static>>> = entries
        .iter()
        .map(|entry| entry_lines(entry, key_width, desc_width))
        .collect();
    let columns = if two { 2 } else { 1 };
    let mut out: Vec<Vec<Line<'static>>> = vec![Vec::new(); columns];
    let total: usize = blocks.iter().map(Vec::len).sum();
    let mut column = 0;
    for (i, block) in blocks.iter().enumerate() {
        // Balance: the first column takes about half of all lines.
        if two
            && column == 0
            && out[0].len() + block.len() > total.div_ceil(2)
            && !out[0].is_empty()
        {
            column = 1;
        }
        let room = height.saturating_sub(out[column].len());
        let last_column = column + 1 == columns;
        let left_after = blocks.len() - i - 1;
        // Keep a line for the note on what is left out.
        let needs_note = last_column && (left_after > 0 || block.len() > room);
        if block.len() > room.saturating_sub(usize::from(needs_note)) {
            if !last_column {
                column += 1;
                if block.len() <= height {
                    out[column].extend(block.iter().cloned());
                    continue;
                }
            }
            let left = entries[i..]
                .iter()
                .filter(|e| matches!(e, Entry::Key { .. }))
                .count();
            if left > 0 {
                let target = &mut out[column];
                target.truncate(height.saturating_sub(1));
                target.push(Line::from(Span::styled(
                    format!("… {left} more keys: docs/reference/keys.md"),
                    Style::default().fg(TEXT_DIM).add_modifier(Modifier::ITALIC),
                )));
            }
            break;
        }
        out[column].extend(block.iter().cloned());
    }
    out.retain(|lines| !lines.is_empty());
    out
}

fn entry_lines(entry: &Entry, key_width: usize, desc_width: usize) -> Vec<Line<'static>> {
    match entry {
        Entry::Heading(text) => vec![Line::from(Span::styled(
            text.clone(),
            Style::default().fg(TEXT_DIM).add_modifier(Modifier::ITALIC),
        ))],
        Entry::Key { key, desc } => {
            let key_str = truncate_to_width_exact(key, key_width);
            let key_padded = format!(" {} ", fit_to_width(&key_str, key_width));
            let indent = " ".repeat(display_width(&key_padded));
            wrap(desc, desc_width)
                .into_iter()
                .enumerate()
                .map(|(n, text)| {
                    let lead = if n == 0 {
                        Span::styled(
                            key_padded.clone(),
                            Style::default().fg(BAR_TOOL).add_modifier(Modifier::BOLD),
                        )
                    } else {
                        Span::raw(indent.clone())
                    };
                    Line::from(vec![lead, Span::styled(text, Style::default().fg(TEXT))])
                })
                .collect()
        }
    }
}

/// `text` in lines of at most `width` columns, broken between words; a word
/// longer than a line is broken where it reaches the edge.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let mut word = word.to_string();
        while display_width(&word) > width {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let mut head = truncate_to_width_exact(&word, width);
            if head.is_empty() {
                // A character wider than the line: it goes on one of its own.
                head = word.chars().next().map(String::from).unwrap_or_default();
            }
            word = word[head.len()..].to_string();
            lines.push(head);
        }
        let joined = if line.is_empty() {
            display_width(&word)
        } else {
            display_width(&line) + 1 + display_width(&word)
        };
        if joined > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{Keymap, Profile, Scope};

    fn drawn(width: u16, height: u16, scope: Scope) -> String {
        let keymap = Keymap::of(Profile::Vim);
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        HelpOverlay {
            ascii: true,
            keymap: &keymap,
            scope,
        }
        .render(area, &mut buf);
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Every key of the pane and every word of what it does is shown: a
    /// description wraps under itself, never cut at the column's edge.
    #[test]
    fn every_description_is_shown_whole_on_a_screen_that_holds_them() {
        let keymap = Keymap::of(Profile::Vim);
        let text = drawn(140, 50, Scope::Input);
        let words: Vec<&str> = text.split_whitespace().collect();
        for (key, desc) in keymap.in_scope(Scope::Input) {
            assert!(text.contains(key.as_str()), "the key {key} is shown");
            for word in desc.split_whitespace() {
                assert!(words.contains(&word), "{word:?} of {desc:?} is shown whole");
            }
        }
        assert!(!text.contains("more keys"), "nothing is left out");
    }

    /// A screen too small for all of them says how many keys are left out and
    /// where every key is, instead of dropping them without a word.
    #[test]
    fn a_small_screen_says_how_many_keys_it_leaves_out() {
        let text = drawn(60, 12, Scope::Input);
        assert!(text.contains("more keys: docs/reference/keys.md"), "{text}");
    }

    #[test]
    fn wrap_breaks_between_words_and_keeps_every_word() {
        assert_eq!(
            wrap("insert a newline at the cursor", 12),
            vec!["insert a", "newline at", "the cursor"]
        );
        assert_eq!(wrap("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap("界", 1), vec!["界"]);
        assert_eq!(wrap("", 5), vec![String::new()]);
    }
}
