# Hadal

Hadal is a suite of native creative apps for macOS, Windows and Linux, built to replace Adobe Creative Cloud tools. The apps share one shell, one dark theme, one interaction model and one automation language. Each app wraps an existing open source engine behind a port, so an engine can be swapped later.

Every user action is a typed command. The GUI and plain-text workflow files drive the same commands, and every edit stack saves as a plain-text recipe.

## Status

Pre-alpha. Hadal is at shell 0.1, an internal feasibility build. [Releases](https://github.com/AbyssinianSystems/hadal/releases) carry unsigned test builds for Linux, Windows and macOS; there are no installers, and no app is usable yet. Do not open untrusted files with it. Status per item: [`docs/phase-0b-progress.md`](docs/phase-0b-progress.md).

The app names, and what was checked before choosing them, are in [`docs/names.md`](docs/names.md).

## Known issues

- **Windows: a short freeze when the accent colour changes** ([#145](https://github.com/AbyssinianSystems/hadal/issues/145)). The window can stop for up to about half a second. With automatic accent colour and a desktop slideshow, this can happen at every wallpaper change; a theme change probably does the same. To avoid it, set the accent colour to Manual in Settings > Personalisation > Colours. A fix is not planned soon.

## Build and run

Needs the Rust toolchain pinned in `rust-toolchain.toml`.

```
cargo run -p abyss-hadal-shell --bin hadal                                  # GUI
cargo run -p abyss-hadal-shell --bin hadal -- run examples/stub/edit.hcl    # headless command file
cargo run -p abyss-hadal-shell --bin hadal -- commands                      # list every command
cargo test --workspace
```

## Docs

- [User guides](https://abyssiniansystems.github.io/hadal-docs/), with a screenshot at each step (sources: [`docs/guide`](docs/guide/))
- [`docs/scorecard.md`](docs/scorecard.md): who can do real work with it today, the gaps in order, and speed
- [`docs/plan.md`](docs/plan.md): plan, architecture, phases and gates
- [`adr/`](adr/): architecture decision records
- [`docs/workflow-language.md`](docs/workflow-language.md): automation and workflow files
- [`docs/design-system.md`](docs/design-system.md): tokens, regions and components

## Licence

Code is GPL-3.0-or-later ([`COPYING`](COPYING)). Docs are CC-BY-SA-4.0. Bundled fonts are OFL-1.1. Every file carries SPDX headers per [REUSE](https://reuse.software/); licence texts are in [`LICENSES/`](LICENSES/), and imported code is logged in [`PROVENANCE.md`](PROVENANCE.md).

## Contributing and security

Outside contributions are not open yet: see [`CONTRIBUTING.md`](CONTRIBUTING.md). Report vulnerabilities privately: see [`SECURITY.md`](SECURITY.md).
