#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Abyssinian Systems
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Runs a release archive that is already unpacked, as a user would get it: every binary has to name
# the version and this checkout's commit, and hadal has to run a command file. No window opens, so
# Rihoj tries that by hand before approving. The shared build workflow runs this where the archive was
# built, and release.yml's `smoke` job runs it on a clean machine (ADR-064).
# Usage: scripts/check-archive.sh ARCHIVE VERSION FOLDER
set -euo pipefail
[ $# -eq 3 ] || { echo "usage: $0 ARCHIVE VERSION FOLDER" >&2; exit 2; }
version=$2
commit=$(git -C "$(dirname "$0")" rev-parse HEAD)
name=$(basename "$1")
name=${name%.zip}
name=${name%.tar.gz}

# On Windows FOLDER has backslashes, so from here on only names inside it are used.
cd "$3"
cd "$name"
for f in README.txt GPL-3.0-or-later.txt OFL-1.1.txt THIRD-PARTY-NOTICES.txt \
  hadal-adapter-stub.toml hadal-adapter-image.toml hadal-adapter-raster.toml; do
  test -s "$f" || { echo "the archive has no $f" >&2; exit 1; }
done
for b in hadal tide remora hadal-adapter-stub hadal-adapter-image hadal-adapter-raster; do
  line=$("./$b" --version)
  echo "$line"
  grep -qF " $version (commit $commit, " <<<"$line" || { echo "$b is not $version from $commit" >&2; exit 1; }
done
run=$(./hadal run examples/stub/edit.hcl)
echo "$run"
grep -q '^ok   file.export: Exported ' <<<"$run"
test -s out/stub/photo.out.hstb
