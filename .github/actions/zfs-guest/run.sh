#!/usr/bin/env bash
set -euo pipefail

: "${FLTH_RUN_ROOT:?The CI tier must run in the harness guest}"
printf 'ZFS guest kernel: %s\n' "$(uname -r)"
zfs version
export RUSTUP_HOME=/var/lib/rust-fs-core/rustup CARGO_HOME=/var/lib/rust-fs-core/cargo
export PATH="/repo/$1:$CARGO_HOME/bin:$PATH"
export FS_CORE_ROOT=/repo
# Virtiofs reports the host owner's UID, even for fixture repos made in the guest.
export GIT_CONFIG_COUNT=2
export GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0=/repo
export GIT_CONFIG_KEY_1=safe.directory GIT_CONFIG_VALUE_1='/repo/tmp/*'
# Most of the suite's time is fixed waits, not work, so tests wait side by side.
# One core, 688 tests: 130 s with 1 thread, 72 to 76 s with 4; the largest process
# held 121 MiB, then 185 MiB. Tests that share mounts or pools hold HOST_STATE.
export RUNNER_OS=Linux CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=4
# The guest's disk is thrown away after the run. Line tables were 45% of the library's
# test build (227 MB with them, 124 MB without), all of it written to the host's SSDs.
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="bash /repo/.github/actions/zfs-guest/test-runner.sh"
# Use the guest-local disk for Cargo and keep the transcript and HTML report
# in the shared checkout, where the host's artifact steps can read them.
export CARGO_TARGET_DIR="$FLTH_RUN_ROOT/target"
cleanup() {
    df -h "$FLTH_RUN_ROOT" >&2 || true
    if [ -d "$CARGO_TARGET_DIR" ]; then
        du -sh "$CARGO_TARGET_DIR" >&2 || true
        rm -rf -- "$CARGO_TARGET_DIR"
    fi
}
trap cleanup EXIT
if [ -x "$1/cargo-llvm-cov" ]; then
    rustup component add llvm-tools-preview
fi
bash --noprofile --norc -eo pipefail "$1/run"
