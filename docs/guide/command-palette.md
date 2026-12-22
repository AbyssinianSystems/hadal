# Command palette and shortcuts

Every action in Hadal is a command. The palette finds any of them by name, so you can work without knowing which menu a command is in.

```hadal-guide
hadal {
  required_commands {
    hadal = 1
    stub  = 1
  }
}

project {
  files = ["../../examples/stub/photo.hstb"]
}
```

## Open the palette

Press {{shortcut palette.open}}, or choose {{menu palette.open}}. Each row shows a command's name, its id and its shortcut if it has one. Commands that cannot run yet are dimmed: with no file open, there is nothing to export.

```hadal-step
capture "open" {
  palette = ""
}
```

Press {{shortcut palette.close}} to close it.

## Find a command

Open a file first, so that the editing commands can run. Then open the palette and type part of a name.

```hadal-step
command "file.open" {
  path = "photo.hstb"
}
capture "find" {
  crop    = "palette"
  palette = "invert"
  outline = "stub.invert"
}
```

## Run it

Press <kbd>Enter</kbd> to run the highlighted command. The palette closes and the image inverts.

```hadal-step
command "stub.invert" {}
capture "run" {}
```

## Learn the shortcut

The palette and the menus both show a command's shortcut, so next time you can skip them.

```hadal-step
capture "shortcuts" {
  menu = "View"
}
```

These work in every app:

| Command | Shortcut |
| --- | --- |
| {{command palette.open}} | {{shortcut palette.open}} |
| {{command file.open}} | {{shortcut file.open}} |
| {{command file.export}} | {{shortcut file.export}} |
| {{command history.undo}} | {{shortcut history.undo}} |
| {{command history.redo}} | {{shortcut history.redo}} |
| {{command view.fit}} | {{shortcut view.fit}} |
| {{command view.actual_size}} | {{shortcut view.actual_size}} |
| {{command doc.next}} | {{shortcut doc.next}} |
