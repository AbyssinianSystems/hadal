# SPDX-FileCopyrightText: 2026 Abyssinian Systems
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A step file (ADR-037): the commands of edit.hcl in steps, with a screenshot after each.
#   hadal --steps examples/stub/guide.steps.hcl --out out/guide

hadal {
  required_commands {
    hadal = 1
    stub  = 1
  }
}

# Copied into an empty project folder, where every step runs.
project {
  files = ["photo.hstb"]
}

step "Open a file" {
  command "file.open" {
    path = "photo.hstb"
  }
  capture "open" {}
}

step "Find a command" {
  capture "find" {
    crop    = "palette"
    palette = "invert"
    outline = "stub.invert"
  }
}

step "Invert it" {
  command "stub.invert" {}
  capture "invert" {
    menu    = "Image"
    outline = "Invert"
  }
}

step "Tint it" {
  command "stub.set_tint" {
    color = "#ff8800"
  }
  capture "tint" {
    crop    = "properties"
    outline = "Set"
  }
}

step "Zoom in" {
  command "view.zoom_in" {}
  capture "zoom" {
    crop = "canvas"
  }
}

step "Export the result and the recipe" {
  command "file.export" {
    path = "photo.out.hstb"
  }
  command "history.export_recipe" {
    path = "photo.recipe.hcl"
  }
  capture "export" {
    crop    = "history"
    outline = "Export recipe"
  }
}
