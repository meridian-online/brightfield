#!/usr/bin/env bash
# Check that vendor/libduckdb-sys is crates.io's libduckdb-sys 1.20001.0 with
# Brightfield's two changes and nothing else.
#
#   scripts/check-vendored-libduckdb-sys.sh
#
# Cargo.lock records no checksum for a path dependency, so once the crate is
# vendored nothing in Cargo checks its bytes. This does: it takes the
# published crate (downloaded once, then kept in the target directory), checks the archive against the sha256 crates.io's index
# records for it (the checksum Cargo.lock carried before the crate was
# vendored), unpacks it, applies Brightfield's change
# (vendor/libduckdb-sys/BRIGHTFIELD.patch) to the files it changes, and compares
# every file byte for byte. The files Brightfield added are listed below; any
# other difference fails, including an edit to a changed file that the patch
# does not record, and so does a listed file that is no longer there. A
# deliberate change to a file the patch changes moves the patch with it, so the
# change is always a diff a reviewer reads.
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

CRATE="libduckdb-sys"
VERSION="1.20001.0"
CRATE_SHA256="d1c27e11ec482b43f1e55c782835ec441b3f188a065bfa0d8962b1ba678711ed"
# Changed, by BRIGHTFIELD.patch: build.rs, build_bundled_cc.rs, Cargo.toml, src/lib.rs. Added:
# managed_linked.rs, bundled_cache.rs, BRIGHTFIELD.md and the patch itself. Left out: .cargo-ok,
# Cargo's unpack marker.
CHANGED="build.rs build_bundled_cc.rs Cargo.toml src/lib.rs"
ADDED="managed_linked.rs bundled_cache.rs BRIGHTFIELD.md BRIGHTFIELD.patch"
LEFT_OUT=".cargo-ok"

source "${HERE}/lib/check-vendored-crate.sh"
