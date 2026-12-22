#!/usr/bin/env bash
# Check that vendor/winit is crates.io's winit 0.30.13 with Brightfield's one
# change and nothing else.
#
#   scripts/check-vendored-winit.sh
#
# Cargo.lock records no checksum for a path dependency, so once the crate is
# vendored nothing in Cargo checks its bytes. This does, as
# scripts/check-vendored-libduckdb-sys.sh does for that crate: it takes the
# published crate (downloaded once, then kept in the target directory), checks its sha256, applies vendor/winit/BRIGHTFIELD.patch,
# and requires every file to match byte for byte.
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

CRATE="winit"
VERSION="0.30.13"
# The checksum Cargo.lock carried before the crate was vendored.
CRATE_SHA256="a6755fa58a9f8350bd1e472d4c3fcc25f824ec358933bba33306d0b63df5978d"
CHANGED="src/platform_impl/macos/ffi.rs src/platform_impl/macos/window_delegate.rs"
ADDED="BRIGHTFIELD.md BRIGHTFIELD.patch"
# Cargo's unpack marker.
LEFT_OUT=".cargo-ok"

source "${HERE}/lib/check-vendored-crate.sh"
