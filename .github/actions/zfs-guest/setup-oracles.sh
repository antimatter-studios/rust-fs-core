#!/usr/bin/env bash
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends sudo util-linux e2fsprogs fdisk udev btrfs-progs
modprobe loop
