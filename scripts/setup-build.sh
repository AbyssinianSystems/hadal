#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Abyssinian Systems
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Installs what a release build needs on a GitHub runner. The shared build workflow runs it before it
# compiles anything (ADR-064). No software Vulkan: ci.yml runs the GPU tests of the same commit.
set -euo pipefail

if [ "$(uname -s)" = Linux ]; then
  sudo apt-get update
  sudo apt-get install -y --no-install-recommends pkg-config libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev
fi
