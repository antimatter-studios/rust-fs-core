#!/usr/bin/env bash
#
# nosync-run.sh CARGO ARGS...  run a cargo command whose test programs, and what they
#                              start, force nothing to the disk (nosync.rs)
#
#   ../rust-fs-core/scripts/nosync-run.sh cargo test --locked --test some_tests
#
# For tests whose files are gone in seconds and that prove nothing about a save: each
# forced save writes those files to the disk anyway. NOT for a test about saves, their
# order, a crash or recovery. A repository keeps the list of the test files it has read
# and found to be of the first kind, runs those through this, runs everything else as it
# is, and has a test that holds the split.
#
# A save's own errors are hidden too: a full or failing disk is not reported by it.
# nosync-check.sh holds a repository's two lists: the files that run through this, and
# the files that prove saves, which must not.
#
# Linux only. cargo and the compiler are not touched: the library is loaded by cargo's
# own runner setting, into the programs cargo runs. It is built here, from source, with
# the compiler the tests use, so nothing is installed. A statically linked program keeps
# its own calls.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
[ "$(uname -s)" = Linux ] || { echo "nosync-run.sh: Linux only" >&2; exit 1; }
[ "$#" -gt 0 ] || { echo "usage: nosync-run.sh CARGO ARGS..." >&2; exit 64; }
host="$(rustc -vV | sed -n 's/^host: //p')"
runner="CARGO_TARGET_$(printf '%s' "$host" | tr 'a-z-' 'A-Z_')_RUNNER"
[ -z "${!runner:-}" ] || { echo "nosync-run.sh: $runner is set already" >&2; exit 1; }
out="${CARGO_TARGET_DIR:-target}/nosync"
mkdir -p "$out"
out="$(cd "$out" && pwd -P)"
rustc --edition 2021 --crate-type cdylib --crate-name nosync -O -o "$out/libnosync.so.$$" "$here/nosync.rs"
mv -f "$out/libnosync.so.$$" "$out/libnosync.so"
export "$runner=env LD_PRELOAD=$out/libnosync.so"
exec "$@"
