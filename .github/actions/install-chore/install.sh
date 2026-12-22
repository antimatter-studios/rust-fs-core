#!/usr/bin/env bash
# The install-chore action's two halves; action.yml runs both, with the
# cache steps between them, and says why each exists.
#
#   install.sh fetch     name the newest release and download it, once
#   install.sh install   install what `fetch` verified, or else the kept copy,
#                        or else wait for the download, or fail
#
# `fetch` never waits out an outage: a kept copy is better than six minutes
# of sleeping. It exits 0 with `downloaded=false` when a host is down, and
# non-zero only for a definite answer that no wait and no copy may hide: an
# unsupported platform, or bytes that fail their checksum.
set -euo pipefail

mode="${1:?usage: install.sh fetch|install}"

case "$(uname -s)" in
    Linux)  os=linux ;;
    Darwin) os=darwin ;;
    *)
        echo "::error::chore publishes linux and darwin builds only, and this" \
             "runner reports $(uname -s). Guard the step with" \
             "\`if: runner.os != 'Windows'\` and do whatever it was going to do" \
             "another way." >&2
        exit 1
        ;;
esac
# The release names these `x86_64` and `arm64`. `uname -m` says
# `arm64` on darwin and `aarch64` on linux for the same machine,
# and `amd64` is what people type from memory -- getting this
# wrong is the 404 in chore#52.
case "$(uname -m)" in
    x86_64 | amd64)  arch=x86_64 ;;
    aarch64 | arm64) arch=arm64 ;;
    *)
        echo "::error::no chore build for $(uname -m)" >&2
        exit 1
        ;;
esac

repo="https://github.com/antimatter-studios/chore"
api_base="${GITHUB_API_URL:-https://api.github.com}/repos/antimatter-studios/chore"
work="${RUNNER_TEMP:?}/install-chore"
# Must match the `path:` of action.yml's cache steps.
kept="${GITHUB_WORKSPACE:?}/.install-chore-cache"

