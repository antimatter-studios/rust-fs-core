#!/usr/bin/env bash
set -euo pipefail

if ! .zfs-harness/scripts/vm.sh destroy; then
    # Vagrant can return before QEMU leaves the process table on a busy runner.
    echo 'Retrying ZFS guest teardown after QEMU has had time to exit.' >&2
    sleep 5
    .zfs-harness/scripts/vm.sh destroy
fi
rm -rf -- "${FLTH_CACHE_DIR:?}" "${FLTH_STATE_DIR:?}"
rmdir -- "${FLTH_STATE_DIR%/*}"
