# ADR-051: Settings Live in One File, and a Workflow's Device Lasts for Its Run

Status: Approved
Date: 2026-12-23
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-049 made the GPU or CPU choice one setting in the shell, saved with the user's settings and overridable by a workflow for its run. Hadal had no settings file and no idea of a run's own setting. ADR-047 also left open what a headless run uses when nothing is set.

Options for the headless default:

| Option | For | Against |
| --- | --- | --- |
| The CPU | A workflow gives the same file on every machine | Slower until the user chooses a GPU |
| Automatic, as in the window | Fast from the start | Output can differ slightly from machine to machine |

## Decision

- User settings are in `settings.toml` in the config folder, next to `layout.toml`. Each setting has its own table; the first is `[device]`, with `use` (`auto`, `cpu` or a device's id) and an optional `threads`.
- Saving keeps the tables it does not know. A file that cannot be read is reported, the default is used, and saving is refused, so Hadal never overwrites a file someone has to repair.
- `device.use` lasts for the run unless `save = true`. The settings page always saves. A run is one command file, one `hadal serve` connection, or the window until it closes. Tide starts one shell per build, so a workflow's choice ends with that build.
- With nothing saved, headless runs use the CPU and the window uses Automatic. A saved choice applies to both.
- A saved device this machine lacks stays saved. Engines use what Automatic picks, and the status bar says so.
- The rules for leaving a GPU (lost, not back after a restart, two crashes) are in `port_harness::device_client`, for every port.
- Tide's cache key names the device and driver each engine runs on, because devices may give slightly different pixels (ADR-048).
- These commands are additive: the `hadal` command set goes to version 2, and files pinned at 1 still run.

## Consequences and Tradeoffs

- The same workflow can run on the CPU on one machine and a GPU on another, if one user saved a choice. A workflow that must not differ sets the device itself.
- The cache key has the device the setting gives before the run. A `device.use` step is in the key as its text, so `auto` there does not rerun after a new GPU is fitted.
- Changing device sends every open document to its engine again. Two `hadal serve` connections with different devices do this on every switch.
- Comments in `settings.toml` are lost on save.

## Open Questions

- Whether the window itself should follow the setting (from ADR-049).

## Related

- ADR-047 (its question on the headless default is settled here), ADR-049 (one setting), ADR-048 (raster port), ADR-028 (cache key), ADR-007 (command set versions), ADR-004 (folders)
- Issue #203