# Print each hop's status and host from the headers curl dumped, so a
# failure names the host that caused it. Never the Location itself: the
# storage host's carries a signature.
hops() {
    awk -v start="$1" '
        function hostname(url) {
            sub(/^https?:/, "", url)
            if (url !~ /^\/\//) return ""
            sub(/^\/\//, "", url)
            sub(/[\/?#].*$/, "", url)
            sub(/^.*@/, "", url)
            sub(/:[0-9]+$/, "", url)
            return url ~ /^[A-Za-z0-9.-]+$/ ? url : ""
        }
        BEGIN { host = first = hostname(start) }
        { sub(/\r$/, "") }
        /^HTTP\// {
            # A proxy answers CONNECT itself; that is not a hop.
            status = $0 ~ /[Cc]onnection established$/ ? 0 : $2 + 0
            next_host = ""
        }
        tolower($0) ~ /^location:/ {
            location = $0
            sub(/^[^:]*:[ \t]*/, "", location)
            next_host = hostname(location)
        }
        /^$/ {
            if (status >= 200 && host != "") printf "%d from %s\n", status, host
            if (status >= 300 && status < 400) {
                if (next_host != "") host = next_host
            } else if (status >= 200) host = first
            status = 0
        }'
}

# GitHub's release download answers an occasional HTTP 500, and a
# proxy in front of it answers 502, so every fetch retries on any
# error. The bounds keep a host that accepts a connection and then says
# nothing from holding the job, which would delay the kept copy.
download() {
    local url="$1" rc=0
    shift
    mkdir -p "$work"
    : > "$work/headers"
    curl -fsSL --retry 5 --retry-all-errors --retry-delay 2 \
        --connect-timeout 15 --max-time 120 --retry-max-time 60 \
        --dump-header "$work/headers" "$@" "$url" || rc=$?
    hops "$url" < "$work/headers" >&2
    return "$rc"
}
# A GitHub REST API call, authenticated with the job's token when it
# has one. The token never reaches the storage host a call
# redirects to, because curl drops an Authorization header when a
# redirect changes host.
rest() {
    if [ -n "${GH_TOKEN:-}" ]; then
        download "$@" -H "Authorization: Bearer $GH_TOKEN"
    else
        download "$@"
    fi
}

# ONE FETCH IS NOT ENOUGH FOR AN OUTAGE. On 2026-11-09 the storage
# host answered HTTP 504 to every attempt at the release download
# for minutes, and curl's five retries span seconds
# (fs-linux-test-harness#212). With no kept copy to install, waiting and
# trying the whole thing again, six minutes in all, is what is left.
ladder() {
    local what="$1" wait
    shift
    for wait in 60 120 180 ""; do
        if "$@"; then return 0; fi
        [ -n "$wait" ] || break
        echo "::warning::$what; trying again in ${wait}s" >&2
        sleep "$wait"
    done
    return 1
}
# The same call without the wait, for `fetch`.
once() {
    shift
    "$@"
}

# WHICH RELEASE. `releases/latest` redirects to the newest tag, and
# the redirect's target is what names it, so nothing here holds a
# version that can disagree with the release the files come from.
# The redirect is retried like any download; when a proxy drops it
# instead, the REST API names the same release as a document.
tag=""
name_tag() {
    local redirect json
    redirect="$(download "$repo/releases/latest" -o /dev/null -w '%{url_effective}' || true)"
    case "$redirect" in
        */releases/tag/v[0-9]*) tag="${redirect##*/}"; return 0 ;;
    esac
    json="$(rest "$api_base/releases/latest" -H 'Accept: application/vnd.github+json' || true)"
    tag="$(printf '%s' "$json" |
        sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')"
    case "$tag" in
        v[0-9]*) return 0 ;;
    esac
    tag=""
    return 1
}

# Both files come from the tag the redirect named, not from
# `latest/download` a second time: a release published between the
# two fetches would make the tarball and its checksum describe
# different releases, and the check would fail for no fault of ours.
use_tag() {
    version="${tag#v}"
    base="$repo/releases/download/$tag"
    tarball="chore-${version}-${os}-${arch}.tar.gz"
}

# one attempt at a release file, then the same file through the
# REST API's asset endpoint. A release download that fails on its
# own is answered that way without a wait; both paths redirect to
# the same storage host, so an outage there fails both at once and
# is the kept copy's, or the ladder's, to cover.
release_json=""
try_asset() {
    local name="$1" out="$2" url
    # `curl -f` turns a 404 into a non-zero exit instead of a 9-byte
    # "Not Found" that `tar` then fails to read, which is the
    # failure that reads as a corrupt archive.
    if download "$base/$name" -o "$out"; then
        return 0
    fi
    echo "::warning::the release download of $name failed; fetching it through the GitHub REST API" >&2
    if [ -z "$release_json" ]; then
        release_json="$(rest "$api_base/releases/tags/$tag" \
            -H 'Accept: application/vnd.github+json')" || {
            release_json=""
            echo "the REST API lookup of $tag failed" >&2
            return 1
        }
    fi
    # The asset's own API url, which comes before its name in each
    # asset. awk reads to the end, so no writer in the pipe dies of
    # SIGPIPE.
    # shellcheck disable=SC2020 # one newline per delimiter, on purpose
    url="$(printf '%s\n' "$release_json" | tr ',{}[]' '\n\n\n\n\n' |
        awk -v want="$name" '
            { sub(/^[ \t]+/, ""); sub(/[ \t]+$/, "") }
            /^"url": *"[^"]*\/releases\/assets\/[0-9]+"$/ {
                u = $0; sub(/^"url": *"/, "", u); sub(/"$/, "", u)
            }
            /^"name": *"/ {
                n = $0; sub(/^"name": *"/, "", n); sub(/"$/, "", n)
                if (n == want && u != "" && !found) { print u; found = 1 }
            }')"
    # A release the API read and does not have this asset for is a
    # definite answer, not something to wait on: it does not
    # publish this platform.
    [ -n "$url" ] || {
        echo "::error::$tag has no asset named $name -- it does not" \
             "publish ${os}-${arch}." >&2
        exit 1
    }
    rest "$url" -H 'Accept: application/octet-stream' -o "$out"
}

# macOS has no sha256sum; `shasum -a 256` reads the same format.
# Verified rather than trusted: the tarball is fetched over the
# network into a job that then runs it.
if command -v sha256sum >/dev/null 2>&1; then
    check() { sha256sum -c -; }
else
    check() { shasum -a 256 -c -; }
fi

# The downloaded tarball matches its release's checksums.txt, or the job
# fails: a mismatch is never answered with a kept copy.
verify_download() {
    line="$(grep " ${tarball}\$" "$work/checksums.txt" || true)"
    [ -n "$line" ] || {
        echo "::error::$tarball is not listed in checksums.txt for $tag" >&2
        exit 1
    }
    (cd "$work" && printf '%s\n' "$line" | check)
}

