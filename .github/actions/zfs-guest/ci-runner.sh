#!/usr/bin/env bash
# Cargo invokes this after compiling. Only the combined test binary has cases
# that need the guest's kernel, privileges or /dev/zfs.
set -euo pipefail

binary="$1"
shift
case "${binary##*/}" in
    main-*) ;;
    *) exec "$binary" "$@" ;;
esac

guest_tests=(
    device_node_size::linux::a_loop_device_reports_its_real_length
    transfer_alias_edges::distinct_device_nodes_compare_device_numbers_within_their_kind
    transfer_exclusive::a_refusing_zpool_does_not_refuse_a_transfer_when_no_pool_is_imported
    transfer_exclusive::a_refusing_zpool_still_refuses_every_transfer_while_a_pool_is_imported
    transfer_exclusive::a_run_that_is_killed_aborts_or_panics_leaves_no_loop_device_mount_or_folder
    transfer_exclusive::btrfs_members_refuse_import_and_unrelated_devices_stay_usable
    transfer_exclusive::failed_host_mount_probes_refuse_import_with_input_unread
    transfer_exclusive::host_mounted_images_and_devices_refuse_import_with_input_unread
    transfer_exclusive::host_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not
    transfer_exclusive::zfs_pool_members_refuse_import_and_unrelated_devices_stay_usable
)

mkdir -p tmp
step="$(mktemp -d tmp/zfs-oracles.XXXXXXXX)"
trap 'rm -rf -- "$step"' EXIT
listed="$(LLVM_PROFILE_FILE="$step/list.profraw" "$binary" --list --exact "${guest_tests[@]}")"
host_args=()
for test in "${guest_tests[@]}"; do
    if ! grep -Fxq "$test: test" <<< "$listed"; then
        echo "ZFS guest test is missing from the binary: $test" >&2
        exit 1
    fi
    host_args+=(--skip "$test")
done
"$binary" --exact "${host_args[@]}" "$@"

# CI runners and the Debian 13 guest are x86-64 glibc. Copy just the ELF
# binary to the guest disk. These tests use guest-local scratch and do not
# read the Cargo manifest directory compiled into the binary.
install -m 755 "$binary" "$step/main"
guest_profiles=
if [[ ${LLVM_PROFILE_FILE+x} ]]; then
    # The host's cargo-llvm-cov merges these files after the guest stops.
    # Give guest PIDs their own filenames so they cannot collide with host PIDs.
    case "$LLVM_PROFILE_FILE" in
        "$PWD"/*)
            profile="${LLVM_PROFILE_FILE#"$PWD"/}"
            profile_prefix="${profile%/*}/guest-${step##*.}-"
            guest_profiles="$PWD/$profile_prefix"
            printf 'export LLVM_PROFILE_FILE=%q\n' "/repo/$profile_prefix%p-%m.profraw"
            ;;
        *)
            echo "Coverage profile path is outside the shared checkout: $LLVM_PROFILE_FILE" >&2
            exit 1 ;;
    esac
fi > "$step/run"
{
    cat <<'GUEST'
set -euo pipefail
: "${FLTH_RUN_ROOT:?The oracles require the harness guest}"
unset AM_FS_CORE_ALLOW_UNPRIVILEGED_SKIP
printf 'ZFS guest kernel: %s\n' "$(uname -r)"
zfs version
awk '/^MemTotal:|^MemAvailable:|^SwapTotal:|^SwapFree:/' /proc/meminfo
GUEST
    # shellcheck disable=SC2016  # FLTH_RUN_ROOT is set by the guest.
    printf 'install -m 755 %q "$FLTH_RUN_ROOT/core-oracles"\n' "$step/main"
    # exec preserves the shell PID. Child oracles write separate profiles.
    # shellcheck disable=SC2016
    printf 'echo "$$" > %q\n' "$step/pid"
    # shellcheck disable=SC2016
    printf 'exec "$FLTH_RUN_ROOT/core-oracles" --test-threads=1 --format pretty --exact'
    printf ' %q' "${guest_tests[@]}"
    printf '\n'
} >> "$step/run"

# Provisioning logs can exceed the tier's test-output budget. Keep them in
# the same artifact directory, with just libtest's output in the tier log.
mkdir -p tmp/logs
guest_log=tmp/logs/zfs-oracles.log
# shellcheck disable=SC2329  # EXIT trap
cleanup() {
    local status=$? teardown=0
    bash .github/actions/zfs-guest/destroy.sh >> "$guest_log" 2>&1 || teardown=$?
    if [[ -f "$step/results" ]]; then cat "$step/results"; fi
    if (( status == 0 )) && [[ -n "$guest_profiles" ]]; then
        local guest_pid
        if [[ -f "$step/pid" ]] && IFS= read -r guest_pid < "$step/pid" &&
            [[ "$guest_pid" =~ ^[1-9][0-9]*$ ]]; then
            local profiles=( "$guest_profiles$guest_pid-"*.profraw )
            if [[ ! -s "${profiles[0]}" ]]; then
                echo "ZFS guest wrote no coverage profile for oracle process $guest_pid." >&2
                status=1
            fi
        else
            echo "ZFS guest did not record the oracle process PID." >&2
            status=1
        fi
    fi
    if (( status != 0 || teardown != 0 )); then
        printf 'ZFS guest oracles failed (RAM %s, test exit %s, teardown exit %s). Full guest log: %s\n' \
            "$FLTH_SHARED_MEMORY" "$status" "$teardown" "$guest_log" >&2
        tail -n 25 "$guest_log" >&2
    fi
    rm -rf -- "$step"
    if (( status != 0 )); then exit "$status"; fi
    exit "$teardown"
}
printf 'Starting the %s RAM ZFS guest for:\n' "${FLTH_SHARED_MEMORY:?}"
printf '  %s\n' "${guest_tests[@]}"
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
.zfs-harness/scripts/vm.sh run "cd /repo && bash '$step/run' > '$step/results' 2>&1" > "$guest_log" 2>&1
