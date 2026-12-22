# SPDX-FileCopyrightText: 2026 Abyssinian Systems
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A command file: the same commands the GUI runs, in order. Paths are relative to this file.
# photo.hstb is a 192x128 stub file (gradient, a blue disc, a transparent right edge); the stub
# engine renders it out of process.
#   hadal run examples/stub/edit.hcl          (headless, no window)
#   hadal --run examples/stub/edit.hcl        (GUI, then keep working)

# The version of each command set these commands were written for. `hadal commands` prints them.
hadal {
  required_commands {
    hadal = 1
    stub  = 1
  }
}

command "file.open" {
  path = "photo.hstb"
}

command "stub.invert" {}

command "stub.set_tint" {
  color = "#ff8800"
}

command "view.zoom_in" {}

command "file.export" {
  path = "../../out/stub/photo.out.hstb"
}

command "history.export_recipe" {
  path = "../../out/stub/photo.recipe.hcl"
}
