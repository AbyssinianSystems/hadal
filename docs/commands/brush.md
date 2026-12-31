# Command set `brush`

Versions of the brush commands (crate `brush-model`), newest first. A bump is a planned change: ADR-007, "Bumping a version", says what counts as one, and its pull request adds a line here with the class (additive, behaviour-change or breaking) and what the upgrade step does. The set is there when an app can paint: Tyrian (its `docs/commands/tyrian.md` says what it paints on).

| Version | Class | Change |
| --- | --- | --- |
| 2 | additive | `brush.mode` takes `inside`: paint that stays on what is there, so no pixel gets more or less see-through. A mask refuses it. Nothing to upgrade: files pinned at 1 run as before. |
| 1 | | The first version. |

How the window uses them:

- `tool.brush` (B) and `tool.eraser` (E) take the brush in hand, `tool.hand` (H) puts it away. There is one brush: the eraser is the same brush with `brush.mode` at `erase`, so it has the same size and settings.
- A left drag paints on the selected layer, or on its mask if that is picked in the Layers panel. The stroke shows while it is drawn, and becomes one `brush.stroke` when the button is let go. Escape gives it up.
- To pan with a painting tool in hand, drag with the middle button, or with Space held. The wheel zooms, also during a stroke.
- With a mouse every point has full pressure and no tilt, so drives on `pressure`, `tilt`, `tilt_direction` and `rotation` do not vary. A command file can give points any of them.
- Pen input is a **beta**, on Windows only: expect bugs, or that it does not work. No real pen has been tried. The crate `pen-input` reads pressure, tilt and rotation beside iced, which has none to give, and hands on every place of the pen, also those between two frames. The eraser end erases with the brush in hand and leaves its mode alone. A pen's points are stored in `brush.stroke` like any others.
- `pen.use` switches pen input off and on, as does the settings page. Off, or where a pen does not paint (another tool, Space held, a menu over the canvas, outside the canvas), iced gets the pen as touch.
- A stroke's images are copied into the document when it is painted, so the files can change or go (ADR-063). `history.export_recipe` writes them to a folder beside the recipe.
- In a command file, a relative image name in `brush.stroke` is relative to the file.
- Any command but a `view.*` one finishes the stroke first.
- The Brush panel, beside Properties, has a control for every setting and choice. Each runs its command when it is let go or Enter is pressed. `brush.use`, which takes a whole brush as text, has none: it is for command files. The button after a setting (`+`, or `~` and how many) opens its drives, each with its curve.
- Turning on Second tip in the panel runs `brush.second_tip` with size 0.5 and scatter 0.5, so that it shows at once. The command's own defaults stay size 1 and scatter 0.
- Mix like paint shows only where paint is see-through or wet. While the brush covers, the panel says to lower Opacity or raise Smudge.
