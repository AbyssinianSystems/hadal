# Paint with a pen (beta)

On Windows, Hadal can read a pen's pressure, tilt, rotation and eraser end while you paint in Tyrian.

**This is a beta. Expect bugs, or that it does not work at all.** It was built with a simulated pen. Nobody has tried it with a real pen or tablet yet. On Linux and macOS there is no pen input so far.

```hadal-guide
hadal {
  required_commands {
    hadal = 9
  }
}
```

## Check that it is on

Open the settings with {{shortcut settings.open}}. "Pen (beta)" says whether Hadal is listening for a pen, and why if it is not.

```hadal-step
command "settings.open" {}
capture "settings" {}
```

"Turn pen off" makes Hadal leave pens alone. The choice is kept for the next start.

## Make a brush react

A new brush ignores pressure, so every stroke is equally thick. To change that:

1. Take the brush with {{shortcut tool.brush}}.
2. In the Brush panel, press the button after "Size".
3. Add "Pressure (pen, beta)".

Now the line is as thick as you press. Other settings, such as opacity, work the same way, and so do tilt, tilt direction and rotation.

With the brush or the eraser in hand, the eraser end always erases. While you hold <kbd>Space</kbd>, or with another tool, the pen does nothing on the canvas. Outside the canvas, a pen does what a finger does.
