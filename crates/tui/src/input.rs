// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! How to encode keys in Neovim notation. Which keys stay sven's while
//! Neovim owns the conversation pane is the key map's
//! (`Keymap::reserved_from_editor`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Convert a `crossterm` `KeyEvent` to Neovim key notation, e.g. `"<C-u>"`.
///
/// Returns `None` for key codes that have no Neovim representation.
pub fn to_nvim_notation(event: &KeyEvent) -> Option<String> {
    let key_str = match event.code {
        KeyCode::Char(c) => {
            if event.modifiers.contains(KeyModifiers::CONTROL) {
                format!("<C-{}>", c)
            } else if event.modifiers.contains(KeyModifiers::ALT) {
                format!("<A-{}>", c)
            } else if event.modifiers.contains(KeyModifiers::SHIFT) && c.is_alphabetic() {
                c.to_uppercase().to_string()
            } else {
                c.to_string()
            }
        }
        KeyCode::Enter => {
            if event.modifiers.contains(KeyModifiers::CONTROL) {
                "<C-CR>".to_string()
            } else if event.modifiers.contains(KeyModifiers::SHIFT) {
                "<S-CR>".to_string()
            } else {
                "<CR>".to_string()
            }
        }
        KeyCode::Esc => "<Esc>".to_string(),
        KeyCode::Backspace => "<BS>".to_string(),
        KeyCode::Delete => "<Del>".to_string(),
        KeyCode::Tab => {
            if event.modifiers.contains(KeyModifiers::SHIFT) {
                "<S-Tab>".to_string()
            } else {
                "<Tab>".to_string()
            }
        }
        KeyCode::Up => "<Up>".to_string(),
        KeyCode::Down => "<Down>".to_string(),
        KeyCode::Left => "<Left>".to_string(),
        KeyCode::Right => "<Right>".to_string(),
        KeyCode::Home => "<Home>".to_string(),
        KeyCode::End => "<End>".to_string(),
        KeyCode::PageUp => "<PageUp>".to_string(),
        KeyCode::PageDown => "<PageDown>".to_string(),
        KeyCode::F(n) => format!("<F{}>", n),
        _ => return None,
    };

    Some(key_str)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

    use super::*;

    fn press(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: mods,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    // ── to_nvim_notation ──────────────────────────────────────────────────────

    #[test]
    fn plain_alphabetic_char_passes_through_unchanged() {
        let cases = [('j', "j"), ('G', "G"), ('i', "i"), ('z', "z")];
        for (c, expected) in cases {
            let result = to_nvim_notation(&press(KeyCode::Char(c), KeyModifiers::NONE));
            assert_eq!(result, Some(expected.into()), "char '{c}'");
        }
    }

    #[test]
    fn ctrl_char_encoded_as_angle_bracket_c_notation() {
        let cases = [
            ('u', "<C-u>"),
            ('d', "<C-d>"),
            ('r', "<C-r>"),
            ('o', "<C-o>"),
        ];
        for (c, expected) in cases {
            let result = to_nvim_notation(&press(KeyCode::Char(c), KeyModifiers::CONTROL));
            assert_eq!(result, Some(expected.into()), "Ctrl+{c}");
        }
    }

    #[test]
    fn special_keys_encoded_with_angle_bracket_names() {
        let cases: &[(KeyCode, &str)] = &[
            (KeyCode::Esc, "<Esc>"),
            (KeyCode::Enter, "<CR>"),
            (KeyCode::Backspace, "<BS>"),
            (KeyCode::Delete, "<Del>"),
            (KeyCode::Tab, "<Tab>"),
        ];
        for (code, expected) in cases {
            let result = to_nvim_notation(&press(*code, KeyModifiers::NONE));
            assert_eq!(result, Some((*expected).into()), "{code:?}");
        }
    }

    #[test]
    fn directional_keys_encoded_with_direction_names() {
        let cases: &[(KeyCode, &str)] = &[
            (KeyCode::Up, "<Up>"),
            (KeyCode::Down, "<Down>"),
            (KeyCode::Left, "<Left>"),
            (KeyCode::Right, "<Right>"),
        ];
        for (code, expected) in cases {
            let result = to_nvim_notation(&press(*code, KeyModifiers::NONE));
            assert_eq!(result, Some((*expected).into()), "{code:?}");
        }
    }

    #[test]
    fn page_and_function_keys_encoded_correctly() {
        let cases: &[(KeyCode, &str)] = &[
            (KeyCode::PageUp, "<PageUp>"),
            (KeyCode::PageDown, "<PageDown>"),
            (KeyCode::F(1), "<F1>"),
            (KeyCode::F(5), "<F5>"),
            (KeyCode::F(12), "<F12>"),
        ];
        for (code, expected) in cases {
            let result = to_nvim_notation(&press(*code, KeyModifiers::NONE));
            assert_eq!(result, Some((*expected).into()), "{code:?}");
        }
    }
}
