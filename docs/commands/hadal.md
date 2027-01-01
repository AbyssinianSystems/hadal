# Command set `hadal`

Versions of the shell's own commands, newest first. A bump is a planned change: ADR-007, "Bumping a version", says what counts as one, and its pull request adds a line here with the class (additive, behaviour-change or breaking) and what the upgrade step does. `hadal commands` lists the commands.

| Version | Class | Change |
| --- | --- | --- |
| 10 | additive | `tool.select_rectangle`, `tool.select_ellipse`, `tool.lasso` and `tool.polygon_lasso`: a drag, or clicks, on the canvas select with the app's own commands. Nothing to upgrade. |
| 9 | additive | `pen.use`: whether the window reads pens itself, a beta. Nothing to upgrade. |
| 8 | additive | `file.export` takes a `quality` and a `background`, for the formats that have them. Nothing to upgrade. |
| 7 | additive | `tool.crop`: a drag on the canvas marks a rectangle, and Enter crops to it with the app's own command. Nothing to upgrade. |
| 6 | additive | `tool.hand`, `tool.brush` and `tool.eraser`: what a drag on the canvas does. Nothing to upgrade. |
| 5 | additive | `doc.close` and `doc.close_others`, which name their document by tab. Nothing to upgrade. |
| 4 | additive | `file.save`, `file.save_as`, `doc.recover` and `doc.discard_recovery`; `file.open` also opens Hadal documents (ADR-056). Nothing to upgrade. |
| 3 | breaking | The asset browser is called Remora: `harbor.*` is now `remora.*`, and the panel id `harbor` in `layout.*` is now `remora` (ADR-055). The upgrade renames both, so older files run as before. |
| 2 | additive | `device.list`, `device.use`, `settings.open` and `settings.close` (ADR-051). Nothing to upgrade: files pinned at 1 run as before. |
| 1 | | The first version. |
