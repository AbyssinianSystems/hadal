# ADR-053: HDR PNGs Open Clipped to sRGB in 0.1

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

A PNG can say through its cICP chunk that it is HDR (a PQ or HLG curve). Such a file holds values brighter than the white of an ordinary (SDR) image. The canvas cannot show them: it draws 8-bit sRGB tiles, and wgpu 27 has no setting for an HDR window. ADR-043 left open what 0.1 does with these files.

| Option | For | Against |
| --- | --- | --- |
| Clip to sRGB, with a notice | Normal tones are right; the file opens | Highlights show as flat white |
| Tone map (squeeze the highlights into range) | Highlight detail shows | The image no longer matches its values, and a curve has to be chosen |
| Refuse the file | Nothing is shown wrong | The file cannot be used at all |

## Decision

- An HDR PNG opens. On screen, everything brighter than SDR white is clipped, and the status line says so.
- SDR white is 203 nits (ITU-R BT.2408).
- As ADR-043 says, only the display is clipped. The file's pixel values and colour data are kept.

## Consequences and Tradeoffs

- Highlight detail cannot be judged on screen in 0.1.
- Only cICP is recognised as HDR. An HDR image tagged with an ICC profile alone is shown through that profile, with no notice.

## Open Questions

- Whether to offer tone mapping as a view option.
- When the canvas shows HDR. The 0.2 work (#180) covers wide gamut only.

## Related

- ADR-043 (colour pipeline scope), whose open question on HDR PNGs this settles
- Issue #172, and `docs/design-image-port.md`, "Colour"
