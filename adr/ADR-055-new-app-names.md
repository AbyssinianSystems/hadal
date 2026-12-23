# ADR-055: Ten Apps and the Asset Browser Get New Names

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj
Amends: every older record that uses an old name. Their text is not edited; read the table below into them.

## Context

The first names were working names until their checks (issue #28). The checks found most of them crowded: other software already uses them. Nothing has shipped to users yet, so changing now is cheap. Later it means moving commands, repositories and documentation people rely on.

Options:

| Option | For | Against |
| --- | --- | --- |
| Keep the names and add "Hadal" in front | No work now | The short name is what people type and say, and it stays crowded |
| Rename only the clashing names | Less to change | The rest of the change is the same work |
| Rename every crowded name in one go | One change, one table | Old records and repositories keep old names for a while |

## Decision

| Product | Old name | New name | Why |
| --- | --- | --- | --- |
| Raster editor | Cuttle | Tyrian | Tyrian purple, the dye made from sea snails |
| Photo library and RAW | Lantern | Dragonfish | A deep-sea fish that makes its own light |
| PDF tool | Seal | Wrasse | Cleaner wrasse pick other fish clean |
| Video editor | Current | Moray | A long, ribbon-like body, like a timeline |
| Audio editor | Sonar | Humpback | The whale known for its song |
| Page layout | Strata | Baleen | Rows of parallel plates, like columns |
| UI design | Reef | Cerata | A sea slug's fans: one part repeated at different sizes |
| Motion and compositing | Drift | Velella | A small sail-bearing animal moved by the wind |
| 2D animation | Medusa | Salp | Chains of near-identical clear bodies, like frames on a strip |
| 3D texture paint | Octo | Pteropod | Sea butterflies, many with ridged, coiled shells |
| Asset browser | Harbor | Remora | It rides along with every app |

Hadal, Ammonite, Diatom, Trench and Tide keep their names.

- An app's id, command prefix, crate and repository follow the new name in lower case (ADR-001, ADR-003, ADR-011): `tyrian`, `tyrian.*`, `abyss-hadal-tyrian`.
- The asset browser is the only renamed product with code here. Its crates are `abyss-hadal-remora` and `abyss-hadal-remora-cli`, its binary is `remora`, its commands are `remora.*`, its panel id is `remora` and Tide reads `source "remora"`.
- That is version 3 of the `hadal` command set, a breaking change with upgrade steps (ADR-007). Files pinned at 1 or 2 run as before, and saved layouts load with the panel in place.
- Workflow sources have no version, so a workflow with `source "harbor"` stops with an error that names the new type.

## Consequences and Tradeoffs

- A script that calls the `harbor` binary must call `remora`.
- The app repositories keep their old names until Rihoj renames them. GitHub redirects the old addresses.
- Older records, dated notes and closed issues keep the old names.
- Pteropod and Wrasse start with a silent letter, so people will misread them.
- The checks are a screen, not a clearance. `docs/names.md` says what was checked.

## Related

- Issue #28, `docs/names.md`, `docs/commands/hadal.md`
- ADR-001 (repo per app), ADR-003 (app ids and prefixes), ADR-007 (command versions), ADR-011 (crate names), ADR-025 (the asset browser)
- BDR-013 in `AbyssinianSystems/AbyssinianSystems`
