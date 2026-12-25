// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! One key press, normalised, and key sequences as the key map writes them:
//! `C-w k`, `g g`, `<Space> p`, `S-<Enter>`, `<F1>`, `G`.

use std::fmt;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// One key press: a key and the modifiers that change its meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    pub code: KeyCode,
    pub mods: KeyModifiers,
}

impl Chord {
    /// The chord a key event stands for. A character already carries its
    /// shift (`G`, `?`), so Shift is dropped from it, as it is from BackTab.
    #[must_use]
    pub fn of(event: &KeyEvent) -> Self {
        let mut mods =
            event.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
        if matches!(event.code, KeyCode::Char(_) | KeyCode::BackTab) {
            mods.remove(KeyModifiers::SHIFT);
        }
        Self {
            code: event.code,
            mods,
        }
    }

    /// A printable character typed with no modifier that changes it.
    #[must_use]
    pub fn printable(&self) -> Option<char> {
        match self.code {
            KeyCode::Char(c)
                if !self
                    .mods
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                Some(c)
            }
            _ => None,
        }
    }
}

const NAMED: &[(&str, KeyCode)] = &[
    ("Enter", KeyCode::Enter),
    ("Esc", KeyCode::Esc),
    ("Tab", KeyCode::Tab),
    ("BackTab", KeyCode::BackTab),
    ("BS", KeyCode::Backspace),
    ("Del", KeyCode::Delete),
    ("Up", KeyCode::Up),
    ("Down", KeyCode::Down),
    ("Left", KeyCode::Left),
    ("Right", KeyCode::Right),
    ("PgUp", KeyCode::PageUp),
    ("PgDn", KeyCode::PageDown),
    ("Home", KeyCode::Home),
    ("End", KeyCode::End),
    ("Space", KeyCode::Char(' ')),
];

/// Parses one chord: modifiers `C-`, `A-`, `S-`, then a character or a
/// named key in angle brackets (`<Enter>`, `<F5>`).
pub fn parse_chord(text: &str) -> Result<Chord, String> {
    let mut rest = text;
    let mut mods = KeyModifiers::NONE;
    loop {
        let (m, tail) = match rest.get(..2) {
            Some("C-") => (KeyModifiers::CONTROL, &rest[2..]),
            Some("A-") => (KeyModifiers::ALT, &rest[2..]),
            Some("S-") => (KeyModifiers::SHIFT, &rest[2..]),
            _ => break,
        };
        if tail.is_empty() {
            break;
        }
        mods |= m;
        rest = tail;
    }
    let code = if let Some(name) = rest.strip_prefix('<').and_then(|r| r.strip_suffix('>')) {
        if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
            KeyCode::F(n)
        } else {
            NAMED
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, c)| *c)
                .ok_or_else(|| format!("`{text}`: no key named <{name}>"))?
        }
    } else {
        let mut chars = rest.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => KeyCode::Char(c),
            _ => {
                return Err(format!(
                    "`{text}`: a chord is one character or a <Named> key"
                ))
            }
        }
    };
    let mut chord = Chord { code, mods };
    if matches!(code, KeyCode::Char(_) | KeyCode::BackTab) {
        chord.mods.remove(KeyModifiers::SHIFT);
    }
    Ok(chord)
}

/// Parses a sequence: chords separated by spaces.
pub fn parse_keys(text: &str) -> Result<Vec<Chord>, String> {
    let chords: Vec<Chord> = text
        .split(' ')
        .filter(|t| !t.is_empty())
        .map(parse_chord)
        .collect::<Result<_, _>>()?;
    if chords.is_empty() {
        return Err("an empty key sequence".to_string());
    }
    Ok(chords)
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mods.contains(KeyModifiers::CONTROL) {
            f.write_str("C-")?;
        }
        if self.mods.contains(KeyModifiers::ALT) {
            f.write_str("A-")?;
        }
        if self.mods.contains(KeyModifiers::SHIFT) {
            f.write_str("S-")?;
        }
        match self.code {
            KeyCode::Char(c) if c != ' ' => write!(f, "{c}"),
            KeyCode::F(n) => write!(f, "<F{n}>"),
            code => match NAMED.iter().find(|(_, c)| *c == code) {
                Some((name, _)) => write!(f, "<{name}>"),
                None => write!(f, "{code:?}"),
            },
        }
    }
}

/// A sequence as the key map writes it.
#[must_use]
pub fn show(keys: &[Chord]) -> String {
    keys.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_parse_and_print_back_as_written() {
        for written in [
            "C-w k",
            "g g",
            "<Space> p",
            "S-<Enter>",
            "<F1>",
            "G",
            "?",
            "C-<Up>",
            "A-<PgUp>",
            "<BackTab>",
            "C-S-<Del>",
        ] {
            assert_eq!(show(&parse_keys(written).unwrap()), written, "{written}");
        }
    }

    #[test]
    fn a_shifted_character_is_the_character() {
        let event = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        assert_eq!(Chord::of(&event), parse_chord("G").unwrap());
        assert!(parse_keys("").is_err());
        assert!(parse_keys("<Nope>").is_err());
        assert!(parse_keys("ab").is_err());
    }
}
