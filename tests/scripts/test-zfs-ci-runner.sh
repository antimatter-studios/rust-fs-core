#!/usr/bin/env bash
# Exercise the CI runner and its cleanup with a fake harness. This never boots a VM.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
cd "$scratch"
mkdir -p .zfs-harness/scripts .github/actions/zfs-guest target
cp "$root/.github/actions/zfs-guest/destroy.sh" .github/actions/zfs-guest/
export EVENTS="$scratch/events" FLTH_SHARED_MEMORY=1536M
export FLTH_STATE_DIR="$scratch/guest/state" FLTH_CACHE_DIR="$scratch/guest/cache"
export LLVM_PROFILE_FILE="$PWD/target/core-%p-%m.profraw"

cat > target/main-stub <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
if [[ "$1" == --list ]]; then
    [[ "$2" == --exact && "$LLVM_PROFILE_FILE" == tmp/zfs-oracles.*/list.profraw ]]
    shift 2
    printf '%s: test\n' "$@"
else
    [[ "$1" == --exact && "$2" == --skip ]]
    [[ "$*" == *" --skip transfer_exclusive::zfs_pool_members_refuse_import_and_unrelated_devices_stay_usable --quiet" ]]
    echo host >> "$EVENTS"
fi
STUB
cat > .zfs-harness/scripts/vm.sh <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
case "$1" in
    run)
        echo guest >> "$EVENTS"
        [[ "$FLTH_SHARED_MEMORY" == 1536M ]]
        step=(tmp/zfs-oracles.*)
        test -x "$step/main"
        grep -q '^unset AM_FS_CORE_ALLOW_UNPRIVILEGED_SKIP$' "$step/run"
        profile="$PWD/target/guest-${step##*.}"
        if [[ "$FAKE_PROFILES" == uninstrumented ]]; then
            if grep -q '^export LLVM_PROFILE_FILE=' "$step/run"; then exit 1; fi
        else
            grep -Fxq "export LLVM_PROFILE_FILE=/repo/target/${profile##*/}-%p-%m.profraw" "$step/run"
        fi
        grep -Fxq 'echo "$$" > '"$step/pid" "$step/run"
        echo 1 > "$step/pid"
        case "${FAKE_PROFILES:-parent}" in
            parent) echo stub > "$profile-1-2.profraw" ;;
            child) echo stub > "$profile-11-2.profraw" ;;
            none | uninstrumented) ;;
        esac
        grep -q 'transfer_exclusive::zfs_pool_members_refuse_import_and_unrelated_devices_stay_usable$' "$step/run"
        echo 'oracle transcript' > "$step/results"
        echo 'harness provisioning output'
        exit "${FAKE_STATUS:-0}"
        ;;
    destroy)
        echo destroy >> "$EVENTS"
        ;;
    *) exit 99 ;;
esac
STUB
chmod +x target/main-stub .zfs-harness/scripts/vm.sh

for fixture in uninstrumented:0 parent:0 child:1 none:1 none:137; do
    fake_profiles="${fixture%:*}"
    expected="${fixture#*:}"
    mkdir -p "$FLTH_STATE_DIR"
    : > "$EVENTS"
    status=0
    fake_status="$expected"
    if (( expected == 1 )); then fake_status=0; fi
    (
        if [[ "$fake_profiles" == uninstrumented ]]; then unset LLVM_PROFILE_FILE; fi
        FAKE_STATUS="$fake_status" FAKE_PROFILES="$fake_profiles" bash "$root/.github/actions/zfs-guest/ci-runner.sh" \
            target/main-stub --quiet
    ) > "$scratch/console" 2>&1 || status=$?
    if [[ "$status" != "$expected" ]]; then
        printf 'Profiles %s with guest status %s exited %s, expected %s\n' \
            "$fake_profiles" "$fake_status" "$status" "$expected" >&2
        cat "$scratch/console" >&2
        exit 1
    fi
    [[ "$(cat "$EVENTS")" == $'host\nguest\ndestroy' ]]
    [[ ! -e "$scratch/guest" ]]
    grep -q 'oracle transcript' "$scratch/console"
    grep -q 'harness provisioning output' tmp/logs/zfs-oracles.log
    if (( expected == 0 )); then
        if grep -q 'harness provisioning output' "$scratch/console"; then exit 1; fi
    elif (( expected == 1 )); then
        grep -q 'wrote no coverage profile for oracle process 1' "$scratch/console"
    else
        grep -q 'RAM 1536M, test exit 137' "$scratch/console"
        grep -q 'transfer_exclusive::zfs_pool_members_refuse_import_and_unrelated_devices_stay_usable' "$scratch/console"
    fi
    # The always() step can run after normal cleanup without opening another VM.
    bash .github/actions/zfs-guest/destroy.sh
    [[ "$(cat "$EVENTS")" == $'host\nguest\ndestroy' ]]
done

echo 'ZFS CI runner isolates host execution and tears down the oracle guest on success or failure'
