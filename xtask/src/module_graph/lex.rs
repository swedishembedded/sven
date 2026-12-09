// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

//! The token stream the module graph is read from: comments dropped, each
//! literal one token, and every item under a test attribute cut out.

// ─────────────────────────────────────────────────────────────────────────
// lexing
// ─────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Tok {
    Ident(String),
    /// `::`
    PathSep,
    Punct(u8),
    Str(String),
    /// A number, char literal or lifetime: nothing a path can start with.
    Other,
}

#[derive(Debug, Clone)]
pub(super) struct Token {
    pub(super) tok: Tok,
    pub(super) line: usize,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Tokens of `source` with comments dropped and literals reduced to one
/// token each, so nothing inside a comment or a string can look like a path.
pub(super) fn lex(source: &str) -> Vec<Token> {
    let b = source.as_bytes();
    let mut out = Vec::new();
    let mut line = 1;
    let mut i = 0;
    let count_lines = |from: usize, to: usize| b[from..to].iter().filter(|&&c| c == b'\n').count();
    while i < b.len() {
        let c = b[i];
        let start_line = line;
        if c == b'\n' {
            line += 1;
            i += 1;
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            let start = i;
            let mut depth = 0usize;
            while i < b.len() {
                if b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            line += count_lines(start, i.min(b.len()));
        } else if let Some((end, body)) = string_literal(b, i) {
            line += count_lines(i, end);
            out.push(Token {
                tok: Tok::Str(body),
                line: start_line,
            });
            i = end;
        } else if c == b'\'' {
            i = char_or_lifetime_end(b, i);
            out.push(Token {
                tok: Tok::Other,
                line,
            });
        } else if c == b'r'
            && b.get(i + 1) == Some(&b'#')
            && b.get(i + 2).is_some_and(|&n| is_ident_start(n))
        {
            let start = i + 2;
            i = start;
            while i < b.len() && is_ident_continue(b[i]) {
                i += 1;
            }
            out.push(Token {
                tok: Tok::Ident(source[start..i].to_string()),
                line,
            });
        } else if c == b'b' && b.get(i + 1) == Some(&b'\'') {
            i = char_or_lifetime_end(b, i + 1);
            out.push(Token {
                tok: Tok::Other,
                line,
            });
        } else if is_ident_start(c) {
            let start = i;
            while i < b.len() && is_ident_continue(b[i]) {
                i += 1;
            }
            out.push(Token {
                tok: Tok::Ident(source[start..i].to_string()),
                line,
            });
        } else if c.is_ascii_digit() {
            while i < b.len() && is_ident_continue(b[i]) {
                i += 1;
            }
            if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                i += 1;
                while i < b.len() && is_ident_continue(b[i]) {
                    i += 1;
                }
            }
            out.push(Token {
                tok: Tok::Other,
                line,
            });
        } else if b[i..].starts_with(b"::") {
            out.push(Token {
                tok: Tok::PathSep,
                line,
            });
            i += 2;
        } else {
            out.push(Token {
                tok: Tok::Punct(c),
                line,
            });
            i += 1;
        }
    }
    out
}

/// A string literal starting at `i` (`"..."`, `b"..."`, `c"..."` and their
/// raw `r#"..."#` forms): its end and its body.
fn string_literal(b: &[u8], i: usize) -> Option<(usize, String)> {
    if i > 0 && is_ident_continue(b[i - 1]) {
        return None;
    }
    let mut j = i;
    if matches!(b.get(j), Some(b'b' | b'c')) {
        j += 1;
    }
    let raw = b.get(j) == Some(&b'r');
    if raw {
        j += 1;
    }
    let mut hashes = 0;
    while raw && b.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if b.get(j) != Some(&b'"') {
        return None;
    }
    let body_start = j + 1;
    j = body_start;
    while j < b.len() {
        if !raw && b[j] == b'\\' {
            j += 2;
            continue;
        }
        if b[j] == b'"'
            && b[j + 1..]
                .iter()
                .take(hashes)
                .filter(|&&h| h == b'#')
                .count()
                == hashes
        {
            let body = String::from_utf8_lossy(&b[body_start..j]).into_owned();
            return Some((j + 1 + hashes, body));
        }
        j += 1;
    }
    Some((
        b.len(),
        String::from_utf8_lossy(&b[body_start..]).into_owned(),
    ))
}

/// The end of the char literal or lifetime whose `'` is at `i`.
fn char_or_lifetime_end(b: &[u8], i: usize) -> usize {
    if b.get(i + 1) == Some(&b'\\') {
        let mut j = i + 3;
        while j < b.len() && b[j] != b'\'' && b[j] != b'\n' {
            j += 1;
        }
        return (j + 1).min(b.len());
    }
    // One (possibly multi-byte) character, then a closing quote: a literal.
    let width = match b.get(i + 1) {
        Some(&c) if c >= 0xF0 => 4,
        Some(&c) if c >= 0xE0 => 3,
        Some(&c) if c >= 0xC0 => 2,
        _ => 1,
    };
    if b.get(i + 1 + width) == Some(&b'\'') {
        return i + 2 + width;
    }
    let mut j = i + 1;
    while j < b.len() && is_ident_continue(b[j]) {
        j += 1;
    }
    j
}

// ─────────────────────────────────────────────────────────────────────────
// test code
// ─────────────────────────────────────────────────────────────────────────

pub(super) fn ident(t: &[Token], i: usize) -> Option<&str> {
    match t.get(i).map(|t| &t.tok) {
        Some(Tok::Ident(s)) => Some(s),
        _ => None,
    }
}

pub(super) fn punct(t: &[Token], i: usize, c: u8) -> bool {
    matches!(t.get(i).map(|t| &t.tok), Some(Tok::Punct(p)) if *p == c)
}

/// The index of the bracket closing the one at `open`, by `open`'s kind.
pub(super) fn matching(t: &[Token], open: usize) -> usize {
    let Some(Tok::Punct(o)) = t.get(open).map(|t| &t.tok) else {
        return open;
    };
    let close = match o {
        b'{' => b'}',
        b'(' => b')',
        _ => b']',
    };
    let mut depth = 0usize;
    for (k, tok) in t.iter().enumerate().skip(open) {
        match tok.tok {
            Tok::Punct(p) if p == *o => depth += 1,
            Tok::Punct(p) if p == close => {
                depth -= 1;
                if depth == 0 {
                    return k;
                }
            }
            _ => {}
        }
    }
    t.len().saturating_sub(1)
}

/// Whether the attribute body `t[lo..hi]` (between `#[` and `]`) marks test code.
fn is_test_attribute(t: &[Token], lo: usize, hi: usize) -> bool {
    let body = &t[lo..hi];
    let is = |k: usize, s: &str| ident(body, k) == Some(s);
    match body.len() {
        1 => is(0, "test"),
        3 if body[1].tok == Tok::PathSep => is(2, "test"),
        _ => {
            is(0, "cfg")
                && punct(body, 1, b'(')
                && (is(2, "test") || (is(2, "all") && punct(body, 3, b'(') && is(4, "test")))
        }
    }
}

const ITEM_KEYWORDS: &[&str] = &[
    "fn",
    "struct",
    "enum",
    "impl",
    "trait",
    "mod",
    "type",
    "union",
    "macro_rules",
    "use",
    "const",
    "static",
    "let",
];

/// The index just past the item that starts at `start` (after attributes).
fn item_end(t: &[Token], start: usize) -> usize {
    let mut k = start;
    while let Some(word) = ident(t, k) {
        match word {
            "pub" if punct(t, k + 1, b'(') => k = matching(t, k + 1) + 1,
            "pub" | "unsafe" | "async" | "extern" | "default" => k += 1,
            _ => break,
        }
    }
    let first = ident(t, k).unwrap_or("");
    let statement = matches!(first, "use" | "static" | "type" | "let")
        || (first == "const" && !matches!(ident(t, k + 1), Some("fn" | "unsafe" | "async")));
    let item = ITEM_KEYWORDS.contains(&first);
    let mut depth = 0usize;
    let mut i = k;
    while i < t.len() {
        match t[i].tok {
            Tok::Punct(b'(' | b'[') => depth += 1,
            Tok::Punct(b')' | b']') => depth = depth.saturating_sub(1),
            Tok::Punct(b'{') if !statement && depth == 0 => return matching(t, i) + 1,
            Tok::Punct(b'{') => {
                i = matching(t, i);
            }
            // The enclosing block closes: a field or arm ends before it.
            Tok::Punct(b'}') => return i,
            Tok::Punct(b';') if depth == 0 => return i + 1,
            Tok::Punct(b',') if depth == 0 && !item => return i + 1,
            _ => {}
        }
        i += 1;
    }
    t.len()
}

/// The attributes `#[...]` starting at `i`: the index after the last one.
fn skip_attributes(t: &[Token], mut i: usize) -> usize {
    while punct(t, i, b'#') && punct(t, i + 1, b'[') {
        i = matching(t, i + 1) + 1;
    }
    i
}

/// `t` without its test-only items; `None` when the file is test-only.
pub(super) fn drop_test_code(t: Vec<Token>) -> Option<Vec<Token>> {
    let mut i = 0;
    while punct(&t, i, b'#') && punct(&t, i + 1, b'!') && punct(&t, i + 2, b'[') {
        let close = matching(&t, i + 2);
        if is_test_attribute(&t, i + 3, close) {
            return None;
        }
        i = close + 1;
    }
    let mut kept = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        if punct(&t, i, b'#') && punct(&t, i + 1, b'[') {
            let close = matching(&t, i + 1);
            if is_test_attribute(&t, i + 2, close) {
                let after = skip_attributes(&t, close + 1);
                i = item_end(&t, after).max(close + 1);
                continue;
            }
        }
        kept.push(t[i].clone());
        i += 1;
    }
    Some(kept)
}
