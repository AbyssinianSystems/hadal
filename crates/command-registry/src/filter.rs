// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Palette filter: subsequence match on id and title, tightest match first.

use crate::CommandSpec;

/// Specs whose `id title` contains the query's characters in order (case and spaces ignored),
/// ranked by the length of the tightest matching span, then by id. An empty query lists all.
pub fn filter<'a>(specs: impl IntoIterator<Item = &'a CommandSpec>, query: &str) -> Vec<&'a CommandSpec> {
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    let mut scored: Vec<(usize, &CommandSpec)> =
        specs.into_iter().filter_map(|c| score(&q, &format!("{} {}", c.id, c.title).to_lowercase()).map(|s| (s, c))).collect();
    scored.sort_by_key(|(s, c)| (*s, c.id));
    scored.into_iter().map(|(_, c)| c).collect()
}

/// Span of the tightest subsequence match (smaller is tighter), or None.
fn score(q: &[char], hay: &str) -> Option<usize> {
    if q.is_empty() {
        return Some(0);
    }
    let h: Vec<char> = hay.chars().collect();
    let mut best: Option<usize> = None;
    for start in (0..h.len()).filter(|&i| h[i] == q[0]) {
        let (mut qi, mut i) = (1, start + 1);
        while qi < q.len() && i < h.len() {
            if h[i] == q[qi] {
                qi += 1;
            }
            i += 1;
        }
        if qi == q.len() {
            best = Some(best.map_or(i - start, |b| b.min(i - start)));
        }
    }
    best
}
