# SPDX-FileCopyrightText: 2026 Abyssinian Systems
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A command file: the same commands the GUI runs, in order. Paths are relative to this file.
# photo.hstb is a 192x128 stub file (gradient, a blue disc, a transparent right edge); the stub
# engine renders it out of process.
#   hadal run examples/stub/edit.hcl          (headless, no window)
#   hadal --run examples/stub/edit.hcl        (GUI, then keep working)

command "file.open" {
  version = 1
  path    = "photo.hstb"
}

command "stub.invert" {
  version = 1
}

command "stub.set_tint" {
  version = 1
  color   = "#ff8800"
}

command "view.zoom_in" {
  version = 1
}

command "file.export" {
  version = 1
  path    = "../../out/stub/photo.out.hstb"
}

command "history.export_recipe" {
  version = 1
  path    = "../../out/stub/photo.recipe.hcl"
}
