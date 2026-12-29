# Open, edit, undo, export

This guide takes one image from file to file: open it, make two edits, take one back, save your work, and export the result.

```hadal-guide
hadal {
  required_commands {
    hadal = 4
    stub  = 1
  }
}

project {
  files = ["../../examples/stub/photo.hstb"]
}
```

## Open a file

Choose {{menu file.open}} or press {{shortcut file.open}}, and pick `photo.hstb`. The image opens in a tab, scaled to fit the canvas.

```hadal-step
command "file.open" {
  path = "photo.hstb"
}
capture "open" {}
```

## Invert the colours

Choose {{menu stub.invert}} or press {{shortcut stub.invert}}.

```hadal-step
command "stub.invert" {}
capture "invert" {
  menu    = "Image"
  outline = "Invert"
}
```

## Add a tint

Pick a colour in the Properties panel, or type one, such as `ff8800` (a `#` in front is fine too), and press **Set**. Both run {{command stub.set_tint}}.

```hadal-step
command "stub.set_tint" {
  color = "#ff8800"
}
capture "tint" {
  outline = "Set"
}
```

## Undo and redo

The History panel lists every edit, oldest first. Choose {{menu history.undo}} or press {{shortcut history.undo}} to take back the last one. The tint goes, and its row in the panel dims.

```hadal-step
command "history.undo" {}
capture "undo" {
  crop = "history"
}
```

{{menu history.redo}}, or {{shortcut history.redo}}, puts it back.

```hadal-step
command "history.redo" {}
capture "redo" {
  crop = "history"
}
```

## Save your work

Choose {{menu file.save_as}} or press {{shortcut file.save_as}}. This writes a Hadal document, which holds the image, your edits and their undo history. Open it later and you can still undo. `photo.hstb` does not change, and the tab goes on as the new document.

```hadal-step
command "file.save_as" {
  path = "photo.hstubdoc"
}
capture "save" {}
```

From here {{menu file.save}}, or {{shortcut file.save}}, saves to the same document. A dot after the name in the tab marks edits that are not saved, and Hadal asks before it closes a document that has any. If Hadal crashes, the next start offers them back.

## Export the result

Choose {{menu file.export}} or press {{shortcut file.export}}, and name the new file. The export has your edits applied; `photo.hstb` does not change.

```hadal-step
command "file.export" {
  path = "photo-tinted.hstb"
}
capture "export" {}
```
