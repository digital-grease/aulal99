#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Builds the programs and packs them with the files from this folder, as
# target/archive/aulal99-v0.1.0-x86_64-linux.tar.gz with a checksum beside it.
# The paths inside are those of the repository, so the README fits both.
set -eu
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
name="aulal99-v$version-$(uname -m)-linux"

cargo build --release --locked --workspace

work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
mkdir "$work/$name" "$work/$name/packaging"
cp target/release/aulal99 target/release/aulal99-app target/release/aulal99-taps "$work/$name"
cp README.md LICENSE "$work/$name"
cp -r LICENSES docs "$work/$name"
cp packaging/70-aulal99.* packaging/aulal99.* "$work/$name/packaging"

# Cargo installs to ~/.cargo/bin. The README puts the programs of a release in ~/.local/bin.
service="$work/$name/packaging/aulal99.service"
sed -i 's|%h/\.cargo/bin/|%h/.local/bin/|' "$service"
grep -q '^ExecStart=%h/\.local/bin/aulal99 service$' "$service"

mkdir -p target/archive
tar -C "$work" --owner=0 --group=0 -czf "target/archive/$name.tar.gz" "$name"
cd target/archive
sha256sum "$name.tar.gz" > "$name.tar.gz.sha256"
echo "target/archive/$name.tar.gz"
