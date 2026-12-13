#!/usr/bin/env bash
# release-set-version.sh VERSION -- write VERSION into the calling checkout's
# Cargo.toml and Cargo.lock, for packaging and publishing.
#
# Where the tags are the version (docs/release-by-tag.md), git holds a
# placeholder, and only the CI checkout that packages and publishes carries the
# real number. Nothing here is committed. cargo then sees a modified tree, so
# `cargo package` and `cargo publish` need --allow-dirty after this.
#
# It rewrites [package]'s own literal `version`, and the lock's entry for that
# package (the one with no `source`). Anything it cannot find is refused, with
# nothing written. A leading v is dropped.
#   FS_CORE_CALLER names the repository when it is not the current one, which
#   is also how a consumer sets the version of a sibling it checked out.
set -euo pipefail

[ $# -eq 1 ] || { echo "usage: release-set-version.sh VERSION" >&2; exit 2; }
ROOT="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
# A Windows runner's Git Bash may name Python 3 `python` and have no python3.
PYTHON=""
for candidate in python3 python; do
    if command -v "$candidate" >/dev/null &&
        "$candidate" -c 'import sys; sys.exit(sys.version_info[0] != 3)' 2>/dev/null; then
        PYTHON="$candidate"
        break
    fi
done
[ -n "$PYTHON" ] || { echo "release-set-version: python3 is required" >&2; exit 2; }

"$PYTHON" -I - "$ROOT" "${1#v}" <<'PY'
import os
import re
import sys

root, version = sys.argv[1], sys.argv[2]


def die(message):
    sys.exit("release-set-version: " + message)


if not re.fullmatch(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", version):
    die("'%s' is not a version X.Y.Z" % version)


def read(name):
    with open(os.path.join(root, name), encoding="utf-8", newline="") as f:
        return f.read()


def tables(text):
    """The file cut before every table header."""
    return re.split(r"(?m)^(?=\[)", text)


def value(table, key):
    found = re.search(r'(?m)^%s[ \t]*=[ \t]*"([^"]*)"' % key, table)
    return found.group(1) if found else None


def rewrite(table):
    return re.sub(r'(?m)^(version[ \t]*=[ \t]*)"[^"]*"', r'\g<1>"%s"' % version, table, count=1)


manifest = tables(read("Cargo.toml"))
packages = [i for i, t in enumerate(manifest) if re.match(r"\[package\]", t)]
if len(packages) != 1:
    die("Cargo.toml has no single [package]")
at = packages[0]
name = value(manifest[at], "name")
if name is None or value(manifest[at], "version") is None:
    die("Cargo.toml's [package] has no literal name and version")
manifest[at] = rewrite(manifest[at])
output = {"Cargo.toml": "".join(manifest)}

if os.path.isfile(os.path.join(root, "Cargo.lock")):
    lock = tables(read("Cargo.lock"))
    own = [
        i
        for i, t in enumerate(lock)
        if t.startswith("[[package]]") and value(t, "name") == name and value(t, "source") is None
    ]
    if len(own) != 1:
        die("Cargo.lock has no single entry for %s" % name)
    lock[own[0]] = rewrite(lock[own[0]])
    output["Cargo.lock"] = "".join(lock)

for file, text in output.items():
    with open(os.path.join(root, file), "w", encoding="utf-8", newline="") as f:
        f.write(text)
print("release-set-version: %s is %s in %s" % (name, version, " and ".join(output)))
PY
