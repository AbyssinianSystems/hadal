//! Typed, versioned commands with a palette filter. The GUI palette, shortcuts and workflow
//! files would all resolve to the same `CommandId`. Toolkit-neutral.

#[derive(Clone, Debug, PartialEq)]
pub struct CommandSpec {
    /// Stable id, e.g. `view.zoom_in`.
    pub id: &'static str,
    pub version: u32,
    pub title: &'static str,
    pub shortcut: Option<&'static str>,
}

#[derive(Default)]
pub struct Registry {
    commands: Vec<CommandSpec>,
}

impl Registry {
    pub fn register(&mut self, spec: CommandSpec) {
        assert!(!self.commands.iter().any(|c| c.id == spec.id), "duplicate command {}", spec.id);
        self.commands.push(spec);
    }

    pub fn get(&self, id: &str) -> Option<&CommandSpec> {
        self.commands.iter().find(|c| c.id == id)
    }

    /// Subsequence match on id and title, ranked by match tightness. Empty query lists all.
    pub fn filter(&self, query: &str) -> Vec<&CommandSpec> {
        let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
        let mut scored: Vec<(usize, &CommandSpec)> = self
            .commands
            .iter()
            .filter_map(|c| {
                let hay = format!("{} {}", c.id, c.title).to_lowercase();
                score(&q, &hay).map(|s| (s, c))
            })
            .collect();
        scored.sort_by_key(|(s, c)| (*s, c.id));
        scored.into_iter().map(|(_, c)| c).collect()
    }
}

/// Span of the first subsequence match (smaller is tighter), or None.
fn score(q: &[char], hay: &str) -> Option<usize> {
    if q.is_empty() {
        return Some(0);
    }
    let h: Vec<char> = hay.chars().collect();
    let mut best = None;
    for start in 0..h.len() {
        if h[start] != q[0] {
            continue;
        }
        let mut qi = 1;
        let mut i = start + 1;
        while qi < q.len() && i < h.len() {
            if h[i] == q[qi] {
                qi += 1;
            }
            i += 1;
        }
        if qi == q.len() {
            let span = i - start;
            best = Some(best.map_or(span, |b: usize| b.min(span)));
        }
    }
    best
}

/// The slice's command set.
pub fn slice_registry() -> Registry {
    let mut r = Registry::default();
    for (id, title, shortcut) in [
        ("view.zoom_in", "Zoom in", Some("Ctrl+=")),
        ("view.zoom_out", "Zoom out", Some("Ctrl+-")),
        ("view.fit", "Fit to window", Some("Ctrl+0")),
        ("view.actual_size", "Actual size (100%)", Some("Ctrl+1")),
        ("layout.save", "Save panel layout", None),
        ("layout.reset", "Reset panel layout", None),
        ("layout.move_tab", "Move active tab to next panel group", None),
    ] {
        r.register(CommandSpec { id, version: 1, title, shortcut });
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_ranks_tight_matches_first() {
        let r = slice_registry();
        assert_eq!(r.filter("zin")[0].id, "view.zoom_in");
        assert_eq!(r.filter("fit")[0].id, "view.fit");
        assert_eq!(r.filter("").len(), 7);
        assert!(r.filter("qqq").is_empty());
    }
}
