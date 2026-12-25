<!--
SPDX-FileCopyrightText: 2026 Abyssinian Systems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Shared component states

Generated from `assets/tokens/dark.toml` by `cargo run -p design-components --example catalogue > docs/component-states.md`. Do not edit by hand: a test fails when this file and the code disagree.

Each row is one part of one component state, named by the token it comes from. Text contrast is the WCAG ratio of text against fill (against the panel surface, `surface.1`, where the fill is none, or for a label beside the control); disabled states are exempt.

## button

### button.primary.default

| Part | Value |
| --- | --- |
| fill | accent `#5B9BFF` |
| text | text.on-accent `#0B1220` |
| border | none |
| radius | 4 px |
| text contrast | 6.8:1 |

### button.primary.hover

| Part | Value |
| --- | --- |
| fill | accent.hover `#79AEFF` |
| text | text.on-accent `#0B1220` |
| border | none |
| radius | 4 px |
| text contrast | 8.3:1 |

### button.primary.pressed

| Part | Value |
| --- | --- |
| fill | accent.pressed `#3F7FE6` |
| text | text.on-accent `#0B1220` |
| border | none |
| radius | 4 px |
| text contrast | 4.8:1 |

### button.primary.focus

| Part | Value |
| --- | --- |
| fill | accent `#5B9BFF` |
| text | text.on-accent `#0B1220` |
| border | none |
| radius | 4 px |
| ring | accent `#5B9BFF` |
| ring width | 2 px |
| ring offset | 2 px |
| text contrast | 6.8:1 |

### button.primary.disabled

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| text | text.muted `#868C94` |
| border | none |
| radius | 4 px |
| text contrast | 4.0:1 |

### button.secondary.default

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | border.strong `#40454D` |
| radius | 4 px |
| text contrast | 11.2:1 |

### button.secondary.hover

| Part | Value |
| --- | --- |
| fill | control.hover `#343941` |
| text | text.primary `#E8EAED` |
| border | border.hover `#4A5059` |
| radius | 4 px |
| text contrast | 9.6:1 |

### button.secondary.pressed

| Part | Value |
| --- | --- |
| fill | surface.2 `#22252A` |
| text | text.primary `#E8EAED` |
| border | border.strong `#40454D` |
| radius | 4 px |
| text contrast | 12.8:1 |

### button.secondary.focus

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | border.strong `#40454D` |
| radius | 4 px |
| ring | accent `#5B9BFF` |
| ring width | 2 px |
| ring offset | 2 px |
| text contrast | 11.2:1 |

### button.secondary.disabled

| Part | Value |
| --- | --- |
| fill | surface.1 `#1A1C20` |
| text | text.muted `#868C94` |
| border | border.subtle `#2E3238` |
| radius | 4 px |
| text contrast | 5.0:1 |

### button.ghost.default

| Part | Value |
| --- | --- |
| fill | none |
| text | text.primary `#E8EAED` |
| border | none |
| radius | 4 px |
| text contrast | 14.2:1 |

### button.ghost.hover

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | none |
| radius | 4 px |
| text contrast | 11.2:1 |

### button.ghost.pressed

| Part | Value |
| --- | --- |
| fill | surface.2 `#22252A` |
| text | text.primary `#E8EAED` |
| border | none |
| radius | 4 px |
| text contrast | 12.8:1 |

### button.ghost.focus

| Part | Value |
| --- | --- |
| fill | none |
| text | text.primary `#E8EAED` |
| border | none |
| radius | 4 px |
| ring | accent `#5B9BFF` |
| ring width | 2 px |
| ring offset | 2 px |
| text contrast | 14.2:1 |

### button.ghost.disabled

| Part | Value |
| --- | --- |
| fill | none |
| text | text.muted `#868C94` |
| border | none |
| radius | 4 px |
| text contrast | 5.0:1 |

## step

### step.pending

| Part | Value |
| --- | --- |
| dot | text.muted `#868C94` |
| dot size | 10 px |
| name | text.primary `#E8EAED` |
| note | text.secondary `#A4A9B0` |

### step.planned

| Part | Value |
| --- | --- |
| dot | text.secondary `#A4A9B0` |
| dot size | 10 px |
| name | text.primary `#E8EAED` |
| note | text.secondary `#A4A9B0` |

### step.running

| Part | Value |
| --- | --- |
| dot | accent `#5B9BFF` |
| dot size | 10 px |
| name | text.primary `#E8EAED` |
| note | text.secondary `#A4A9B0` |

### step.waiting

| Part | Value |
| --- | --- |
| dot | status.warn `#F2B84B` |
| dot size | 10 px |
| name | text.primary `#E8EAED` |
| note | text.secondary `#A4A9B0` |

### step.complete

