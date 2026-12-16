#!/usr/bin/env bash
# semver-check.sh -- refuse a public-API break the version does not declare.
# Run it as `scripts/core.sh semver-check` from any crate in the family; this
# file is the only copy. It checks the CALLER's crate: the package named in
# $FS_CORE_CALLER/Cargo.toml (scripts/core.sh sets it; run directly, the crate
# is the one this file is in).
#
# Compares the crate's public API against the newest version PUBLISHED TO
# CRATES.IO -- not a tag, not origin/main -- with cargo-semver-checks, and fails
# when the change needs a bigger bump than Cargo.toml's version makes. For a
# 0.x crate a break needs the minor to move (0.4.0 -> 0.5.0); an addition
# needs at least the patch. While Cargo.toml stays on the published version
# the check assumes a minor bump, so additions pass and breaks fail.
#
# WHY THIS EXISTS. A break published as a patch breaks every `^0.x` consumer's
# build on its next `cargo update`, and the only thing standing in the way was
# a person remembering to bump the version. In one week two crates had breaks
# sitting on main under a version already published: a new `Error` variant in
# antimatter-studios/rust-fs-xfs#292, caught only by a hand bump in the release
# PR, and two Rust-API breaks in antimatter-studios/rust-fs-ntfs#399. rust-fs-ext4 met
# the shape first (antimatter-studios/rust-fs-ext4#120).
#
# THE BASELINE IS THE REGISTRY because that is what a consumer has. A tag can
# exist for a version that never published, and a version can publish from a
# commit no tag names; the registry is the one list a downstream `cargo update`
# actually reads.
#
# SEMVER_CHECK_LOCKED_BASELINE=1 builds the eligible stable crates.io
# baseline from its published archive with Cargo.lock and supplies the
# resulting rustdoc JSON to cargo-semver-checks. Use it when the historical
# package no longer builds with freshly resolved dependencies. The current
# crate is still built and checked normally by cargo-semver-checks.
#
# WHAT IT CANNOT SEE. A change of behaviour behind an unchanged signature, and
# anything in the C ABI: cargo-semver-checks reads Rust items, not a C
# struct's layout or an exported function's arity as a C caller sees it. Those
# still need a changelog line written by a person.
#
# A CRATE THAT CHANGED ITS NAME has no release under the new one, so the
# registry has no baseline for it. Cargo.toml then declares the old name,
#
#     [package.metadata.semver]
#     former-name = "am-fs-core"
#
# and while the new name is unpublished the baseline is the former name's
# newest release, its [package] name rewritten to the new one so the two
# compare as one crate. Without the declaration an unpublished crate fails,
# as before: a first release has nothing to be compatible with only when it
# says so.
#
# A REPOSITORY VERSIONED BY TAGS (docs/release-by-tag.md) sets
# SEMVER_CHECK_PR_TITLE to the pull request's title, with the tags fetched:
# release-version.sh then says what bump the title releases, and that is
# checked instead of Cargo.toml's version.
#
# cargo-semver-checks is MIT/Apache-2.0. CARGO_SEMVER_CHECKS_VERSION pins the
# version CI installs; a different local one is reported, not refused.
# SEMVER_CHECK_DRY_RUN=1 prints the command instead of running it.
set -euo pipefail

SEMVER_CHECK_API_VERSION=1
if [ "${1:-}" = "--version" ]; then
    printf 'rust-fs-core-semver-check %s\n' "$SEMVER_CHECK_API_VERSION"
    exit 0
