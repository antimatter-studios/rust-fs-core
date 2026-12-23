#!/usr/bin/env bash
# The install-jq action's two halves; action.yml runs both, with the cache
# steps between them, and says why each exists.
#
#   install.sh fetch     download and verify the newest release, once
#   install.sh install   install what `fetch` verified, or else the kept copy,
#                        or else wait for the download, or fail
#
# `fetch` exits 0 with `downloaded=false` when a host is down, and non-zero
# only for an answer that no wait and no kept copy may hide.
set -euo pipefail

mode="${1:?usage: install.sh fetch|install}"

die() { echo "::error::$*" >&2; exit 1; }
say() { echo "$1=$2" >> "$GITHUB_OUTPUT"; }

# RUNNER_ARCH, not `uname -m`: Git Bash can be an emulated x64 build on arm64.
exe=""
case "${RUNNER_OS:?}-${RUNNER_ARCH:?}" in
    Windows-X64)   asset="jq-windows-amd64.exe" exe=.exe ;;
    Windows-ARM64) asset="jq-windows-arm64.exe" exe=.exe ;;
    Linux-X64)     asset="jq-linux-amd64" ;;
    Linux-ARM64)   asset="jq-linux-arm64" ;;
    macOS-X64)     asset="jq-macos-amd64" ;;
    macOS-ARM64)   asset="jq-macos-arm64" ;;
    *) die "install-jq knows no jq build for $RUNNER_OS-$RUNNER_ARCH" ;;
esac

# Windows gives its directories with backslashes, and later steps, which may
# not be bash, need the installed path back in that form.
posix() { if command -v cygpath >/dev/null 2>&1; then cygpath -u "$1"; else printf '%s\n' "$1"; fi; }
native() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s\n' "$1"; fi; }

repo="https://github.com/jqlang/jq"
work="$(posix "${RUNNER_TEMP:?}")/install-jq"
# A copy is a directory holding the file, its `version` and its `sha256`.
fresh="$work/fresh"
# Must match the `path:` of action.yml's cache steps.
kept="$(posix "${GITHUB_WORKSPACE:?}")/.install-jq-cache"
prefix="install-jq-v1-$asset-"

# macOS has no sha256sum.
sha_of() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum < "$1"; else shasum -a 256 < "$1"; fi |
        cut -d ' ' -f 1
}

# The bounds keep a host that accepts a connection and then says nothing from
# holding the job.
fetch() {
    curl -fsSL --retry 5 --retry-all-errors --retry-delay 2 \
        --connect-timeout 15 --max-time 120 --retry-max-time 60 "$@"
}

# The token goes to the API and to no other host.
api() {
    local auth=() path="$1"
    shift
    [ -z "${GH_TOKEN:-}" ] || auth=(-H "Authorization: Bearer $GH_TOKEN")
    fetch ${auth[@]+"${auth[@]}"} "$@" "https://api.github.com/repos/jqlang/jq/releases/$path"
}

# The redirect of `releases/latest` names the newest tag; the REST API names
# it when github.com itself is down. Both leave out prereleases.
version=""
name_version() {
    local tag
    tag="$(fetch -o /dev/null -w '%{url_effective}' "$repo/releases/latest" || true)"
    tag="${tag##*/}"
    if [[ "$tag" != jq-[0-9]* ]]; then
        tag="$(api latest |
            sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' || true)"
    fi
    [[ "$tag" == jq-[0-9]* ]] || return 1
    version="${tag#jq-}"
}

# One file of the release that was named, never of `latest` a second time: a
# release published in between would not match its checksums.
release_file() {
    local status
    status="$(fetch -o "$2" -w '%{http_code}' "$repo/releases/download/jq-$version/$1")" && return 0
    [ "$status" != 404 ] || die "jq $version has no release file named $1"
    return 1
}

listed_sum() { tr -d '\r' < "$1" | awk -v name="$asset" '$2 == name { print $1 }'; }

# Download the newest and verify it into $fresh. Returns 1 when a host is
# down, with the reason in $work/why, and ends the job on a bad checksum.
attempt() {
    local want got
    rm -rf "$fresh"
    mkdir -p "$fresh"
    echo "the newest release cannot be named" > "$work/why"
    name_version || return 1
    echo "the newest release, $version, cannot be downloaded" > "$work/why"
    release_file "$asset" "$fresh/$asset" || return 1
    release_file sha256sum.txt "$work/sha256sum.txt" || return 1
    want="$(listed_sum "$work/sha256sum.txt")"
    [ -n "$want" ] || die "the sha256sum.txt of jq $version does not list $asset"
    got="$(sha_of "$fresh/$asset")"
    [ "$got" = "$want" ] ||
        die "the download of $asset $version does not match its release's checksum: $got, not $want"
    echo "$version" > "$fresh/version"
    echo "$want" > "$fresh/sha256"
}

