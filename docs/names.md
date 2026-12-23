# Names

The single list of product names. Other docs should link here instead of repeating the list.

Chosen by Rihoj on 2026-12-22 (ADR-055, which lists the old names). Theme: the deep ocean. "Hadal" is the deepest ocean zone, below the abyssal zone.

## Suite

| Name | What it is | Why |
| --- | --- | --- |
| Hadal | The suite (replaces Creative Cloud) | Deepest ocean zone; one word; no clash with other Abyssinian Systems products |

## Apps

| Name | Product | Replaces | Why |
| --- | --- | --- | --- |
| Tyrian | Raster editor (Paint folded in) | Photoshop, Fresco | Tyrian purple, the dye made from sea snails |
| Dragonfish | Photo library and RAW | Lightroom Classic | Deep-sea fish that makes its own light |
| Wrasse | PDF tool | Acrobat Pro | Cleaner wrasse pick other fish clean |
| Ammonite | Vector editor (Quick design folded in) | Illustrator, Express | Logarithmic spiral; pure curves |
| Moray | Video editor | Premiere Pro | Long, ribbon-like body, like a timeline |
| Humpback | Audio editor | Audition | The whale known for its song |
| Baleen | Page layout (Story editor folded in) | InDesign, InCopy | Rows of parallel plates, like columns |
| Cerata | UI design | XD | A sea slug's fans: one part repeated at different sizes |
| Velella | Motion and compositing | After Effects | Small sail-bearing animal moved by the wind |
| Salp | 2D animation (Performance animation folded in) | Animate, Character Animator | Chains of near-identical clear bodies, like frames |
| Pteropod | 3D texture paint | Substance 3D Painter | Sea butterflies with ridged, coiled shells |
| Diatom | Material graph | Substance 3D Designer | Intricate glass lattices; procedural patterns |
| Trench | 3D staging | Dimension | The deep stage |

## Shell services

| Name | Service | Replaces | Why |
| --- | --- | --- | --- |
| Remora | Asset browser; CLI `remora` | Bridge | Rides along with every app |
| Tide | Workflow engine and export queue; CLI `tide plan`, `tide build`; workflow files are tide files | Media Encoder | Movement on a schedule |
| (unnamed) | Font manager | Adobe Fonts | |
| (unnamed) | Generative service | Firefly | |

## Checks

Screened 2026-12-23: domains, crates.io, Homebrew, Flathub, GitHub and trademarks. It is a screen, not a clearance.

- Not finished: trademarks outside the US for Humpback, Remora, Diatom and Trench, and winget for the new names.
- Crates are `abyss-hadal-<name>` (ADR-011), so a taken bare crate name does not matter.

## Rules

- A new name needs a domain, package registry (crates.io, Flathub, Homebrew, winget) and trademark check before Rihoj picks it.
- Do not use "AbyssForge": it is a separate existing Abyssinian Systems project (Go abuse-signal scoring service).
- Do not use "CS" or "Creative Suite": Adobe used that name for its suite.
- Cut products have no names: Web editor (Dreamweaver) and Structured docs (FrameMaker).
