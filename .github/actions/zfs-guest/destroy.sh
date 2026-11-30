#!/usr/bin/env bash
set -euo pipefail

.zfs-harness/scripts/vm.sh destroy
rm -rf -- "${FLTH_CACHE_DIR:?}" "${FLTH_STATE_DIR:?}"
rmdir -- "${FLTH_STATE_DIR%/*}"
