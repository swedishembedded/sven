// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The one fuzzy ranking every picker uses: the terminal natively, the
//! browser and the editor through WebAssembly.

/// Fuzzy-match `pattern` against `candidate`, ignoring case.
///
/// Returns `Some(score)` when every character of the pattern appears in the
/// candidate in order, `None` otherwise. Each matched character scores 1, a
/// run of consecutive matches 3 more per character, a match at the start 5
/// more and a match after `/`, `-`, `_`, `:` or a space 2 more.
#[must_use]
pub fn fuzzy_score(pattern: &str, candidate: &str) -> Option<usize> {
    if pattern.is_empty() {
        return Some(0);
    }
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let candidate: Vec<char> = candidate.to_lowercase().chars().collect();

    let mut score = 0usize;
    let mut from = 0usize;
    let mut prev_matched = false;
    for ch in &pattern {
        let offset = candidate.get(from..)?.iter().position(|c| c == ch)?;
        let at = from + offset;
        score += 1;
        if prev_matched && offset == 0 {
            score += 3;
        }
        if at == 0 {
            score += 5;
        } else if matches!(candidate[at - 1], '/' | '-' | '_' | ' ' | ':') {
            score += 2;
        }
        from = at + 1;
        prev_matched = offset == 0;
    }
    Some(score)
}

/// An item with the score [`rank`] gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked<T> {
    pub item: T,
    pub score: usize,
}

/// Rank `items` against `query`. `keys` gives, for each item, the texts it
/// can be matched by, most important first; a match on an earlier key wins
/// over any match on a later one. Items no key matches are dropped. Ties keep
/// the order of `items`, so a caller that sorts them first (ready before
/// unavailable, recent first) keeps that order among equals.
pub fn rank<T, F>(query: &str, items: Vec<T>, keys: F) -> Vec<Ranked<T>>
where
    F: Fn(&T) -> Vec<String>,
{
    let query = query.trim();
    let mut scored: Vec<(usize, usize, usize, T)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let texts = keys(&item);
            let (tier, score) = texts.iter().enumerate().find_map(|(tier, text)| {
                if query.is_empty() {
                    return Some((0, 0));
                }
                if text.eq_ignore_ascii_case(query) {
                    return Some((tier, usize::MAX / 2));
                }
                fuzzy_score(query, text).map(|s| (tier, s))
            })?;
            Some((tier, score, index, item))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    scored
        .into_iter()
        .map(|(_, score, _, item)| Ranked { item, score })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_matches_and_order_matters() {
        assert!(fuzzy_score("rv", "review").is_some());
        assert!(fuzzy_score("vr", "review").is_none());
        assert_eq!(fuzzy_score("", "anything"), Some(0));
    }

    #[test]
    fn start_and_boundaries_score_higher() {
        let start = fuzzy_score("b", "build").unwrap();
        let boundary = fuzzy_score("b", "zephyr/build").unwrap();
        let inside = fuzzy_score("b", "rebuild").unwrap();
        assert!(start > boundary && boundary > inside);
    }

    #[test]
    fn earlier_key_wins_then_score_then_input_order() {
        let items = vec!["plan", "review", "preview"];
        let ranked = rank("review", items, |s| vec![(*s).to_string()]);
        let names: Vec<_> = ranked.iter().map(|r| r.item).collect();
        assert_eq!(names, ["review", "preview"]);

        // A name match beats a description match.
        let items = vec![("a", "review the change"), ("review", "x")];
        let ranked = rank("rev", items, |(n, d)| {
            vec![(*n).to_string(), (*d).to_string()]
        });
        assert_eq!(ranked[0].item.0, "review");
    }

    #[test]
    fn empty_query_keeps_everything_in_order() {
        let ranked = rank("", vec![3, 1, 2], |n| vec![n.to_string()]);
        let out: Vec<_> = ranked.into_iter().map(|r| r.item).collect();
        assert_eq!(out, [3, 1, 2]);
    }
}
