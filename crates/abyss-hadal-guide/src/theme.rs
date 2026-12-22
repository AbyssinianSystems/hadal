// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The site's colours: mdBook's own CSS variables, set from the token file.

use design_tokens::Tokens;

const TOKENS: &str = include_str!("../../../assets/tokens/dark.toml");

pub fn css() -> Result<String, String> {
    let tokens = Tokens::parse(TOKENS).map_err(|e| e.to_string())?;
    let (c, gap) = (tokens.color, tokens.space.s5);
    let vars = [
        ("bg", c.bg_app),
        ("fg", c.text_primary),
        ("sidebar-bg", c.surface_1),
        ("sidebar-fg", c.text_secondary),
        ("sidebar-non-existant", c.text_muted),
        ("sidebar-active", c.accent),
        ("sidebar-spacer", c.border_subtle),
        ("sidebar-header-border-color", c.accent),
        ("scrollbar", c.border_strong),
        ("icons", c.text_muted),
        ("icons-hover", c.text_primary),
        ("links", c.accent),
        ("inline-code-color", c.text_primary),
        ("theme-popup-bg", c.surface_2),
        ("theme-popup-border", c.border_strong),
        ("theme-hover", c.control_hover),
        ("quote-bg", c.surface_1),
        ("quote-border", c.border_subtle),
        ("warning-border", c.status_warn),
        ("table-border-color", c.border_subtle),
        ("table-header-bg", c.surface_3),
        ("table-alternate-bg", c.surface_1),
        ("searchbar-border-color", c.border_strong),
        ("searchbar-bg", c.surface_2),
        ("searchbar-fg", c.text_primary),
        ("searchbar-shadow-color", c.focus_glow),
        ("searchresults-header-fg", c.text_secondary),
        ("searchresults-border-color", c.border_subtle),
        ("searchresults-li-bg", c.surface_2),
        ("search-mark-bg", c.accent),
        ("footnote-highlight", c.selection_bg),
        ("overlay-bg", c.scrim),
        ("blockquote-note-color", c.accent),
        ("blockquote-tip-color", c.status_ok),
        ("blockquote-important-color", c.status_cached),
        ("blockquote-warning-color", c.status_warn),
        ("blockquote-caution-color", c.status_error),
    ];
    // More specific than mdBook's one class per theme, so it holds whichever theme is on.
    let mut out = String::from("html:root {\n");
    for (name, colour) in vars {
        out.push_str(&format!("  --{name}: {};\n", colour.hex()));
    }
    let (code, border, quiet, warn) = (c.surface_1.hex(), c.border_subtle.hex(), c.text_secondary.hex(), c.status_warn.hex());
    out.push_str(&format!(
        "}}\n\n/* One theme, so nothing to pick. */\n#mdbook-theme-toggle {{ display: none; }}\n\n\
         .hljs {{ background: {code}; }}\n\
         .content img {{ border: 1px solid {border}; }}\n\
         .content details {{ margin-block: {gap}px; }}\n\
         .content summary {{ cursor: pointer; color: {quiet}; }}\n\
         .content .notice {{ border-inline-start: 3px solid {warn}; padding-inline-start: {gap}px; color: {quiet}; }}\n\
         .content footer {{ margin-block-start: {gap}px; border-block-start: 1px solid {border}; color: {quiet}; }}\n"
    ));
    Ok(out)
}
