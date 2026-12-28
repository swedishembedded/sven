// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces that keep what needs a
// person in sight on any screen, for its clients. If your team needs
// expertise in terminal user interfaces then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The status line as segments that never overlap (SL-SPEC-012 STA-3 to
//! STA-5): each segment has a priority class, a full form and maybe a short
//! form, and one pure function chooses for each its full form, its short
//! form or nothing, so that the row fits and what waits for the person
//! keeps its room.

use ratatui::text::Span;

use crate::width_utils::display_width;

/// Where a segment sits: the left part reads from the left, the right part
/// (the key hints) ends at the right edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
}

/// One segment of the status line.
#[derive(Debug, Clone)]
pub(crate) struct Segment {
    /// 1 keeps its room longest (what waits for the person), 8 gives way
    /// first (STA-4).
    pub class: u8,
    pub side: Side,
    pub full: Vec<Span<'static>>,
    pub short: Option<Vec<Span<'static>>>,
    /// A rule stands before it when a segment of its part is shown before
    /// it; the first one shown has none.
    pub ruled: bool,
}

/// The form chosen for a segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    Full,
    Short,
    Gone,
}

fn width(spans: &[Span]) -> usize {
    spans.iter().map(|s| display_width(&s.content)).sum()
}

fn width_of(segment: &Segment, form: Form) -> usize {
    match form {
        Form::Full => width(&segment.full),
        Form::Short => segment.short.as_deref().map_or(0, width),
        Form::Gone => 0,
    }
}

/// The width of the rule between segments of one part.
const RULE_WIDTH: usize = 1;

/// The columns of one part's chosen forms, with a rule before each ruled
/// segment shown after another.
fn part_width(segments: &[Segment], forms: &[Form], side: Side) -> usize {
    let mut used = 0;
    let mut any = false;
    for (s, f) in segments.iter().zip(forms).filter(|(s, _)| s.side == side) {
        let w = width_of(s, *f);
        if w == 0 {
            continue;
        }
        if any && s.ruled {
            used += RULE_WIDTH;
        }
        used += w;
        any = true;
    }
    used
}

/// The columns the chosen forms take: each part, and one column between the
/// parts when both have something.
fn total(segments: &[Segment], forms: &[Form]) -> usize {
    let part = |side: Side| part_width(segments, forms, side);
    let (left, right) = (part(Side::Left), part(Side::Right));
    left + right + usize::from(left > 0 && right > 0)
}

/// Chooses each segment's form for a row of `columns` (STA-5): from the
/// class that gives way first up to class 2, a class first takes its short
/// forms and then gives up its segments, the last first; class 1 is never
/// dropped and takes its short forms last. The order of segments within a
/// part never changes.
pub(crate) fn fit(columns: usize, segments: &[Segment]) -> Vec<Form> {
    let mut forms = vec![Form::Full; segments.len()];
    for class in (1..=8u8).rev() {
        let members: Vec<usize> = (0..segments.len())
            .filter(|i| segments[*i].class == class)
            .collect();
        for &i in &members {
            if total(segments, &forms) <= columns {
                return forms;
            }
            if segments[i].short.is_some() {
                forms[i] = Form::Short;
            }
        }
        if class == 1 {
            break;
        }
        for &i in members.iter().rev() {
            if total(segments, &forms) <= columns {
                return forms;
            }
            forms[i] = Form::Gone;
        }
    }
    forms
}

/// The spans of the row, left part then right part, in `columns`: the left
/// part from the left edge, the right part ending at the right edge, at
/// least one column between them. A class-1 segment that still does not
/// fit is cut at its end with `…` (STA-5).
pub(crate) fn place(
    columns: usize,
    segments: &[Segment],
    forms: &[Form],
    rule: &Span<'static>,
    ascii: bool,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let chosen = |side: Side| -> Vec<Span<'static>> {
        let mut out: Vec<Span<'static>> = Vec::new();
        for (s, f) in segments.iter().zip(forms).filter(|(s, _)| s.side == side) {
            let spans = match f {
                Form::Full => s.full.clone(),
                Form::Short => s.short.clone().unwrap_or_default(),
                Form::Gone => continue,
            };
            if width(&spans) == 0 {
                continue;
            }
            if s.ruled && !out.is_empty() {
                out.push(rule.clone());
            }
            out.extend(spans);
        }
        out
    };
    let mut left = chosen(Side::Left);
    let right = chosen(Side::Right);
    let room = columns.saturating_sub(width(&right) + usize::from(!right.is_empty()));
    if width(&left) > room {
        left = cut(left, room, ascii);
    }
    (left, right)
}

