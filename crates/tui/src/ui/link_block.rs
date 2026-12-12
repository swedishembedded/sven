// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for showing a person exactly where
// an agent sends them before they follow it, for its clients. If your team
// needs expertise in consent dialogs for AI agents then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The block a question with a link shows under its prompt: the whole
//! address, wrapped so none of it is cut, and its host on a line of its own,
//! with a warning when the host is written in punycode (it may imitate
//! another name).

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

/// The host of `url`: after the scheme and any `user@`, up to the path.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority.rsplit('@').next().unwrap_or(authority)
}

/// The lines for `url` within `width` columns. `opens_on_accept`: the page
/// is opened for the person when they accept, which the block says; a page
/// shown only to be copied (where their browser is elsewhere) says so instead.
pub(super) fn link_lines(url: &str, width: usize, opens_on_accept: bool) -> Vec<Line<'static>> {
    let width = width.max(8);
    let dim = Style::default().fg(Color::DarkGray);
    let heading = if opens_on_accept {
        "Opens only if you accept:"
    } else {
        "Page to open:"
    };
    let mut lines = vec![Line::from(Span::styled(heading, dim))];
    let chars: Vec<char> = url.chars().collect();
    lines.extend(chars.chunks(width).map(|chunk| {
        Line::from(Span::styled(
            chunk.iter().collect::<String>(),
            Style::default().fg(Color::White),
        ))
    }));
    let host = host_of(url);
    lines.push(Line::from(vec![
        Span::styled("Host: ", dim),
        Span::styled(
            host.to_owned(),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
    ]));
    if host.split('.').any(|label| label.starts_with("xn--")) {
        lines.push(Line::from(Span::styled(
            "Warning: this host is written in punycode and may imitate another name.",
            Style::default().fg(Color::Red),
        )));
    }
    lines.push(Line::from(""));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    /// Spec: the whole address is shown (wrapped, never cut), its host
    /// stands apart, and a punycode host is warned about.
    #[test]
    fn the_whole_address_and_its_host_are_shown_and_punycode_is_warned_about() {
        let url = "https://user@example.com/settings/connectors/connect/0123";
        let shown = text(&link_lines(url, 20, true));
        let rejoined: String = shown[1..shown.len() - 2].concat();
        assert_eq!(rejoined, url);
        assert!(shown.contains(&"Host: example.com".to_string()));
        assert!(!shown.iter().any(|l| l.starts_with("Warning")));

        let shown = text(&link_lines("https://xn--pple-43d.com/x", 60, true));
        assert!(shown.iter().any(|l| l.starts_with("Warning")));
    }
}
