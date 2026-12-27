#!/usr/bin/env python3
"""Write the third-party licence notices Brightfield's packages carry.

The Mac App Store bundle distributes code the full edition never ships: the
DuckDB library Meridian builds, with its extensions compiled in, the C
libraries those extensions link, GEOS and MariaDB Connector/C (libmariadb) as
libraries of their own, and FineType's Rust crates. The full edition's tarball
and disk image compile in Brightfield's Rust crates and the bundled DuckDB. Each
licence asks that its text, and its copyright notices, go with the code. This
script writes them into one directory, which scripts/package-store.sh copies to
Contents/Resources/licenses/ and scripts/package.sh writes to licenses/ (in
the tarball) and Contents/Resources/licenses/ (in Brightfield.app).

  notices.py managed OUT --duckdb-src DIR --duckdb-build DIR --lib-dir DIR
                         --finetype-src DIR --deny-config FILE
      what scripts/build-duckdb.sh built: the C libraries vcpkg built, GEOS's
      and libmariadb's licences and where their source is, DuckDB's licence and
      those of the code it and its extensions carry, FineType's licence, and
      the Rust crates compiled into the library and into FineType's command
      line, after cargo-deny holds those crates to Brightfield's own licence
      policy.

  notices.py rust OUT_FILE --manifest-path FILE --package NAME [--features F]
                           [--target TRIPLE] --title TEXT --home URL
      the Rust crates one package of a workspace compiles in for TRIPLE
      (aarch64-apple-darwin by default), with each crate's licence files, or,
      for a crate whose package carries none, the SPDX text of each licence
      its licence expression names.

  notices.py duckdb-bundled OUT --duckdb-release FILE [--with-cli] [--target TRIPLE]
      DuckDB's licence and the third-party C++ licences compiled into the full
      edition's bundled DuckDB (and, with --with-cli, the official DuckDB CLI
      for TRIPLE), copied from notices/duckdb/ after checking its commit against
      vendor/libduckdb-sys/.duckdb-release.

  notices.py index DIR [--edition store|full-app|full-tarball]
                       [--duckdb-cli VERSION] [--finetype TAG] [--target TRIPLE]
      write DIR/README.txt, which says what the directory holds.

It lives under scripts/duckdb-managed/ because the managed build calls it, so
a change to it, or to the licence texts beside it, rebuilds that build and its
notices with it (xtask/src/duckdb_stamp.rs).
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from typing import NoReturn

HERE = os.path.dirname(os.path.abspath(__file__))
SPDX_DIR = os.path.join(HERE, "spdx")
DUCKDB_BUNDLED_DIR = os.path.join(HERE, "duckdb")
# Licence files for code linked only by DuckDB's official CLI (not by
# libduckdb-sys's bundled amalgamation): linenoise on every platform, and
# jemalloc on Linux (DuckDB's macOS CLI does not link jemalloc).
DUCKDB_CLI_ONLY = {
    "tools/shell/linenoise/LICENSE",
}
DUCKDB_LINUX_CLI_ONLY = {
    "third_party/jemalloc/LICENSE",
}
TARGET = "aarch64-apple-darwin"

# The vcpkg ports the managed build installs, by what happens to them. A port
# that ships is compiled into libduckdb.dylib, or, for GEOS and libmariadb,
# beside it; a build tool runs only while the build does. A port in neither
# list stops the build, so a library whose licence nobody has read cannot reach
# the bundle.
SHIPPED_PORTS = {
    "curl": "curl",
    "expat": "MIT",
    "gdal": "MIT",
    "geos": "LGPL-2.1-only",
    "libjpeg-turbo": "IJG AND BSD-3-Clause",
    "liblzma": "0BSD",
    "libmariadb": "LGPL-2.1-or-later",
    "libpq": "PostgreSQL",
    "lz4": "BSD-2-Clause",
    "minizip-ng": "Zlib",
    "nlohmann-json": "MIT",
    "openssl": "Apache-2.0",
    "proj": "MIT",
    "roaring": "Apache-2.0 OR MIT",
    "sqlite3": "blessing (public domain)",
    "tiff": "libtiff",
    "zlib": "Zlib",
}
# Verified git commits for mariadb-connector-c release tags pinned by
# mysql_scanner's overlay portfile (keyed by (tag, archive_sha512)), so
# SOURCE.txt cites the exact commit and fails loudly if the overlay port moves.
LIBMARIADB_COMMITS = {
    (
        "v3.4.8",
        "7283ade71a80fb577558e36405621c51caf268ea96b501c9d98c1bb40c474e037a66fccca61a274b358ee2dbb5133e2458cb12dda3a349a3390ef40eb9f3c4b1",
    ): "46880b003653a000e9588bd73c8b1dd65088c686",
}
BUILD_TOOL_PORTS = {
    "pkgconf",
    "vcpkg-cmake",
    "vcpkg-cmake-config",
    "vcpkg-cmake-get-vars",
    "vcpkg-pkgconfig-get-modules",
    "vcpkg-tool-meson",
}

# Directories of DuckDB's source whose code the library does not carry: tests,
# benchmarks and their data, the TPC generators, extensions this build does
# not load, the build tree, and the Swift package.
DUCKDB_SKIP_DIRS = {
    ".git", "build", "test", "tests", "benchmark", "data", "catch", "imdb",
    "tpch", "tpcds", "delta", "demo_capi", "vcpkg_ports", "swift",
}
# Crates that vendor another project's C source below their top folder, with
# the licence files that source carries there. `licence_files` reads a crate's
# top folder only, so without these a crate such as libpostal-sys would be
# given generic licence text and lose the copyright notices its licences ask
# copies to carry. A file named here that is absent stops the build.
VENDORED_LICENCES = {
    "libpostal-sys": ["libpostal/LICENSE", "libpostal/src/sparkey/LICENSE"],
}
# Source files such a crate compiles whose copyright and permission notice is
# only the comment at their head, with no licence file of their own: libpostal
# builds utf8proc, klib and geohash into its library. The notice is copied from the
# comment. A file named here that is absent, or has no such comment, stops the
# build.
VENDORED_NOTICES = {
    "libpostal-sys": [
        "libpostal/src/utf8proc/utf8proc.c",
        "libpostal/src/klib/khash.h",
        "libpostal/src/klib/ksort.h",
        "libpostal/src/klib/kvec.h",
        "libpostal/src/klib/drand48.c",
        "libpostal/src/geohash/geohash.h",
    ],
}
LICENCE_FILE = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense)([.\-_].*)?$", re.I)


def fail(message) -> NoReturn:
    sys.exit(f"notices: {message}")


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read()


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)


# --- vcpkg ---------------------------------------------------------------------


def installed_ports(installed):
    """The ports vcpkg installed, {name: version}, from its install database.

    vcpkg keeps that database as vcpkg/status plus a record per change in
    vcpkg/updates/, and folds the records into status only when a later run
    loads it. So, as vcpkg does, status is read first and then each update in
    name order, a later paragraph for a package replacing an earlier one."""
    database = os.path.join(installed, "vcpkg")
    status = os.path.join(database, "status")
    if not os.path.isfile(status):
        fail(f"no vcpkg status database at {status}")
    files = [status]
    updates = os.path.join(database, "updates")
    if os.path.isdir(updates):
        files += [os.path.join(updates, f) for f in sorted(os.listdir(updates))]
    entries = {}
    for path in files:
        for block in read(path).split("\n\n"):
            fields = {}
            for line in block.splitlines():
                key, _, value = line.partition(": ")
                fields[key] = value
            if "Package" not in fields:
                continue
            key = (fields["Package"], fields.get("Architecture"), fields.get("Feature"))
            entries[key] = fields
    ports = {}
    for (name, _, feature), fields in entries.items():
        if feature is not None or fields.get("Status") != "install ok installed":
            continue
        version = fields.get("Version", "")
        if fields.get("Port-Version", "0") != "0":
            version += "#" + fields["Port-Version"]
        ports[name] = version
    if not ports:
        fail(f"vcpkg's database in {database} lists no installed port")
    return ports


def c_libraries(out, triplet_dir, ports):
    for name in sorted(ports):
        if name in BUILD_TOOL_PORTS or name in ("geos", "libmariadb"):
            continue
        if name not in SHIPPED_PORTS:
            fail(
                f"vcpkg installed the port {name}, which this script neither ships nor knows as a "
                "build tool: read its licence, then add it to SHIPPED_PORTS or BUILD_TOOL_PORTS"
            )
        copyright_file = os.path.join(triplet_dir, "share", name, "copyright")
        if not os.path.isfile(copyright_file):
            fail(f"vcpkg's port {name} left no licence file at {copyright_file}")
        header = (
            f"{name} {ports[name]}, compiled into libduckdb.dylib\n"
            f"Licence: {SHIPPED_PORTS[name]}\n"
            f"The text below is the licence file vcpkg's {name} port installs.\n\n"
        )
        write(os.path.join(out, "c-libraries", f"{name}.txt"), header + read(copyright_file))
    missing = sorted(set(SHIPPED_PORTS) - set(ports))
    if missing:
        fail(f"vcpkg did not install {', '.join(missing)}; take them out of SHIPPED_PORTS if the build no longer uses them")


# --- GEOS ----------------------------------------------------------------------


def cmake_arg(portfile, key):
    match = re.search(rf"\b{key}\s+\"?([^\s\")]+)\"?", portfile)
    return match.group(1) if match else None


def extension_commit(extensions_cmake, name):
    match = re.search(
        rf"duckdb_extension_load\({name}\b[^)]*?GIT_URL\s+(\S+)[^)]*?GIT_TAG\s+([0-9a-f]{{40}})",
        read(extensions_cmake),
        re.S,
    )
    if match is None:
        fail(f"no GIT_URL and GIT_TAG for {name} in {extensions_cmake}")
    return match.group(1), match.group(2)


def geos(out, duckdb_src, triplet_dir, lib_dir, ports, extensions_cmake, vcpkg_commit):
    """GEOS's licence, where its source is, and Meridian's offer of a copy.

    GEOS is LGPL-2.1, shipped beside libduckdb.dylib as a replaceable library
    alongside libmariadb (LGPL-2.1-or-later). Hugh ruled on 2026-11-26 that the
    Store build ships GEOS as its own replaceable library, with its licence
    text and an offer of its source.
    """
    if "geos" not in ports:
        fail("vcpkg installed no GEOS, which spatial needs")
    # The port spatial overlays on vcpkg's, which therefore is the one built.
    port_dir = os.path.join(duckdb_src, "extension", "external", "spatial", "vcpkg_ports", "geos")
    portfile_path = os.path.join(port_dir, "portfile.cmake")
    if not os.path.isfile(portfile_path):
        fail(f"no GEOS port at {port_dir}: the source offer below names spatial's overlay port, so read which port the build used and say so")
    port_version = json.loads(read(os.path.join(port_dir, "vcpkg.json")))["version"]
    if port_version != ports["geos"].split("#")[0]:
        fail(f"vcpkg installed GEOS {ports['geos']}, but spatial's overlay port is {port_version}")
    portfile = read(portfile_path)
    repo, ref = cmake_arg(portfile, "REPO"), cmake_arg(portfile, "REF")
    if repo != "libgeos/geos" or not ref or not re.fullmatch(r"[0-9a-f]{40}", ref):
        fail(f"spatial's GEOS port does not fetch libgeos/geos at a commit ({repo} {ref}); rewrite the source offer for it")
    patches_match = re.search(r"PATCHES((?:\s+[\w.\-]+\.patch)+)", portfile)
    patches = patches_match.group(1).split() if patches_match else []
    spatial_url, spatial_commit = extension_commit(extensions_cmake, "spatial")

    dest = os.path.join(out, "GEOS")
    copying = read(os.path.join(triplet_dir, "share", "geos", "copyright"))
    if "GNU LESSER GENERAL PUBLIC LICENSE" not in copying or "Version 2.1" not in copying:
        fail("GEOS's licence file is not the LGPL version 2.1; read it and rewrite this notice")
    write(os.path.join(dest, "COPYING"), copying)
    for patch in patches:
        source = os.path.join(port_dir, patch)
        if not os.path.isfile(source):
            fail(f"spatial's GEOS port names a patch it does not hold: {patch}")
        os.makedirs(os.path.join(dest, "patches"), exist_ok=True)
        shutil.copyfile(source, os.path.join(dest, "patches", patch))

    libraries = sorted(f for f in os.listdir(lib_dir) if f.startswith("libgeos") and f.endswith(".dylib"))
    if not libraries:
        fail(f"no GEOS library in {lib_dir}")
    patch_lines = (
        "".join(f"  patches/{p}\n" for p in patches)
        if patches
        else "  (none)\n"
    )
    write(
        os.path.join(dest, "SOURCE.txt"),
        f"""GEOS, the Geometry Engine Open Source
