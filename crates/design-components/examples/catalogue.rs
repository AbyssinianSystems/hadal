// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Prints every shared component state as Markdown with token names.
//! `cargo run -p design-components --example catalogue [TOKENS.toml] > docs/component-states.md`

fn main() {
    let src = match std::env::args().nth(1) {
        Some(p) => std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}")),
        None => include_str!("../../../assets/tokens/dark.toml").to_string(),
    };
    let t = design_tokens::Tokens::parse(&src).unwrap_or_else(|e| panic!("{e}"));
    print!("{}", design_components::markdown(&t));
}