| Part | Value |
| --- | --- |
| dot | status.ok `#4CC38A` |
| dot size | 10 px |
| name | text.primary `#E8EAED` |
| note | text.secondary `#A4A9B0` |

### step.cached

| Part | Value |
| --- | --- |
| dot | status.cached `#9A8CFF` |
| dot size | 10 px |
| name | text.primary `#E8EAED` |
| note | text.secondary `#A4A9B0` |

### step.failed

| Part | Value |
| --- | --- |
| dot | status.error `#F27272` |
| dot size | 10 px |
| name | text.primary `#E8EAED` |
| note | text.secondary `#A4A9B0` |

## number-field

### number-field.default

| Part | Value |
| --- | --- |
| label | text.secondary `#A4A9B0` |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | border.strong `#40454D` |
| radius | 4 px |
| unit | text.muted `#868C94` |
| note | text.muted `#868C94` |
| height | 28 px |
| text contrast | 7.2:1 |

### number-field.focused

| Part | Value |
| --- | --- |
| label | text.secondary `#A4A9B0` |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | accent `#5B9BFF` |
| radius | 4 px |
| ring | focus.glow `#5B9BFF59` |
| ring width | 2 px |
| ring offset | 0 px |
| unit | text.muted `#868C94` |
| note | text.secondary `#A4A9B0` |
| height | 28 px |
| text contrast | 7.2:1 |

### number-field.invalid

| Part | Value |
| --- | --- |
| label | text.secondary `#A4A9B0` |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | status.error `#F27272` |
| radius | 4 px |
| unit | text.muted `#868C94` |
| note | status.error `#F27272` |
| height | 28 px |
| text contrast | 7.2:1 |

## layer-row

### layer-row.default

| Part | Value |
| --- | --- |
| fill | none |
| text | text.primary `#E8EAED` |
| border | none |
| radius | 4 px |
| meta | text.secondary `#A4A9B0` |
| thumb border | border.strong `#40454D` |
| thumb opacity | 1 |
| height | 36 px |
| text contrast | 14.2:1 |

### layer-row.hover

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | none |
| radius | 4 px |
| meta | text.secondary `#A4A9B0` |
| thumb border | border.strong `#40454D` |
| thumb opacity | 1 |
| height | 36 px |
| text contrast | 11.2:1 |

### layer-row.selected

| Part | Value |
| --- | --- |
| fill | selection.bg `#1E3A66` |
| text | text.primary `#E8EAED` |
| border | none |
| radius | 4 px |
| meta | text.secondary `#A4A9B0` |
| thumb border | border.strong `#40454D` |
| thumb opacity | 1 |
| height | 36 px |
| text contrast | 9.4:1 |

### layer-row.hidden

| Part | Value |
| --- | --- |
| fill | none |
| text | text.muted `#868C94` |
| border | none |
| radius | 4 px |
| meta | text.secondary `#A4A9B0` |
| thumb border | border.strong `#40454D` |
| thumb opacity | 0.4 |
| height | 36 px |
| text contrast | 5.0:1 |

## colour-picker

### colour-picker

| Part | Value |
| --- | --- |
| sv width | 150 px |
| sv height | 120 px |
| wheel size | 120 px |
| hue width | 14 px |
| radius | 4 px |
| marker | text.primary `#E8EAED` |
| marker edge | bg.app `#121316` |
| marker size | 10 px |
| swatch border | border.strong `#40454D` |
| swatch height | 36 px |
| hex fill | surface.3 `#2B2F35` |
| hex border | border.strong `#40454D` |
| note | text.muted `#868C94` |

## graph-editor

### graph-editor

| Part | Value |
| --- | --- |
| width | 150 px |
| height | 120 px |
| row height | 14 px |
| fill | surface.2 `#22252A` |
| border | border.strong `#40454D` |
| radius | 4 px |
| grid | border.subtle `#2E3238` |
| histogram | border.hover `#4A5059` |
| line | text.primary `#E8EAED` |
| line width | 1.5 px |
| handle | text.primary `#E8EAED` |
| handle active | accent `#5B9BFF` |
| handle edge | bg.app `#121316` |
| handle size | 10 px |

## select

### select.closed

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | border.strong `#40454D` |
| radius | 4 px |
| handle | text.secondary `#A4A9B0` |
| height | 28 px |
| text contrast | 11.2:1 |

### select.hover

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | border.hover `#4A5059` |
| radius | 4 px |
| handle | text.secondary `#A4A9B0` |
| height | 28 px |
| text contrast | 11.2:1 |

### select.open

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| text | text.primary `#E8EAED` |
| border | accent `#5B9BFF` |
| radius | 4 px |
| handle | text.secondary `#A4A9B0` |
| height | 28 px |
| text contrast | 11.2:1 |

