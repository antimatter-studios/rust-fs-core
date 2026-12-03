#!/usr/bin/env bash
set -euo pipefail

# The Cargo runner normally tears the guest down before returning to Cargo.
# The workflow's always() step can retry cleanup after an interrupted run.
: "${FLTH_STATE_DIR:?}"
[[ -d "${FLTH_STATE_DIR%/*}" ]] || exit 0

if ! .zfs-harness/scripts/vm.sh destroy; then
    # Vagrant can return before QEMU leaves the process table on a busy runner.
    echo 'Retrying ZFS guest teardown after QEMU has had time to exit.' >&2
    sleep 5
    .zfs-harness/scripts/vm.sh destroy
fi
rm -rf -- "${FLTH_CACHE_DIR:?}" "${FLTH_STATE_DIR:?}"
rmdir -- "${FLTH_STATE_DIR%/*}"
