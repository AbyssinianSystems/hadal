# ADR-049: The GPU or CPU Choice Is One Setting in the Shell

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-047 lets the user choose where Cuttle's engine runs: Automatic, a named GPU, or the CPU. Photo, video, motion and 3D apps will need the same choice. If each app had its own, the user would set it once per app, and each port would describe devices in its own way.

| Option | For | Against |
| --- | --- | --- |
| A setting per app | Each app can differ | Set again in every app; the same work done many times |
| One setting in the shell | Set once; every app has it from the start | Every engine must accept the shared choice |

Rihoj chose the second on 2026-12-22.

## Decision

- The shell owns the device setting, and it applies to every app and engine that supports a choice. No app has its own control for it.
- The choices are those in ADR-047: Automatic, a named GPU, or the CPU, with the processor and thread count.
- It is a typed command owned by the shell, and it is saved with the user's settings, not in documents or recipes.
- The device types (what a device is, and what was chosen) and the list, use and lost messages are shared by all ports, not defined per port.
- An engine that cannot use the chosen device falls back to the CPU, and the status bar says which engine and why.
- An engine with no device support ignores the setting, and the settings page says so.

## Consequences and Tradeoffs

- A new app gets the choice by building its port on the shared types.
- One app cannot run on another device than the rest. Add a per-app override only if someone needs it.
- Hadal has no settings page or settings file yet, so this is the first thing in it.
- Workflow files can set the device for a run. That does not change the saved setting.

## Open Questions

- Whether the window itself, which iced draws, should follow the setting. It picks its own GPU today, and changing that needs a restart.

## Related

- ADR-003 (command groups the shell owns), ADR-014 (sandbox), ADR-047 (own raster engine)
- Issue #198