fi
[ $# -eq 0 ] || { echo "usage: semver-check.sh" >&2; exit 2; }

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
cd "$ROOT"

# [package]'s own name and version: the first `name =` / `version =` after the
# [package] header and before the next table.
read_package() {
    awk -v key="$1" '
        /^\[/ { in_pkg = ($0 == "[package]") ; next }
        in_pkg && $1 == key && $2 == "=" { gsub(/"/, "", $3); print $3; exit }
    ' Cargo.toml
}
crate="$(read_package name)"
version="$(read_package version)"
[ -n "$crate" ] || { echo "semver-check: $ROOT/Cargo.toml names no [package]" >&2; exit 1; }
former="$(awk '
    /^\[/ { in_tab = ($0 == "[package.metadata.semver]"); next }
    in_tab && $1 == "former-name" && $2 == "=" { gsub(/"/, "", $3); print $3; exit }
' Cargo.toml)"

command=(cargo semver-checks check-release --package "$crate")
# Where the tags are the version, Cargo.toml holds a placeholder, and the bump
# is the one the pull request's title will release.
if [ -n "${SEMVER_CHECK_PR_TITLE:-}" ]; then
    release_type="$(FS_CORE_CALLER="$ROOT" bash "$HERE/release-version.sh" release-type "$SEMVER_CHECK_PR_TITLE")"
    command+=(--release-type "$release_type")
fi
if [ "${SEMVER_CHECK_DRY_RUN:-0}" = 1 ]; then
    echo "semver-check: would run in $ROOT: ${command[*]}"
    [ -z "$former" ] || echo "semver-check: while $crate is unpublished, against $former's newest release"
    exit 0
fi

UA="rust-fs-core semver-check (github.com/antimatter-studios/rust-fs-core)"
RETRY_DELAY="${SEMVER_CHECK_RETRY_DELAY:-5}"
# crates.io's answer for CRATE: 200 (it has a release) or 404 (it has none),
# asked again while it answers anything else.
#
# A REFUSAL IS NOT AN ABSENCE. Any answer but 200 used to mean "unpublished",
# so a transient 403 or 5xx sent a published, renamed crate down the
# former-name path below, whose own request then failed the same way and
# died in a JSON parse -- a red main run that said nothing about crates.io
# (rust-fs-ntfs run 38228688384). Refused every time, the check says so.
crate_status() {
    local code=000 attempt
    for attempt in 1 2 3 4 5; do
        code="$(curl -s -o /dev/null -w '%{http_code}' -A "$UA" "https://crates.io/api/v1/crates/$1" || true)"
        case "$code" in
            200 | 404) echo "$code"; return 0 ;;
        esac
        sleep $((attempt * RETRY_DELAY))
    done
    echo "semver-check: crates.io answered $code for $1, five times; it is refusing or failing, not saying the crate has no release" >&2
    return 1
}
baseline_from=""
status=200
if [ -n "$former" ]; then
    status="$(crate_status "$crate")" || exit 1
fi
if [ -n "$former" ] && [ "$status" = 404 ]; then
    newest="$(curl -fsS --retry 4 --retry-all-errors -A "$UA" "https://crates.io/api/v1/crates/$former" \
        | python3 -c 'import json,sys; print(json.load(sys.stdin)["crate"]["max_stable_version"])')"
    base="$(mktemp -d)"
    curl -fsSL --retry 4 --retry-all-errors -A "$UA" "https://static.crates.io/crates/$former/$former-$newest.crate" \
        | tar xz -C "$base"
    root="$base/$former-$newest"
    # Only the [package] name: the [lib] name, which is what the API is
    # compared by, is the same under both.
    awk -v old="$former" -v new="$crate" '
        /^\[/ { in_pkg = ($0 == "[package]") }
        in_pkg && $1 == "name" && $3 == "\"" old "\"" { print "name = \"" new "\""; next }
        { print }
    ' "$root/Cargo.toml" > "$root/Cargo.toml.new" && mv "$root/Cargo.toml.new" "$root/Cargo.toml"
    command+=(--baseline-root "$root")
    baseline_from="$former $newest (the former name; $crate has no release yet)"
fi

PINNED="${CARGO_SEMVER_CHECKS_VERSION:-0.50.0}"
if ! cargo semver-checks --version >/dev/null 2>&1; then
    echo "semver-check: cargo-semver-checks is not installed." >&2
    echo "              cargo install cargo-semver-checks --locked --version $PINNED" >&2
    exit 1
fi
have="$(cargo semver-checks --version | awk '{print $2}')"
if [ "$have" != "$PINNED" ]; then
    echo "semver-check: note: cargo-semver-checks $have here, CI pins $PINNED" >&2
fi

if [ "${SEMVER_CHECK_LOCKED_BASELINE:-0}" = 1 ] && [ -z "$baseline_from" ]; then
    # Match the checker's first choice: the greatest stable, non-yanked
    # version at or below the current crate's version. Locked mode requires
    # such a stable release and fails if there is none.
    newest="$(curl -fsS --retry 4 --retry-all-errors -A "$UA" "https://crates.io/api/v1/crates/$crate" \
        | python3 -c '
import json, sys

def version_key(version):
    number, _, build = version.partition("+")
    number, _, pre = number.partition("-")
    return (tuple(map(int, number.split("."))), not pre, build)

current = version_key(sys.argv[1])
versions = (entry["num"] for entry in json.load(sys.stdin)["versions"] if not entry["yanked"])
eligible = [v for v in versions if version_key(v)[1] and version_key(v) <= current]
if not eligible:
    sys.exit(f"semver-check: no stable, non-yanked baseline for {sys.argv[2]} {sys.argv[1]}")
print(max(eligible, key=version_key))
' "$version" "$crate")"
    base="$(mktemp -d)"
    trap 'rm -rf "$base"' EXIT
    curl -fsSL --retry 4 --retry-all-errors -A "$UA" "https://static.crates.io/crates/$crate/$crate-$newest.crate" \
        | tar xz -C "$base"
    archive="$base/$crate-$newest"
    if [ ! -f "$archive/Cargo.lock" ]; then
        echo "semver-check: $crate $newest did not ship Cargo.lock" >&2
        exit 1
    fi

    echo "semver-check: building $crate $newest with its published Cargo.lock"
    toolchain="${RUSTUP_TOOLCHAIN:-}"
    if [ -z "$toolchain" ] && command -v rustup >/dev/null 2>&1; then
        toolchain="$(rustup show active-toolchain | awk 'NR == 1 {print $1}')"
    fi
    (
        # Change directory to keep the caller's Cargo configuration out of
        # the historical build, while keeping its rustdoc format.
        cd "$archive"
        if [ -n "$toolchain" ]; then
            export RUSTUP_TOOLCHAIN="$toolchain"
        fi
        export CARGO_TARGET_DIR="$base/target"

        # Match cargo-semver-checks' default feature selection. Cargo also
        # enables the default features on its own.
        features="$(cargo metadata --locked --no-deps --format-version 1 | python3 -c '
import json, sys

package = next(p for p in json.load(sys.stdin)["packages"] if p["name"] == sys.argv[1])
print(",".join(sorted(
    name for name in package["features"]
    if name not in ("default", "unstable", "nightly", "bench", "no_std")
    and not name.startswith(("_", "unstable-", "unstable_"))
)))
' "$crate")"
        RUSTC_BOOTSTRAP=1 cargo rustdoc --quiet --locked --lib --features "$features" -- \
            -Z unstable-options --document-private-items --document-hidden-items \
            --output-format=json --cap-lints=allow
    )
    shopt -s nullglob
    rustdoc=("$base/target/doc/"*.json "$base/target/"*/doc/*.json)
    if [ "${#rustdoc[@]}" -ne 1 ]; then
        echo "semver-check: expected one library rustdoc JSON for $crate $newest, found ${#rustdoc[@]}" >&2
        exit 1
    fi
    command+=(--baseline-rustdoc "${rustdoc[0]}")
    "${command[@]}"
    exit
fi

echo "semver-check: $crate $version against ${baseline_from:-the newest crates.io release}"
# Without SEMVER_CHECK_PR_TITLE, --release-type is NOT passed: the bump is
# read from Cargo.toml, so the version a release would publish is the version
# being checked.
exec "${command[@]}"
