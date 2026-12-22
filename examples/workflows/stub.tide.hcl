# SPDX-FileCopyrightText: 2026 Abyssinian Systems
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Tide workflow v0 for the stub app: every stub file in a folder is inverted, tinted and
# exported, through a headless shell and the out-of-process stub engine.
#   tide plan  examples/workflows/stub.tide.hcl
#   tide build examples/workflows/stub.tide.hcl
# Step commands are the same `command` blocks as command files and recipes: the same commands
# the GUI runs.

hadal {
  required_commands {
    stub = 1
  }
}

variable "input" { default = "../stub" }
variable "out" { default = "../../out/workflows" }

source "folder" "stubs" {
  path = var.input
  glob = "*.hstb"
}

build "invert_and_tint" {
  sources = ["source.folder.stubs"]

  step "stub" "invert" {
    command "stub.invert" {}
  }

  step "stub" "warm" {
    command "stub.set_tint" {
      color = "#ff8800"
    }
    on_failure {
      restart {
        attempts = 2
      }
    }
  }

  post-processor "export" {
    path = "${var.out}/${input.stem}.hstb"
  }

  post-processor "checksum" {}
}
