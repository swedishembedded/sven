// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for showing what an engineering
// agent does before anyone installs it, for its clients. If your team needs
// expertise in agentic engineering tools then you can procure our services by
// sending an email to info@swedishembedded.com.
//! A drawn terminal buffer as a standalone HTML page in the demo's dark
//! scheme.

use std::fmt::Write as _;

use ratatui::{
    buffer::{Buffer, Cell},
    style::{Color, Modifier},
};

/// The dark scheme a terminal shows the demo in: what `Reset` and the named
/// colours are, where the theme leaves them to the terminal.
const BACKGROUND: [u8; 3] = [18, 18, 24];
const FOREGROUND: [u8; 3] = [208, 208, 216];

fn rgb(color: Color, default: [u8; 3]) -> [u8; 3] {
    match color {
        Color::Reset => default,
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Black => [24, 24, 32],
        Color::Red => [220, 80, 80],
        Color::Green => [80, 180, 100],
        Color::Yellow => [220, 180, 60],
        Color::Blue => [100, 140, 220],
        Color::Magenta => [180, 130, 220],
        Color::Cyan => [80, 200, 200],
        Color::Gray => [160, 160, 170],
        Color::DarkGray => [100, 100, 115],
        Color::LightRed => [240, 120, 120],
        Color::LightGreen => [120, 210, 140],
        Color::LightYellow => [240, 210, 110],
        Color::LightBlue => [140, 170, 240],
        Color::LightMagenta => [210, 160, 240],
        Color::LightCyan => [130, 220, 220],
        Color::White => [230, 230, 236],
        Color::Indexed(i) => indexed(i),
    }
}

/// An xterm 256-colour index as the usual cube and grey ramp.
fn indexed(i: u8) -> [u8; 3] {
    match i {
        0..=15 => rgb(
            [
                Color::Black,
                Color::Red,
                Color::Green,
                Color::Yellow,
                Color::Blue,
                Color::Magenta,
                Color::Cyan,
                Color::Gray,
                Color::DarkGray,
                Color::LightRed,
                Color::LightGreen,
                Color::LightYellow,
                Color::LightBlue,
                Color::LightMagenta,
                Color::LightCyan,
                Color::White,
            ][i as usize],
            FOREGROUND,
        ),
        16..=231 => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            let n = i - 16;
            [level(n / 36), level((n / 6) % 6), level(n % 6)]
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            [v, v, v]
        }
    }
}

fn css([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[derive(PartialEq)]
struct Look {
    fg: [u8; 3],
    bg: [u8; 3],
    bold: bool,
    italic: bool,
    underline: bool,
}

impl Look {
    fn of(cell: &Cell) -> Look {
        let mut fg = rgb(cell.fg, FOREGROUND);
        let mut bg = rgb(cell.bg, BACKGROUND);
        if cell.modifier.contains(Modifier::DIM) {
            fg = [0, 1, 2].map(|i| ((u16::from(fg[i]) + u16::from(bg[i])) / 2) as u8);
        }
        if cell.modifier.contains(Modifier::REVERSED) {
            std::mem::swap(&mut fg, &mut bg);
        }
        Look {
            fg,
            bg,
            bold: cell.modifier.contains(Modifier::BOLD),
            italic: cell.modifier.contains(Modifier::ITALIC),
            underline: cell.modifier.contains(Modifier::UNDERLINED),
        }
    }

    fn write(&self, text: &str, out: &mut String) {
        // The page's own background is not painted again: a cell's box would
        // cover the descender of the row above, and underscores would vanish.
        let background = if self.bg == BACKGROUND {
            String::new()
        } else {
            format!(";background:{}", css(self.bg))
        };
        let _ = write!(
            out,
            "<span style=\"color:{}{}{}{}{}\">",
            css(self.fg),
            background,
            if self.bold { ";font-weight:700" } else { "" },
            if self.italic {
                ";font-style:italic"
            } else {
                ""
            },
            if self.underline {
                ";text-decoration:underline"
            } else {
                ""
            },
        );
        for ch in text.chars() {
            match ch {
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '&' => out.push_str("&amp;"),
                c => out.push(c),
            }
        }
        out.push_str("</span>");
    }
}

/// `buf` as a standalone page in the demo's dark scheme, one span per run of
/// cells that look the same.
pub(super) fn html(buf: &Buffer, title: &str) -> String {
    let mut body = String::new();
    for y in buf.area.top()..buf.area.bottom() {
        let mut run: Option<(Look, String)> = None;
        let mut x = buf.area.left();
        while x < buf.area.right() {
            let cell = &buf[(x, y)];
            let sym = cell.symbol();
            x += (unicode_width::UnicodeWidthStr::width(sym) as u16).max(1);
            let sym = if sym.is_empty() { " " } else { sym };
            let look = Look::of(cell);
            match &mut run {
                Some((l, text)) if *l == look => text.push_str(sym),
                _ => {
                    if let Some((l, text)) = run.replace((look, sym.to_owned())) {
                        l.write(&text, &mut body);
                    }
                }
            }
        }
        if let Some((l, text)) = run {
            l.write(&text, &mut body);
        }
        body.push('\n');
    }
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title><style>\
         html,body{{margin:0;background:{bg}}}\
         pre{{margin:0;padding:12px;font-family:'DejaVu Sans Mono',monospace;font-size:14px;line-height:16px;letter-spacing:0;white-space:pre;display:inline-block}}\
         span{{display:inline-block;height:16px;vertical-align:top}}</style></head><body><pre>{body}</pre></body></html>",
        bg = css(BACKGROUND)
    )
}