# Ask for a file that says what a release published. Returns 0 with the file,
# 1 when the host answered but refused, and 2 when it is down.
ask() {
    local out="$1" status
    shift
    status="$("$@" -o "$out" -w '%{http_code}')" && return 0
    [[ "$status" != 4?? ]] || return 1
    return 2
}

# What does release $1 say the SHA-256 of $asset is? Sets `published`, empty
# when it does not say, and `unanswered` when every host that could is down.
# The API is asked first: it is not the host whose outage led here.
published="" unanswered=""
ask_release() {
    local api_rc=0 sums_rc=0
    ask "$work/release.json" api "tags/jq-$1" || api_rc=$?
    if [ "$api_rc" = 0 ]; then
        # There may be no jq to read it with. In an asset `name` comes before
        # `digest`, and a quote inside a JSON string is escaped, so release
        # notes cannot pass for either.
        published="$(grep -oE '"(name|digest)"[[:space:]]*:[[:space:]]*"[^"]*"' "$work/release.json" |
            awk -F '"' -v name="$asset" '
                $2 == "name" { current = $4 }
                $2 == "digest" && current == name { sub(/^sha256:/, "", $4); print $4 }' || true)"
        [ -z "$published" ] || return 0
    fi
    ask "$work/kept-sums.txt" fetch "$repo/releases/download/jq-$1/sha256sum.txt" || sums_rc=$?
    if [ "$sums_rc" = 0 ]; then
        published="$(listed_sum "$work/kept-sums.txt")"
    elif [ "$api_rc" = 2 ] && [ "$sums_rc" = 2 ]; then
        unanswered=true
    fi
}

refuse() { echo "::warning::the kept copy of jq is refused: $*" >&2; return 1; }

# Is there a kept copy, is it undamaged, and does its release vouch for it?
# The SHA-256 kept with it shows damage only: whoever can replace the one can
# replace the other (#669).
kept_is_good() {
    local got version
    [ -d "$kept" ] || return 1
    if ! grep -qxE '[0-9]+(\.[0-9]+)+[0-9A-Za-z.+-]*' "$kept/version" 2>/dev/null ||
        [ "$(wc -l < "$kept/version")" -ne 1 ] ||
        ! grep -qxE '[0-9a-f]{64}' "$kept/sha256" 2>/dev/null ||
        [ ! -f "$kept/$asset" ]; then
        refuse "it is not a whole copy"
        return 1
    fi
    got="$(sha_of "$kept/$asset")"
    if [ "$got" != "$(cat "$kept/sha256")" ]; then
        refuse "it does not match the SHA-256 kept with it"
        return 1
    fi
    version="$(cat "$kept/version")"
    ask_release "$version"
    if [ -n "$unanswered" ]; then
        echo "::warning::nothing outside the cache vouches for the kept copy of jq $version:" \
            "no host that publishes its SHA-256 answers" >&2
    elif [ -z "$published" ]; then
        refuse "jq $version could not be shown to publish a SHA-256 for $asset"
        return 1
    elif [ "$got" != "$published" ]; then
        refuse "its SHA-256 is $got, and jq $version published $published"
        return 1
    fi
}

if [ "$mode" = fetch ]; then
    # A second use of the action in one job starts clean.
    rm -rf "$work" "$kept"
    mkdir -p "$work"
    downloaded=false
    if attempt; then downloaded=true; fi
    say downloaded "$downloaded"
    say prefix "$prefix"
    # No entry is named `unnamed`, so then only the prefix can match.
    say key "$prefix${version:-unnamed}"
    exit 0
fi
[ "$mode" = install ] || { echo "install.sh: no such mode: $mode" >&2; exit 2; }

from="$fresh"
if [ ! -f "$fresh/sha256" ]; then
    if kept_is_good; then
        from="$kept"
        echo "::warning::installing jq $(cat "$kept/version") from the copy an earlier run" \
            "verified and kept, because $(cat "$work/why")" >&2
    else
        for wait in 60 120 180 ""; do
            [ -n "$wait" ] || die "$(cat "$work/why"), and no usable copy of $asset is kept"
            echo "$(cat "$work/why"), and no usable copy is kept; trying again in ${wait}s" >&2
            sleep "$wait"
            if attempt; then break; fi
        done
    fi
fi

mkdir -p "$work/bin"
jq="$work/bin/jq$exe"
cp "$from/$asset" "$jq"
chmod 0755 "$jq"
said="$("$jq" --version | tr -d '\r')"
native "$work/bin" >> "$GITHUB_PATH"
version="$(cat "$from/version")"
echo "installed $said, from $asset of release $version"
[ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "install-jq: $asset $version" >> "$GITHUB_STEP_SUMMARY"
say version "$said"
say path "$(native "$jq")"
if [ "$from" = "$fresh" ]; then
    rm -rf "$kept"
    cp -R "$fresh" "$kept"
    say key "$prefix$version"
    say fresh true
else
    say fresh false
fi
