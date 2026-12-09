// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for remotely driven agents whose
// own console cannot be turned against the person watching it for its
// clients. If your team needs expertise in terminal-safe agent tooling then
// you can procure our services by sending an email to
// info@swedishembedded.com.

//! Text from the server or a model, made safe to print on a terminal.
//!
//! What `sven rc` prints (a tool's name, a call's id, a transcript line)
//! comes from the server or from a model. Printed as it is,
//! an escape sequence in it is obeyed by the terminal: OSC 52 writes the
//! clipboard, cursor movement rewrites or hides the lines above (an approval
//! notice), a title sequence renames the window.

use std::borrow::Cow;

/// `text` with every control character (escape, bell, carriage return,
/// C1 controls...) shown as `\u{...}` instead of acted on. A tab and a
/// line feed are kept: they move on, never back over what was printed.
#[must_use]
pub fn printable(text: &str) -> Cow<'_, str> {
    if !text.chars().any(is_unsafe) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.chars()
            .map(|c| {
                if is_unsafe(c) {
                    c.escape_unicode().to_string()
                } else {
                    c.to_string()
                }
            })
            .collect(),
    )
}

fn is_unsafe(c: char) -> bool {
    c.is_control() && c != '\t' && c != '\n'
}

/// The longest call id a line carries; the model chooses it.
const ID_CHARS: usize = 64;

/// A call's id as a line names it: made safe to print and bounded.
pub(crate) fn call_id(id: &str) -> String {
    let id: String = id.chars().take(ID_CHARS).collect();
    printable(&id).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_escape_sequence_is_shown_never_obeyed() {
        let hostile = "ok\u{1b}]52;c;ZXZpbA==\u{7}\u{1b}[2A\rdone\u{9b}";
        let shown = printable(hostile);
        assert!(
            !shown.chars().any(|c| c.is_control() && c != '\n'),
            "{shown:?}"
        );
        assert!(shown.starts_with("ok") && shown.contains("done"));
    }

    #[test]
    fn ordinary_text_is_left_as_it_is() {
        assert!(matches!(
            printable("build\tpassed ✓\nnext line"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn the_model_chosen_call_id_is_bounded_and_safe_to_print() {
        assert_eq!(call_id(&"x".repeat(500)).len(), ID_CHARS);
        assert_eq!(call_id("a\u{1b}[2Ab"), "a\\u{1b}[2Ab");
    }
}
