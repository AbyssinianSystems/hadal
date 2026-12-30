#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Abyssinian Systems
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds Hadal for this machine and packs it as a release ships it, unsigned (ADR-032). The shared
# build workflow runs it on Linux, Windows (Git Bash) and macOS (ADR-064).
# Usage: scripts/package.sh TAG   (such as v0.3.0)
# The last line it prints is the archive's path, from the root of the repository.
set -euo pipefail
[ $# -eq 1 ] || { echo "usage: $0 TAG" >&2; exit 2; }
cd "$(dirname "$0")/.."

tag=$1
commit=$(git rev-parse HEAD)
case "$(rustc -vV | sed -n 's/^host: //p')" in
  x86_64-*-linux-gnu) platform=linux-x86_64 ext="" ;;
  x86_64-*-windows-*) platform=windows-x86_64 ext=.exe ;;
  aarch64-apple-darwin) platform=macos-arm64 ext="" ;;
  *) echo "no release is made for this machine" >&2; exit 1 ;;
esac
name="hadal-$tag-$platform"
rm -rf target/dist
out="target/dist/$name"
mkdir -p "$out"

# HADAL_COMMIT is compiled in: `--version`, the log's start line and crash reports show it. No debug
# info: with it the Linux binaries are about 10 times larger.
HADAL_COMMIT=$commit CARGO_PROFILE_RELEASE_DEBUG=none cargo build --release --locked \
  -p abyss-hadal-shell -p abyss-hadal-adapter-stub -p abyss-hadal-adapter-image \
  -p abyss-hadal-adapter-raster -p abyss-hadal-tide -p abyss-hadal-remora-cli

for b in hadal tide remora hadal-adapter-stub hadal-adapter-image hadal-adapter-raster; do
  cp "target/release/$b$ext" "$out/"
done
for a in stub image raster; do cp "crates/abyss-hadal-adapter-$a/$a.toml" "$out/hadal-adapter-$a.toml"; done
# From git, not from the folder: the tests that ran before this may have left files there.
git archive HEAD examples | tar -xf - -C "$out"
# Licence texts travel with the binaries: Hadal's own, the OFL-1.1 text for the fonts compiled in
# (gui/style.rs), and every linked crate's (issue #55).
cp LICENSES/GPL-3.0-or-later.txt LICENSES/OFL-1.1.txt "$out/"
python3 scripts/third-party-notices "$out/THIRD-PARTY-NOTICES.txt"

case "$platform" in
  linux-*)
    glibc=$(objdump -T "$out/hadal" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n 1)
    start="It needs glibc ${glibc#GLIBC_} or newer." ;;
  windows-*) start="SmartScreen may warn: choose More info, then Run anyway." ;;
  macos-*) start="Gatekeeper blocks it until you run: xattr -dr com.apple.quarantine ." ;;
esac
cat > "$out/README.txt" <<EOF
Hadal ${tag#v} for $platform, commit $commit.

Pre-alpha, for testing. Tyrian (raster) can open, layer and export images; no app is ready for real
work yet. Do not open untrusted files with it.
This build is unsigned. $start

Licence: GPL-3.0-or-later (GPL-3.0-or-later.txt). Other licences: THIRD-PARTY-NOTICES.txt and
OFL-1.1.txt. Source: https://github.com/AbyssinianSystems/hadal/tree/$commit
EOF

cd target/dist
case "$platform" in
  linux-*) archive=$name.tar.gz; tar -czf "$archive" --owner=0 --group=0 "$name" ;;
  # macOS has bsdtar. Without COPYFILE_DISABLE it adds a ._ file for each file with attributes.
  macos-*) archive=$name.tar.gz; COPYFILE_DISABLE=1 tar -czf "$archive" --uid 0 --gid 0 "$name" ;;
  windows-*) archive=$name.zip; 7z a -tzip "$archive" "$name" > /dev/null ;;
esac
echo "target/dist/$archive"