# Lay the verified tarball out for the cache: the tarball, the version it
# is, and the SHA-256 it was just checked against.
keep() {
    rm -rf "$kept"
    mkdir -p "$kept"
    cp "$work/$tarball" "$kept/$tarball"
    printf '%s\n' "$version" > "$kept/version"
    printf '%s\n' "${line%% *}" > "$kept/sha256"
}

# Is there a kept copy, and is it what was verified when it was kept? Its
# version names a file, so it is held to a version's own characters.
# Sets version and tarball only for a copy that is.
take_kept() {
    local v h t
    [ -d "$kept" ] || return 1
    v="$(cat "$kept/version" 2>/dev/null || true)"
    h="$(cat "$kept/sha256" 2>/dev/null || true)"
    t="chore-${v}-${os}-${arch}.tar.gz"
    if printf '%s\n' "$v" | grep -qxE '[0-9]+(\.[0-9]+)+([-+][0-9A-Za-z.+-]+)?' &&
        printf '%s\n' "$h" | grep -qxE '[0-9a-f]{64}' &&
        [ -f "$kept/$t" ] &&
        (cd "$kept" && printf '%s  %s\n' "$h" "$t" | check); then
        cp "$kept/$t" "$work/$t"
        version="$v"
        tarball="$t"
        return 0
    fi
    echo "::warning::the kept copy of chore is refused: it does not match the SHA-256 kept with it" >&2
    return 1
}

say() { echo "$1=$2" >> "$GITHUB_OUTPUT"; }

if [ "$mode" = fetch ]; then
    # A second use of the action in one job starts clean.
    rm -rf "$work" "$kept"
    mkdir -p "$work"
    prefix="install-chore-v1-${os}-${arch}-"
    say prefix "$prefix"
    downloaded=false
    if once "" name_tag; then
        use_tag
        echo "$tag" > "$work/tag"
        say key "$prefix$version"
        if once "" try_asset "$tarball" "$work/$tarball" &&
            once "" try_asset checksums.txt "$work/checksums.txt"; then
            verify_download
            downloaded=true
        fi
    else
        # No entry has this key, so only the prefix can match.
        say key "${prefix}unnamed"
    fi
    say downloaded "$downloaded"
    exit 0
fi

[ "$mode" = install ] || { echo "install.sh: no such mode: $mode" >&2; exit 2; }

if [ -f "$work/tag" ]; then
    tag="$(cat "$work/tag")"
    why="the newest release, ${tag#v}, cannot be downloaded"
else
    why="the newest release cannot be named"
fi

fresh=true
if [ "${CHORE_DOWNLOADED:-}" = true ]; then
    use_tag
    line="$(grep " ${tarball}\$" "$work/checksums.txt")"
elif take_kept; then
    fresh=false
    echo "::warning::installing chore $version from the copy an earlier run verified and kept, because $why" >&2
else
    echo "no usable kept copy of chore for ${os}-${arch}, and $why; waiting for the download" >&2
    if [ -z "$tag" ]; then
        ladder "the newest chore release cannot be named" name_tag || {
            echo "::error::the newest chore release cannot be named: the" \
                 "\`releases/latest\` redirect and the REST API both named nothing" \
                 "after six minutes of trying, and no usable copy of an earlier" \
                 "release is kept for ${os}-${arch}." >&2
            exit 1
        }
    fi
    use_tag
    ladder "every path to $tarball failed" try_asset "$tarball" "$work/$tarball" || {
        echo "::error::cannot download $tarball from $base, and no usable copy" \
             "of an earlier release is kept for ${os}-${arch}" >&2
        exit 1
    }
    ladder "every path to checksums.txt failed" try_asset checksums.txt "$work/checksums.txt" || {
        echo "::error::cannot download checksums.txt from $base" >&2
        exit 1
    }
    verify_download
fi

mkdir -p "$work/unpacked"
tar -xzf "$work/$tarball" -C "$work/unpacked"
bin="$(find "$work/unpacked" -type f -name chore -perm -u+x | head -1)"
[ -n "$bin" ] || {
    echo "::error::no chore binary inside $tarball" >&2
    exit 1
}

dest="${CHORE_DESTINATION:-$HOME/.local/bin}"
# mkdir THEN install, because BSD install has no -D: on macOS
# `install -D` is an unknown option, not a request to make the parent.
mkdir -p "$dest"
install -m 0755 "$bin" "$dest/chore"
echo "$dest" >> "$GITHUB_PATH"

said="$("$dest/chore" --version | head -1)"
echo "$said"
say path "$dest/chore"
say version "$said"
if [ "$fresh" = true ]; then
    keep
    say key "install-chore-v1-${os}-${arch}-$version"
fi
say fresh "$fresh"
