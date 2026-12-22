#!/usr/bin/env bash
# Build $TOOL from crates.io when GitHub's release storage is down, and say
# in `installed` whether it did. action.yml says why.
set -euo pipefail

name="${TOOL%%@*}"
version=""
case "$TOOL" in *@*) version="${TOOL#*@}" ;; esac
case "$version" in
    *[!0-9A-Za-z.+-]*)
        echo "::error::not a version: $version" >&2
        exit 1
        ;;
esac

# One asset of the tool's own release, whatever this runner is: the question
# is whether the host answers, and it is the same host for every platform.
linux=x86_64-unknown-linux-musl.tar.gz
case "$name" in
    cargo-llvm-cov)      repo=taiki-e/cargo-llvm-cov           tag=v ;;
    cargo-semver-checks) repo=obi1kenobi/cargo-semver-checks   tag=v ;;
    cargo-deny)          repo=EmbarkStudios/cargo-deny         tag="" ;;
    *)
        echo "::error::cargo-tool-outage does not know where $name is released;" \
             "add it to install.sh" >&2
        exit 1
        ;;
esac

say() { echo "installed=$1" >> "$GITHUB_OUTPUT"; }

# The status of the last answer, 000 for none. Bounded, so a host that
# accepts a connection and says nothing cannot hold the job.
ask() {
    curl -fsSL --retry 3 --retry-all-errors --retry-delay 2 \
        --connect-timeout 10 --max-time 20 --retry-max-time 45 \
        -o /dev/null "$@" || true
}

newest="$version"
if [ -z "$newest" ]; then
    # `releases/latest` redirects to the newest tag.
    newest="$(ask -w '%{url_effective}' "https://github.com/$repo/releases/latest")"
    newest="${newest##*/}"
    newest="${newest#v}"
fi
case "$name" in
    cargo-deny) asset="$name-$newest-$linux" ;;
    *)          asset="$name-$linux" ;;
esac
status="$(ask -r 0-0 -w '%{http_code}' \
    "https://github.com/$repo/releases/download/$tag$newest/$asset")"

case "$status" in
    000 | 408 | 429 | 5??) ;;
    2??)
        echo "the release storage is up; $name is left to the next step"
        say false
        exit 0
        ;;
    *)
        # An answer about this file, not an outage: not ours to paper over.
        echo "$asset of $repo $tag$newest answered HTTP $status, which is not" \
             "an outage; $name is left to the next step"
        say false
        exit 0
        ;;
esac

echo "::warning::the release storage is down (HTTP $status); building $TOOL from crates.io instead" >&2
# Its own target directory, so the job's holds only what the job built.
build="${RUNNER_TEMP:?}/cargo-tool-outage"
CARGO_TARGET_DIR="$build" cargo install --locked "$TOOL"
rm -rf "$build"

bin="${CARGO_HOME:-$HOME/.cargo}/bin"
echo "$bin" >> "$GITHUB_PATH"
export PATH="$bin:$PATH"
said="$(cargo "${name#cargo-}" --version)"
echo "$said"
if [ -n "$version" ] && [ "${said##* }" != "$version" ]; then
    echo "::error::asked for $name $version and got: $said" >&2
    exit 1
fi
say true