## panel

### panel

| Part | Value |
| --- | --- |
| fill | surface.2 `#22252A` |
| text | text.primary `#E8EAED` |
| border | border.strong `#40454D` |
| radius | 6 px |
| shadow | elevation.float.shadow `#00000073` |
| shadow y | 8 px |
| shadow blur | 24 px |
| text contrast | 12.8:1 |

## menu-item

### menu-item.idle

| Part | Value |
| --- | --- |
| fill | none |
| text | text.secondary `#A4A9B0` |
| border | none |
| radius | 4 px |
| text contrast | 7.2:1 |

### menu-item.hover

| Part | Value |
| --- | --- |
| fill | selection.bg `#1E3A66` |
| text | text.primary `#E8EAED` |
| border | none |
| radius | 4 px |
| text contrast | 9.4:1 |

### menu-item.selected

| Part | Value |
| --- | --- |
| fill | selection.bg `#1E3A66` |
| text | text.primary `#E8EAED` |
| border | none |
| radius | 4 px |
| text contrast | 9.4:1 |

### menu-item.disabled

| Part | Value |
| --- | --- |
| fill | none |
| text | text.muted `#868C94` |
| border | none |
| radius | 4 px |
| text contrast | 5.0:1 |

## toggle

### toggle.on

| Part | Value |
| --- | --- |
| fill | accent `#5B9BFF` |
| label | text.primary `#E8EAED` |
| border | none |
| radius | 9 px |
| knob | text.on-accent `#0B1220` |
| width | 32 px |
| height | 18 px |
| knob size | 14 px |
| text contrast | 14.2:1 |

### toggle.off

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| label | text.secondary `#A4A9B0` |
| border | border.strong `#40454D` |
| radius | 9 px |
| knob | text.muted `#868C94` |
| width | 32 px |
| height | 18 px |
| knob size | 14 px |
| text contrast | 7.2:1 |

### toggle.disabled

| Part | Value |
| --- | --- |
| fill | surface.1 `#1A1C20` |
| label | text.muted `#868C94` |
| border | border.subtle `#2E3238` |
| radius | 9 px |
| knob | text.muted `#868C94` |
| width | 32 px |
| height | 18 px |
| knob size | 14 px |
| text contrast | 5.0:1 |

## checkbox

### checkbox.checked

| Part | Value |
| --- | --- |
| fill | accent `#5B9BFF` |
| label | text.primary `#E8EAED` |
| border | none |
| radius | 2 px |
| mark | text.on-accent `#0B1220` |
| size | 16 px |
| text contrast | 14.2:1 |

### checkbox.unchecked

| Part | Value |
| --- | --- |
| fill | surface.3 `#2B2F35` |
| label | text.primary `#E8EAED` |
| border | border.strong `#40454D` |
| radius | 2 px |
| mark | text.on-accent `#0B1220` |
| size | 16 px |
| text contrast | 14.2:1 |

### checkbox.disabled

| Part | Value |
| --- | --- |
| fill | surface.1 `#1A1C20` |
| label | text.muted `#868C94` |
| border | border.subtle `#2E3238` |
| radius | 2 px |
| mark | text.muted `#868C94` |
| size | 16 px |
| text contrast | 5.0:1 |

## tab

### tab.active

| Part | Value |
| --- | --- |
| text | text.primary `#E8EAED` |
| indicator | accent `#5B9BFF` |
| indicator width | 2 px |
| rule | border.subtle `#2E3238` |
| height | 30 px |
| text contrast | 14.2:1 |

### tab.idle

| Part | Value |
| --- | --- |
| text | text.secondary `#A4A9B0` |
| indicator | none |
| indicator width | none |
| rule | border.subtle `#2E3238` |
| height | 30 px |
| text contrast | 7.2:1 |

### tab.hover

| Part | Value |
| --- | --- |
| text | text.primary `#E8EAED` |
| indicator | none |
| indicator width | none |
| rule | border.subtle `#2E3238` |
| height | 30 px |
| text contrast | 14.2:1 |

## drop-target

### drop-target

| Part | Value |
| --- | --- |
| line | accent `#5B9BFF` |
| line width | 2 px |
| overlay | focus.glow `#5B9BFF59` |

## slider

### slider

| Part | Value |
| --- | --- |
| filled | accent `#5B9BFF` |
| rail | border.strong `#40454D` |
| rail height | 2 px |
| knob | text.primary `#E8EAED` |
| knob size | 14 px |

## tooltip

### tooltip

| Part | Value |
| --- | --- |
| fill | text.primary `#E8EAED` |
| text | bg.app `#121316` |
| border | none |
| radius | 4 px |
| meta | text.inverse-muted `#4A4F57` |
| text contrast | 15.4:1 |
