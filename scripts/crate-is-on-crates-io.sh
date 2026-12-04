#!/usr/bin/env bash
# crate-is-on-crates-io.sh -- the .crate packaged here is byte for byte the one
# crates.io serves, or the release job stops before it attests anything.
#
#   bash ../rust-fs-core/scripts/crate-is-on-crates-io.sh
#
# Run from the root of the crate being released, after `cargo package` and
# `cargo publish` (or after finding the version already published). It reads
# the name and version from Cargo.toml, hashes
# target/package/<name>-<version>.crate, and compares that with the checksum
# crates.io records for the version. Only then is the file attested: the
# attestation speaks for the crates.io download, not merely for a file that
# was on the runner. The index can trail the upload by a few seconds, so the
# lookup is retried.
#
# This file is the only copy. Every repository's release.yml once carried the
# step inline, and scripts/release-gate.sh now requires each release job that
# attests a crate to run this one first.
#
# Overrides, from the environment:
#   CRATES_IO_API     the API root (https://crates.io/api/v1); the test points
#                     it at a stub
#   CRATES_IO_TRIES   lookups before giving up (10)
#   CRATES_IO_WAIT    seconds between them (6)
set -euo pipefail

if [ "${1:-}" = "--version" ]; then
    printf 'rust-fs-core-crate-is-on-crates-io 1\n'
    exit 0
fi
[ $# -eq 0 ] || { echo "usage: crate-is-on-crates-io.sh   (from the crate's root)" >&2; exit 2; }
command -v jq >/dev/null || { echo "::error::crate-is-on-crates-io.sh: jq is required" >&2; exit 2; }

api="${CRATES_IO_API:-https://crates.io/api/v1}"
tries="${CRATES_IO_TRIES:-10}"
wait="${CRATES_IO_WAIT:-6}"

name="$(grep -m1 '^name = ' Cargo.toml | sed 's/name = //; s/"//g')"
version="$(grep -m1 '^version = ' Cargo.toml | sed 's/version = //; s/"//g')"
[ -n "$name" ] && [ -n "$version" ] ||
    { echo "::error::crate-is-on-crates-io.sh: Cargo.toml names no package name and version" >&2; exit 1; }
crate="target/package/$name-$version.crate"
[ -f "$crate" ] ||
    { echo "::error::$crate does not exist; run cargo package first" >&2; exit 1; }

if command -v sha256sum >/dev/null 2>&1; then
    local_sum="$(sha256sum "$crate" | cut -d' ' -f1)"
else
    local_sum="$(shasum -a 256 "$crate" | cut -d' ' -f1)"
fi

remote_sum=""
for _ in $(seq "$tries"); do
    remote_sum="$(curl -sf "$api/crates/$name/$version" \
        -A "${GITHUB_REPOSITORY:-rust-fs-core} release" | jq -r '.version.checksum // empty')" &&
        [ -n "$remote_sum" ] && break
    remote_sum=""
    sleep "$wait"
done

if [ "$local_sum" != "$remote_sum" ]; then
    echo "::error::$crate is sha256 $local_sum but crates.io records ${remote_sum:-nothing} for $name $version; the file here is not the published one, so it is not attested" >&2
    exit 1
fi
echo "$crate is the crates.io download: sha256 $local_sum"
