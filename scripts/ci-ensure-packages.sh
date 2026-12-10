#!/usr/bin/env bash
# Install missing packages on Debian-based Linux runners.
set -euo pipefail

# The caller supplies privilege escalation when its environment requires it.
prefix=()
if [[ "${1:-}" == --via ]]; then
    prefix=("$2")
    shift 2
fi

# ubuntu_apt_options DIR: set APT_OPTIONS to the apt-get options that read
# Ubuntu's own source list alone, through a copy written into DIR, and that reach
# Ubuntu's mirrors over https on a self-hosted runner. A runner image carries
# third-party lists too, and one refusing a request fails a plain update before
# any project code runs: packages.microsoft.com answered 403 (#1427).
ubuntu_apt_options() {
    local source_list="${APT_UBUNTU_SOURCES:-/etc/apt/sources.list.d/ubuntu.sources}"
    local copy="$1/ubuntu.sources"
    if [ ! -f "$source_list" ]; then
        echo "ci-ensure-packages: $source_list is missing; there is no Ubuntu source list to read" >&2
        return 1
    fi
    # apt takes a source list's format from its suffix.
    if [ "${RUNNER_ENVIRONMENT:-}" = self-hosted ]; then
        sed -E 's@http://(archive|security|ports)[.]ubuntu[.]com/@https://\1.ubuntu.com/@g' \
            "$source_list" > "$copy" || return 1
    else
        cp "$source_list" "$copy" || return 1
    fi
    APT_OPTIONS=(
        -o "Dir::Etc::sourcelist=$copy"
        -o Dir::Etc::sourceparts=-
        -o Acquire::Retries=3
    )
}

package_installed() {
    local status
    status="$(dpkg-query -W -f='${db:Status-Status}' "$1" 2>/dev/null)" &&
        [[ "$status" == installed ]]
}

missing=()
for package in "$@"; do
    if package_installed "$package"; then
        continue
    fi
    if [[ "$package" == build-essential ]] &&
        package_installed gcc && package_installed g++ && package_installed make &&
        package_installed libc6-dev; then
        continue
    fi
    missing+=("$package")
done

# The options above need a directory that outlives this script's apt runs. A
# caller may name it (`CI_PACKAGES_SOURCES_DIR`), which is how the test knows
# the path the copy lands at; otherwise one is made and removed here.
sources_dir="${CI_PACKAGES_SOURCES_DIR:-}"
if [ -z "$sources_dir" ]; then
    sources_dir="$(mktemp -d)"
    trap 'rm -rf "$sources_dir"' EXIT
fi
APT_OPTIONS=()
ubuntu_apt_options "$sources_dir" || exit 1

if (( ${#missing[@]} )); then
    # One unreachable mirror is not a failed job. The install decides: it fails
    # when a needed package cannot be had from the sources that answered.
    "${prefix[@]}" apt-get "${APT_OPTIONS[@]}" update ||
        echo "::warning::apt-get update failed; installing from the sources that answered" >&2
    "${prefix[@]}" env DEBIAN_FRONTEND=noninteractive apt-get "${APT_OPTIONS[@]}" install -y --no-install-recommends "${missing[@]}"
fi
