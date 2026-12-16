#!/usr/bin/env bash
# A published baseline must build with its shipped lockfile when requested.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
export SEMVER_FIXTURE="$scratch"
export FS_CORE_CALLER="$scratch/current"
export PATH="$scratch/bin:$PATH"

published="$scratch/archive/driver-0.7.0"
mkdir -p "$scratch/bin" "$FS_CORE_CALLER" "$published"
printf '[package]\nname = "driver"\nversion = "0.7.1"\n' >"$FS_CORE_CALLER/Cargo.toml"
printf '[package]\nname = "driver"\nversion = "0.7.0"\n' >"$published/Cargo.toml"
printf 'core 0.5.2\n' >"$published/Cargo.lock"
printf 'core 0.7.0\n' >"$FS_CORE_CALLER/Cargo.lock"

cat >"$scratch/bin/curl" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
case "${@: -1}" in
    https://crates.io/api/v1/crates/driver)
        cat <<'JSON'
{"versions":[{"num":"0.8.0","yanked":false},{"num":"0.7.1","yanked":true},{"num":"0.7.0","yanked":false}]}
JSON
        ;;
    https://static.crates.io/crates/driver/driver-0.7.0.crate)
        tar -czf - -C "$SEMVER_FIXTURE/archive" driver-0.7.0
        ;;
    *) echo "unexpected crates.io request: ${@: -1}" >&2; exit 1 ;;
esac
STUB

cat >"$scratch/bin/cargo" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
case "$*" in
    'semver-checks --version') echo 'cargo-semver-checks 0.50.0' ;;
    metadata*)
        echo '{"packages":[{"name":"driver","features":{"cli":[],"default":[],"nightly":[]}}]}'
        ;;
    rustdoc*)
        [[ " $* " == *' --locked '* && " $* " == *' --lib '* ]]
        [[ " $* " == *' --features cli '* && " $* " != *'nightly'* ]]
        [[ " $* " == *' --output-format=json '* ]]
        [[ "$(cat Cargo.lock)" == 'core 0.5.2' ]]
        mkdir -p "$CARGO_TARGET_DIR/doc"
        printf 'baseline with core 0.5.2\n' >"$CARGO_TARGET_DIR/doc/driver_lib.json"
        ;;
    'semver-checks check-release --package driver'*)
        [[ "$PWD" == "$FS_CORE_CALLER" && "$(cat Cargo.lock)" == 'core 0.7.0' ]]
        if [ "${SEMVER_CHECK_LOCKED_BASELINE:-0}" = 1 ]; then
            [[ "$*" == *' --baseline-rustdoc '* ]] || {
                echo 'expected locked baseline rustdoc in the semver comparison' >&2
                exit 1
            }
            [[ "$(cat "${@: -1}")" == 'baseline with core 0.5.2' ]]
        else
            [ "$#" -eq 4 ]
        fi
        ;;
    *) echo "unexpected cargo invocation: $*" >&2; exit 1 ;;
esac
STUB
chmod +x "$scratch/bin/cargo" "$scratch/bin/curl"

SEMVER_CHECK_LOCKED_BASELINE=0 bash "$repo/scripts/semver-check.sh"
SEMVER_CHECK_LOCKED_BASELINE=1 bash "$repo/scripts/semver-check.sh"

rm "$published/Cargo.lock"
if error="$(SEMVER_CHECK_LOCKED_BASELINE=1 bash "$repo/scripts/semver-check.sh" 2>&1)"; then
    echo 'semver-check accepted an archive without Cargo.lock' >&2
    exit 1
fi
[[ "$error" == *'driver 0.7.0 did not ship Cargo.lock'* ]] || {
    echo "$error" >&2
    exit 1
}

echo 'PASS  published semver baselines can build with their shipped lockfile'