=====================================

This app carries GEOS, which DuckDB's spatial extension and GDAL use, as two
shared libraries of its own:

{"".join(f"  Contents/Frameworks/{lib}{chr(10)}" for lib in libraries)}
GEOS is free software, licensed under the GNU Lesser General Public License,
version 2.1 (LGPL-2.1). Its text is in COPYING, beside this file. The rest of
the app is not covered by that licence: it uses GEOS only through these
libraries, which you may replace with a GEOS of your own build. A replacement
has to keep GEOS's C API and the function geos_d2sfixed_buffered_n, which
DuckDB's spatial extension calls from GEOS's C++ library.

WHERE ITS SOURCE IS

The libraries were built from GEOS's source at commit

  https://github.com/libgeos/geos/tree/{ref}

with these changes applied, which DuckDB's spatial extension carries in its
GEOS port ({spatial_url}/tree/{spatial_commit}/vcpkg_ports/geos):

{patch_lines}
The patches are in this directory too. vcpkg
(https://github.com/microsoft/vcpkg at commit {vcpkg_commit}) built them, as
shared libraries, with the triplet in Brightfield's own source,
scripts/duckdb-managed/triplets/arm64-osx-brightfield.cmake
(https://github.com/meridian-online/brightfield).

OFFER OF THE SOURCE

For at least three years from the last day Meridian distributes this version
of Brightfield, Meridian will give anyone who asks a complete, machine-readable
copy of the source code of the GEOS in it, with the changes above, for no more
than the cost of making and sending the copy. Ask at
https://github.com/meridian-online/brightfield/issues.
""",
    )


def libmariadb(out, duckdb_src, triplet_dir, lib_dir, ports, extensions_cmake, vcpkg_commit):
    """MariaDB Connector/C's licence, where its source is, and Meridian's offer of a copy.

    libmariadb is LGPL-2.1-or-later, shipped beside libduckdb.dylib as its own
    replaceable library alongside GEOS.
    """
    if "libmariadb" not in ports:
        fail("vcpkg installed no libmariadb, which mysql_scanner needs")
    port_dir = os.path.join(
        duckdb_src, "extension", "external", "mysql_scanner", "vcpkg_ports", "libmariadb"
    )
    portfile_path = os.path.join(port_dir, "portfile.cmake")
    if not os.path.isfile(portfile_path):
        fail(
            f"no libmariadb port at {port_dir}: the source offer below names mysql_scanner's "
            "overlay port, so read which port the build used and say so"
        )
    meta = json.loads(read(os.path.join(port_dir, "vcpkg.json")))
    port_version = meta.get("version-semver") or meta.get("version")
    if port_version != ports["libmariadb"].split("#")[0]:
        fail(
            f"vcpkg installed libmariadb {ports['libmariadb']}, "
            f"but mysql_scanner's overlay port is {port_version}"
        )
    portfile = read(portfile_path)
    repo = cmake_arg(portfile, "REPO")
    raw_ref = cmake_arg(portfile, "REF")
    sha512 = cmake_arg(portfile, "SHA512")
    if repo != "mariadb-corporation/mariadb-connector-c" or not raw_ref:
        fail(
            f"mysql_scanner's libmariadb port does not fetch mariadb-corporation/mariadb-connector-c "
            f"({repo} {raw_ref}); rewrite the source offer for it"
        )
    resolved_ref = raw_ref.replace("${VERSION}", port_version)
    if re.fullmatch(r"[0-9a-f]{40}", resolved_ref):
        commit = resolved_ref
    else:
        commit = LIBMARIADB_COMMITS.get((resolved_ref, sha512))
        if not commit:
            fail(
                f"mysql_scanner's libmariadb port pins ({resolved_ref}, {sha512}), "
                "which is not in LIBMARIADB_COMMITS; verify the tag's commit and update LIBMARIADB_COMMITS"
            )
    patches_match = re.search(r"PATCHES((?:\s+[\w.\-/]+\.(?:patch|diff))+)", portfile)
    patches = patches_match.group(1).split() if patches_match else []
    mysql_url, mysql_commit = extension_commit(extensions_cmake, "mysql_scanner")

    dest = os.path.join(out, "libmariadb")
    copying = read(os.path.join(triplet_dir, "share", "libmariadb", "copyright"))
    if "GNU LESSER GENERAL PUBLIC LICENSE" not in copying or "Version 2.1" not in copying:
        fail("libmariadb's licence file is not the LGPL version 2.1; read it and rewrite this notice")
    write(os.path.join(dest, "COPYING"), copying)
    for patch in patches:
        source = os.path.join(port_dir, patch)
        if not os.path.isfile(source):
            fail(f"mysql_scanner's libmariadb port names a patch it does not hold: {patch}")
        patch_dest = os.path.join(dest, "patches", patch)
        os.makedirs(os.path.dirname(patch_dest), exist_ok=True)
        shutil.copyfile(source, patch_dest)

    libraries = sorted(
        f for f in os.listdir(lib_dir) if f.startswith("libmariadb") and f.endswith(".dylib")
    )
    if not libraries:
        fail(f"no libmariadb library in {lib_dir}")
    patch_lines = (
        "".join(f"  patches/{p}\n" for p in patches)
        if patches
        else "  (none)\n"
    )
    write(
        os.path.join(dest, "SOURCE.txt"),
        f"""MariaDB Connector/C (libmariadb)
================================

This app carries MariaDB Connector/C (libmariadb), which DuckDB's MySQL
extension uses, as a shared library of its own:

{"".join(f"  Contents/Frameworks/{lib}{chr(10)}" for lib in libraries)}
MariaDB Connector/C is free software, licensed under the GNU Lesser General
Public License, version 2.1 or later (LGPL-2.1-or-later). Its text is in
COPYING, beside this file. The rest of the app is not covered by that licence:
it uses MariaDB Connector/C only through this library, which you may replace
with a MariaDB Connector/C of your own build.

WHERE ITS SOURCE IS

The library was built from MariaDB Connector/C {resolved_ref} at commit

  https://github.com/mariadb-corporation/mariadb-connector-c/tree/{commit}

with these changes applied, which DuckDB's MySQL extension carries in its
libmariadb port ({mysql_url}/tree/{mysql_commit}/vcpkg_ports/libmariadb):

{patch_lines}
The patches are in this directory too. Brightfield's managed build keeps the
authentication plugins compiled into libmariadb (since no-dlopen.diff disables
dynamic plugin loading) via scripts/duckdb-managed/patches/mysql_scanner/.
vcpkg (https://github.com/microsoft/vcpkg at commit {vcpkg_commit}) built it as
a shared library with the triplet in Brightfield's own source,
scripts/duckdb-managed/triplets/arm64-osx-brightfield.cmake
(https://github.com/meridian-online/brightfield).

OFFER OF THE SOURCE

For at least three years from the last day Meridian distributes this version
of Brightfield, Meridian will give anyone who asks a complete, machine-readable
copy of the source code of the MariaDB Connector/C in it, with the changes
above, for no more than the cost of making and sending the copy. Ask at
https://github.com/meridian-online/brightfield/issues.
""",
    )


# --- DuckDB and FineType -------------------------------------------------------


def duckdb(out, duckdb_src):
    """The licence files in DuckDB's source tree whose code the library holds."""
    found = []
    for directory, dirs, files in os.walk(duckdb_src):
        dirs[:] = sorted(d for d in dirs if d not in DUCKDB_SKIP_DIRS)
        for name in sorted(files):
            if LICENCE_FILE.match(name):
                found.append(os.path.relpath(os.path.join(directory, name), duckdb_src))
    if "LICENSE" not in found:
        fail(f"no LICENSE at the top of DuckDB's source, {duckdb_src}")
    for relative in found:
        dest = os.path.join(out, "duckdb", relative)
        os.makedirs(os.path.dirname(dest), exist_ok=True)
        shutil.copyfile(os.path.join(duckdb_src, relative), dest)
    return found


def duckdb_bundled(out, duckdb_release, with_cli=False, target=TARGET):
    """Copy DuckDB's core and third-party licences from notices/duckdb/, pinned
    to the DuckDB commit in vendor/libduckdb-sys/.duckdb-release.

    libduckdb-sys's bundled duckdb.tar.gz strips every LICENSE file out of
    DuckDB's amalgamation, though it compiles DuckDB's core and 25 third-party
    C++ libraries. The committed files in notices/duckdb/ carry those texts at
    the exact DuckDB commit; a bump to libduckdb-sys without refreshing them
    fails here."""
    if not os.path.isfile(duckdb_release):
        fail(f"no DuckDB release pin at {duckdb_release}")
    match = re.search(r"^DUCKDB_RELEASE_COMMIT=([0-9a-f]{40})\s*$", read(duckdb_release), re.M)
    if match is None:
        fail(f"no DUCKDB_RELEASE_COMMIT in {duckdb_release}")
    want_commit = match.group(1)
    commit_file = os.path.join(DUCKDB_BUNDLED_DIR, "COMMIT")
    if not os.path.isfile(commit_file):
        fail(f"no COMMIT pin in {DUCKDB_BUNDLED_DIR}")
    have_commit = read(commit_file).strip()
    if have_commit != want_commit:
        fail(
            f"{DUCKDB_BUNDLED_DIR}/COMMIT is {have_commit}, but {duckdb_release} pins "
            f"{want_commit}: refresh {DUCKDB_BUNDLED_DIR} from DuckDB at {want_commit}"
        )
    out = os.path.abspath(out)
    if os.path.exists(out):
        shutil.rmtree(out)
    os.makedirs(out)
    linux_cli = with_cli and "-linux-" in target
    copied = []
    for directory, dirs, files in os.walk(DUCKDB_BUNDLED_DIR):
        dirs[:] = sorted(dirs)
        for name in sorted(files):
            rel = os.path.relpath(os.path.join(directory, name), DUCKDB_BUNDLED_DIR)
            if rel == "COMMIT":
                continue
            if not with_cli and rel in DUCKDB_CLI_ONLY:
                continue
            if not linux_cli and rel in DUCKDB_LINUX_CLI_ONLY:
                continue
            dest = os.path.join(out, rel)
            os.makedirs(os.path.dirname(dest), exist_ok=True)
            shutil.copyfile(os.path.join(directory, name), dest)
            copied.append(rel)
    if "LICENSE" not in copied or len(copied) < 2:
        fail(f"{DUCKDB_BUNDLED_DIR} holds no DuckDB core and third-party licence files")
    return copied


def verify_duckdb_bundled(duckdb_src):
    """Cross-check notices/duckdb/ against the real DuckDB source checkout
    during the managed build, so the full edition's committed DuckDB licences
    stay complete and byte-for-byte equal to upstream DuckDB (outside
    extension/external/, which only the managed build compiles in)."""
    src_commit = subprocess.check_output(["git", "-C", duckdb_src, "rev-parse", "HEAD"], text=True).strip()
    commit_file = os.path.join(DUCKDB_BUNDLED_DIR, "COMMIT")
    if not os.path.isfile(commit_file):
        fail(f"no COMMIT pin in {DUCKDB_BUNDLED_DIR}")
    have_commit = read(commit_file).strip()
    if have_commit != src_commit:
        fail(
            f"{DUCKDB_BUNDLED_DIR}/COMMIT is {have_commit}, but managed DuckDB is at "
            f"{src_commit}: refresh {DUCKDB_BUNDLED_DIR}"
        )
    skip = DUCKDB_SKIP_DIRS | {"external"}
    expected = set()
    for directory, dirs, files in os.walk(duckdb_src):
        dirs[:] = sorted(d for d in dirs if d not in skip)
        for name in sorted(files):
            if LICENCE_FILE.match(name):
                expected.add(os.path.relpath(os.path.join(directory, name), duckdb_src))
    committed = set()
    for directory, dirs, files in os.walk(DUCKDB_BUNDLED_DIR):
        dirs[:] = sorted(dirs)
        for name in sorted(files):
            rel = os.path.relpath(os.path.join(directory, name), DUCKDB_BUNDLED_DIR)
            if rel != "COMMIT":
                committed.add(rel)
    missing = sorted(expected - committed)
    if missing:
        fail(f"{DUCKDB_BUNDLED_DIR} is missing DuckDB licence file(s) at {src_commit}: {', '.join(missing)}")
    extra = sorted(committed - expected)
    if extra:
        fail(f"{DUCKDB_BUNDLED_DIR} has unexpected file(s) not in DuckDB core at {src_commit}: {', '.join(extra)}")
    for rel in sorted(committed):
        if read(os.path.join(DUCKDB_BUNDLED_DIR, rel)) != read(os.path.join(duckdb_src, rel)):
            fail(f"{DUCKDB_BUNDLED_DIR}/{rel} differs from DuckDB source at {src_commit}")


# --- Rust crates ---------------------------------------------------------------


def spdx_ids(expression):
    """The licence and exception ids an SPDX expression names. cargo's old
    "MIT/Apache-2.0" form means the same as "MIT OR Apache-2.0"."""
    tokens = re.findall(r"[A-Za-z0-9.+\-]+", expression.replace("/", " OR "))
    return [t.rstrip("+") for t in tokens if t not in ("AND", "OR", "WITH")]


def licence_files(package):
    directory = os.path.dirname(package["manifest_path"])
    paths = []
    for name in sorted(os.listdir(directory)):
        path = os.path.join(directory, name)
        if not LICENCE_FILE.match(name):
            continue
        if os.path.isdir(path):
            for inner in sorted(os.listdir(path)):
                if os.path.isfile(os.path.join(path, inner)):
                    paths.append(os.path.join(path, inner))
        elif os.path.isfile(path):
            paths.append(path)
    if package.get("license_file"):
        path = os.path.normpath(os.path.join(directory, package["license_file"]))
        if os.path.isfile(path) and path not in paths:
            paths.append(path)
    for inner in VENDORED_LICENCES.get(package["name"], []):
        path = os.path.join(directory, inner)
        if not os.path.isfile(path):
            fail(f"{package['name']} {package['version']} has no {inner}; "
                 "update VENDORED_LICENCES to where its vendored source's licences are")
        if path not in paths:
            paths.append(path)
    return [(os.path.relpath(p, directory), p) for p in paths]


def head_notice(text):
    """The first block comment of a C source that states a copyright, without
    its comment marks; None when there is none."""
    for block in re.findall(r"/\*(.*?)\*/", text, re.S):
        if "copyright" in block.lower():
            lines = [re.sub(r"^\s*\*? ?", "", line).rstrip() for line in block.strip().splitlines()]
            return "\n".join(lines).strip()
    return None


def vendored_notices(package):
    """The notices VENDORED_NOTICES names for `package`, each with the path of
    the source it heads."""
    directory = os.path.dirname(package["manifest_path"])
    notices = []
    for inner in VENDORED_NOTICES.get(package["name"], []):
        path = os.path.join(directory, inner)
        notice = head_notice(read(path)) if os.path.isfile(path) else None
        if notice is None:
            fail(f"{package['name']} {package['version']} has no {inner} with a copyright notice at "
                 "its head; update VENDORED_NOTICES to the sources it compiles")
        notices.append((inner, notice))
    return notices


def crate_source(package, workspace_root, home, revision):
    """Where the source of exactly this version is: its page on crates.io, the
    git repository and commit it was built from, or, for a path dependency
    such as Brightfield's patched libduckdb-sys, the place in its own
    workspace's repository it is vendored at, which may differ from the
    project it came from."""
    source = package.get("source") or ""
    if source.startswith("registry+") or source.startswith("sparse+"):
        return f"https://crates.io/crates/{package['name']}/{package['version']}"
    if source.startswith("git+"):
        url, _, commit = source[len("git+"):].partition("#")
        return f"{url.split('?')[0]} at commit {commit}"
    path = os.path.relpath(os.path.dirname(package["manifest_path"]), workspace_root)
    vendored = f"{path} in {home} at commit {revision}"
    if package.get("repository"):
        vendored += f", vendored, and possibly changed, from {package['repository']}"
    return vendored


def shipped_packages(manifest_path, package_name, features, target=TARGET):
    command = [
        "cargo", "metadata", "--format-version", "1", "--locked",
        "--filter-platform", target, "--manifest-path", manifest_path,
    ]
    if features:
        command += ["--features", features]
    metadata = json.loads(subprocess.check_output(command))
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    members = set(metadata["workspace_members"])
    roots = [i for i in members if packages[i]["name"] == package_name]
    if len(roots) != 1:
        fail(f"no one package {package_name} in the workspace of {manifest_path}")
    # The normal dependencies, followed from the package: what is compiled into
    # its build. Build scripts and their dependencies run only at build time,
    # and dev-dependencies only in tests.
    seen, stack = set(), list(roots)
    while stack:
        node = stack.pop()
        if node in seen:
            continue
        seen.add(node)
        for dep in nodes[node]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    # The workspace's own crates are Meridian's, under the licence the bundle
    # carries for them.
    return metadata["workspace_root"], sorted(
        (packages[i] for i in seen if i not in members),
        key=lambda p: (p["name"], p["version"]),
    )


def rust(out_file, manifest_path, package_name, features, title, home, target=TARGET):
    workspace_root, crates = shipped_packages(manifest_path, package_name, features, target)
    revision = subprocess.check_output(["git", "-C", workspace_root, "rev-parse", "HEAD"], text=True).strip()
    known = {}  # a licence file's text, by hash, to the crate that first carried it
    needed = []  # SPDX ids whose text the file's end carries
    lines = [
        title,
        "=" * len(title),
        "",
        f"The {len(crates)} Rust crates compiled into it that Meridian did not write, each with",
        "its licence. A crate whose package carries licence files has them here;",
        "one whose package carries none has its licence named, and the text of",
        "each licence it names is at the end of this file. A licence file the same",
        "as one shown already says whose it is the same as.",
        "",
    ]
    for crate in crates:
        expression = crate.get("license") or ""
        files = licence_files(crate)
        if not expression and not files:
            fail(f"the crate {crate['name']} {crate['version']} declares no licence and carries no licence file")
        lines += [
            "-" * 78,
            f"{crate['name']} {crate['version']}",
            f"Licence: {expression or 'see its licence file'}",
            f"Source: {crate_source(crate, workspace_root, home, revision)}",
        ]
        if not files:
            ids = spdx_ids(expression)
            for spdx in ids:
                if not os.path.isfile(os.path.join(SPDX_DIR, f"{spdx}.txt")):
                    fail(
                        f"{crate['name']} {crate['version']} carries no licence file, and there is no text for "
                        f"{spdx} in {SPDX_DIR}: add it from SPDX's license-list-data"
                    )
                if spdx not in needed:
                    needed.append(spdx)
            lines += [
                "Its package carries no licence file; the text of "
                + ", ".join(ids)
                + " is at the end of this file.",
                "",
            ]
            continue
        texts = [(relative, read(path).strip()) for relative, path in files]
        texts += [(f"{inner}, the notice at its head", notice) for inner, notice in vendored_notices(crate)]
        for relative, text in texts:
            digest = hashlib.sha256(re.sub(r"\s+", " ", text).encode()).hexdigest()
            lines.append("")
            if digest in known:
                lines.append(f"{relative}: the same text as {known[digest]}, above.")
                continue
            known[digest] = f"{relative} of {crate['name']} {crate['version']}"
            lines += [f"{relative}:", "", text]
        lines.append("")
    if needed:
        lines += ["=" * 78, "The licences named above whose text a crate's package does not carry", ""]
        for spdx in sorted(needed):
            lines += ["-" * 78, spdx, "", read(os.path.join(SPDX_DIR, f"{spdx}.txt")).strip(), ""]
    write(out_file, "\n".join(lines) + "\n")
    return len(crates)


def deny(manifest_path, config):
    """Hold a package's crates to Brightfield's licence policy, deny.toml's
    allow list, as the gate's licence step holds Brightfield's own."""
    subprocess.run(
        [
            "cargo", "deny", "--manifest-path", manifest_path, "--target", TARGET,
            "--exclude-dev", "--locked", "--config", config, "check", "licenses",
        ],
        check=True,
    )


# --- Commands ------------------------------------------------------------------


def managed(args):
    out = os.path.abspath(args.out)
    if os.path.exists(out):
        shutil.rmtree(out)
    os.makedirs(out)
    installed = os.path.join(args.duckdb_build, "vcpkg_installed")
    triplet_dir = os.path.join(installed, args.triplet)
    ports = installed_ports(installed)
    c_libraries(out, triplet_dir, ports)
    geos(out, args.duckdb_src, triplet_dir, args.lib_dir, ports, args.extensions_cmake, args.vcpkg_commit)
    libmariadb(out, args.duckdb_src, triplet_dir, args.lib_dir, ports, args.extensions_cmake, args.vcpkg_commit)
    duckdb(out, args.duckdb_src)
    verify_duckdb_bundled(args.duckdb_src)

    finetype_licence = os.path.join(args.finetype_src, "LICENSE")
    if not os.path.isfile(finetype_licence):
        fail(f"no LICENSE in FineType's source, {args.finetype_src}")
    write(os.path.join(out, "finetype", "LICENSE"), read(finetype_licence))
    # The extension is compiled into libduckdb.dylib; the command line is the
    # helper arc runs, which FineType's release builds from the same tag.
    for crate, package, file, where in (
        ("finetype-duckdb", "finetype_duckdb", "finetype-in-libduckdb.txt",
         "FineType's DuckDB extension, compiled into libduckdb.dylib"),
        ("finetype-cli", "finetype-cli", "finetype-command-line.txt",
         "FineType's command line, Contents/Helpers/finetype"),
    ):
        manifest = os.path.join(args.finetype_src, "crates", crate, "Cargo.toml")
        deny(manifest, args.deny_config)
        rust(os.path.join(out, "rust-crates", file), manifest, package, None, where,
             "https://github.com/meridian-online/finetype")


def index(args):
    directory = os.path.abspath(args.dir)
    if args.edition == "store":
        if args.duckdb_cli or args.finetype:
            fail("--duckdb-cli and --finetype apply to full-edition indexes only")
        entries = [
            ("GEOS/", "GEOS, under the LGPL version 2.1: its licence, where its source is, and Meridian's offer of a copy (SOURCE.txt)"),
            ("libmariadb/", "MariaDB Connector/C (libmariadb), under the LGPL version 2.1 or later: its licence, where its source is, and Meridian's offer of a copy (SOURCE.txt)"),
            ("c-libraries/", "the C libraries compiled into libduckdb.dylib, each with the licence file its vcpkg port installs"),
            ("duckdb/", "DuckDB's licence, and those of the code DuckDB and its extensions carry, at their paths in DuckDB's source"),
            ("finetype/", "FineType's licence"),
            ("rust-crates/brightfield.txt", "the Rust crates compiled into Brightfield, Contents/MacOS/brightfield and Contents/Helpers/brightfield-helper"),
            ("rust-crates/finetype-in-libduckdb.txt", "the Rust crates compiled into libduckdb.dylib with FineType's DuckDB extension"),
            ("rust-crates/finetype-command-line.txt", "the Rust crates compiled into FineType's command line, Contents/Helpers/finetype"),
        ]
        own_licence = "Contents/Resources/LICENSE"
        container = "This app"
        footer = [
            "GEOS and MariaDB Connector/C (libmariadb) are the libraries here under",
            "the GNU LGPL. They ship as their own libraries in Contents/Frameworks,",
            "so each can be replaced; GEOS/SOURCE.txt and libmariadb/SOURCE.txt say",
            "where their source is and how to ask Meridian for a copy. A Rust crate",
            "under the Mozilla Public License 2.0 is unchanged from the version its",
            "entry names, and its source is at the address the entry gives.",
        ]
    else:
        if args.edition == "full-app":
            own_licence = "Contents/Resources/LICENSE"
            container = "This app"
            binary = "Contents/MacOS/brightfield"
            duckdb_path = "Contents/Helpers/duckdb"
            finetype_ext = "Contents/Resources/finetype/finetype.dylib"
        else:
            own_licence = "LICENSE"
            container = "This archive"
            binary = "brightfield"
            duckdb_path = "engine/duckdb"
            finetype_ext = "finetype/finetype.duckdb_extension"
        duckdb_desc = "DuckDB's licence and those of the third-party libraries compiled into bundled DuckDB"
        if args.duckdb_cli:
            duckdb_desc += f" and the DuckDB command-line shell ({duckdb_path}, {args.duckdb_cli})"
        entries = [
            ("duckdb/", duckdb_desc),
            ("rust-crates/brightfield.txt", f"the Rust crates compiled into Brightfield ({binary})"),
        ]
        required_files = [
            "duckdb/LICENSE",
            "duckdb/third_party/zstd/LICENSE",
            "rust-crates/brightfield.txt",
        ]
        if args.duckdb_cli:
            required_files += [f"duckdb/{rel}" for rel in sorted(DUCKDB_CLI_ONLY)]
            if "-linux-" in args.target:
                required_files += [f"duckdb/{rel}" for rel in sorted(DUCKDB_LINUX_CLI_ONLY)]
        if args.finetype:
            entries += [
                ("finetype/", f"FineType's licence ({args.finetype})"),
                (
                    "rust-crates/finetype-extension.txt",
                    f"the Rust crates compiled into FineType's DuckDB extension ({finetype_ext})",
                ),
            ]
            required_files += [
                "finetype/LICENSE",
                "rust-crates/finetype-extension.txt",
            ]
        footer = []
        if args.duckdb_cli:
            footer += [
                f"{duckdb_path} is DuckDB's official {args.duckdb_cli} command-line shell,",
                "under the MIT licence (Stichting DuckDB Foundation; its licence and those",
                "of its bundled libraries are in duckdb/, and DuckDB's source is at",
                f"https://github.com/duckdb/duckdb/tree/{args.duckdb_cli}).",
                "",
            ]
        footer += [
            "A Rust crate under the Mozilla Public License 2.0 is unchanged from the",
            "version its entry names, and its source is at the address the entry gives.",
        ]
    missing = []
    check_paths = [name for name, _ in entries]
    if args.edition != "store":
        check_paths += [f for f in required_files if f not in check_paths]
    for name in check_paths:
        path = os.path.join(directory, name)
        if not os.path.exists(path) or (os.path.isfile(path) and os.path.getsize(path) == 0):
            missing.append(name)
    if missing:
        fail(f"{directory} has no {', '.join(missing)}")
    lines = [
        "Third-party software in Brightfield",
        "===================================",
        "",
        f"Brightfield is Meridian's, under the licence in {own_licence}.",
        f"{container} also carries software others wrote, under their own licences,",
        "which are in this directory:",
        "",
    ]
    for name, what in entries:
        lines += [f"  {name}", f"      {what}", ""]
    lines += footer
    write(os.path.join(directory, "README.txt"), "\n".join(lines) + "\n")


def main():
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    m = commands.add_parser("managed")
    m.add_argument("out")
    m.add_argument("--duckdb-src", required=True)
    m.add_argument("--duckdb-build", required=True)
    m.add_argument("--triplet", default="arm64-osx-brightfield")
    m.add_argument("--lib-dir", required=True)
    m.add_argument("--extensions-cmake", required=True)
    m.add_argument("--vcpkg-commit", required=True)
    m.add_argument("--finetype-src", required=True)
    m.add_argument("--deny-config", required=True)
    r = commands.add_parser("rust")
    r.add_argument("out_file")
    r.add_argument("--manifest-path", required=True)
    r.add_argument("--package", required=True)
    r.add_argument("--features")
    r.add_argument("--target", default=TARGET)
    r.add_argument("--title", required=True)
    r.add_argument("--home", required=True, help="the repository a path dependency is vendored in")
    d = commands.add_parser("duckdb-bundled")
    d.add_argument("out")
    d.add_argument("--duckdb-release", required=True)
    d.add_argument("--with-cli", action="store_true")
    d.add_argument("--target", default=TARGET)
    i = commands.add_parser("index")
    i.add_argument("dir")
    i.add_argument("--edition", choices=("store", "full-app", "full-tarball"), default="store")
    i.add_argument("--duckdb-cli", help="DuckDB CLI version staged in the full edition, if any")
    i.add_argument("--finetype", help="FineType tag staged in the full edition, if any")
    i.add_argument("--target", default=TARGET)
    args = parser.parse_args()
    if args.command == "managed":
        managed(args)
    elif args.command == "rust":
        count = rust(args.out_file, args.manifest_path, args.package, args.features, args.title, args.home, args.target)
        print(f"notices: {count} crates in {args.out_file}", file=sys.stderr)
    elif args.command == "duckdb-bundled":
        copied = duckdb_bundled(args.out, args.duckdb_release, args.with_cli, args.target)
        print(f"notices: {len(copied)} DuckDB licence files in {args.out}", file=sys.stderr)
    else:
        index(args)


if __name__ == "__main__":
    main()
