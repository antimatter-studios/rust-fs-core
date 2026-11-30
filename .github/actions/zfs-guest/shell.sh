#!/usr/bin/env bash
# Actions passes its rendered step script as the only argument.
set -euo pipefail
mkdir -p tmp
step="$(mktemp -d tmp/zfs-step.XXXXXXXX)"
trap 'rm -rf -- "$step"' EXIT

# Only pass the workflow's test controls, not the host runner environment.
{
    for name in AM_FS_CORE_ALLOW_UNPRIVILEGED_SKIP EXPECT_OVERFLOW_CHECKS RUSTFLAGS CARGO_TERM_COLOR; do
        if [[ -v "$name" ]]; then
            printf 'export %s=%q\n' "$name" "${!name}"
        fi
    done
    cat "$1"
} > "$step/run"

# Reuse the coverage binary provisioned by the existing install action. The
# Rust compiler and its matching LLVM tools come from the guest's toolchain.
if command -v cargo-llvm-cov >/dev/null; then
    install -m 755 "$(command -v cargo-llvm-cov)" "$step/cargo-llvm-cov"
fi

.zfs-harness/scripts/vm.sh run "cd /repo && bash .github/actions/zfs-guest/run.sh '$step'"