/// `spans` cut to `room` columns, ending with `…` when something was cut.
fn cut(spans: Vec<Span<'static>>, room: usize, ascii: bool) -> Vec<Span<'static>> {
    let mark = if ascii { "..." } else { "…" };
    let budget = room.saturating_sub(display_width(mark));
    let mut out = Vec::new();
    let mut used = 0;
    for span in spans {
        let w = display_width(&span.content);
        if used + w <= budget {
            used += w;
            out.push(span);
            continue;
        }
        let kept = crate::width_utils::truncate_to_width_exact(&span.content, budget - used);
        let kept = kept.trim_end().to_string();
        out.push(Span::styled(kept, span.style));
        break;
    }
    if room >= display_width(mark) {
        out.push(Span::raw(mark));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(class: u8, side: Side, full: &str, short: Option<&str>) -> Segment {
        Segment {
            class,
            side,
            full: vec![Span::raw(full.to_string())],
            short: short.map(|s| vec![Span::raw(s.to_string())]),
            ruled: true,
        }
    }

    fn rule() -> Span<'static> {
        Span::raw("|")
    }

    /// A deterministic sequence of numbers (splitmix64) for the property test.
    struct Seeded(u64);

    impl Seeded {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// SL-SPEC-012 STA-7: over widths from 20 to 300 and segments chosen
    /// from a fixed seed, the row is no wider than the screen, a class-1
    /// segment is shown whenever its short form fits, and a segment of a
    /// higher class is never dropped while one of a lower class is shown.
    #[test]
    fn the_row_fits_and_what_waits_keeps_its_room() {
        const SEED: u64 = 0x5EED_57A7;
        let mut rng = Seeded(SEED);
        for case in 0..2_000 {
            let columns = 20 + rng.below(281) as usize;
            let count = 1 + rng.below(9) as usize;
            let segments: Vec<Segment> = (0..count)
                .map(|i| {
                    let class = 1 + rng.below(8) as u8;
                    let side = if class == 4 || class == 7 {
                        Side::Right
                    } else {
                        Side::Left
                    };
                    let full = "x".repeat(1 + rng.below(40) as usize);
                    let short = (rng.below(2) == 0).then(|| "s".repeat(1 + rng.below(8) as usize));
                    let _ = i;
                    seg(class, side, &full, short.as_deref())
                })
                .collect();
            let forms = fit(columns, &segments);
            let (left, right) = place(columns, &segments, &forms, &rule(), false);
            let used =
                width(&left) + width(&right) + usize::from(!left.is_empty() && !right.is_empty());
            assert!(
                used <= columns,
                "seed {SEED:#x} case {case}: {used} > {columns}"
            );
            for (i, s) in segments.iter().enumerate() {
                if s.class == 1 {
                    assert_ne!(
                        forms[i],
                        Form::Gone,
                        "seed {SEED:#x} case {case}: class 1 dropped"
                    );
                }
                if forms[i] == Form::Gone {
                    for (j, t) in segments.iter().enumerate() {
                        assert!(
                            !(t.class > s.class && forms[j] != Form::Gone),
                            "seed {SEED:#x} case {case}: class {} dropped while class {} shows",
                            s.class,
                            t.class
                        );
                    }
                }
            }
        }
    }

    /// STA-5: the hints give way before what waits for the person, which is
    /// kept whole while it fits.
    #[test]
    fn the_hints_give_way_before_what_waits() {
        let segments = vec![
            seg(8, Side::Left, " ⬡ sven ", None),
            seg(2, Side::Left, " agent ", None),
            seg(1, Side::Left, "  Waiting for your review", None),
            seg(4, Side::Right, "s steer", Some("s")),
            seg(7, Side::Right, " · x stop · g goal · <Esc> close", None),
        ];
        let forms = fit(60, &segments);
        let (left, right) = place(60, &segments, &forms, &rule(), false);
        let row: String = left
            .iter()
            .chain(&right)
            .map(|s| s.content.to_string())
            .collect();
        assert!(row.contains("Waiting for your review"), "{row}");
        assert_eq!(forms[4], Form::Gone, "the other hints went first");
    }
}
