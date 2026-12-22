# SPDX-FileCopyrightText: 2026 Abyssinian Systems
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The Phase 0c gate as a workflow: stub files that land in a watch folder are inverted, tinted and
# exported, and only a file that meets the policy reaches `out/watched`. From the repo root:
#   mkdir -p out/drop
#   tide queue watch examples/workflows/watch.tide.hcl
#   tide queue run -watch
# then copy `examples/stub/photo.hstb` into `out/drop`, and see `tide queue list`.

hadal {
  required_commands {
    stub = 1
  }
}

variable "drop" { default = "../../out/drop" }
variable "out" { default = "../../out/watched" }

source "watch" "drop" {
  path = var.drop
  glob = "*.hstb"
}

build "watched" {
  sources = ["source.watch.drop"]

  step "stub" "invert" {
    command "stub.invert" {}
  }

  step "stub" "warm" {
    command "stub.set_tint" {
      color = "#ff8800"
    }
  }

  post-processor "export" {
    path   = "${var.out}/${input.stem}.hstb"
    policy = ["web_safe"]
  }
}

policy "web_safe" {
  rule "max_width" {
    condition = output.width <= 2048
    message   = "at most 2048 wide"
  }
}
