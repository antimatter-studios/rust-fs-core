#!/usr/bin/env bash
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends build-essential ca-certificates curl git     sudo util-linux e2fsprogs fdisk udev btrfs-progs python3-yaml
modprobe loop

cd /repo
export RUSTUP_HOME=/var/lib/rust-fs-core/rustup CARGO_HOME=/var/lib/rust-fs-core/cargo
# The harness mounts this checkout at /repo before Cargo is installed.
FS_CORE_ROOT=/repo bash scripts/core.sh guest-rust-toolchain
