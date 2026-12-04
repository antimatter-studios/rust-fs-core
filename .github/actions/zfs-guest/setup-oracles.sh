#!/usr/bin/env bash
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
# The guest's disk is a file on the host's SSDs, deleted after the run. Without
# these options apt writes 249 MB of package lists and caches. With them, 22 MB.
apt_options=(-o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache=
    -o Acquire::GzipIndexes=true -o Acquire::Languages=none
    -o Acquire::IndexTargets::deb-src::Sources::DefaultEnabled=false)
# The harness booted a kernel and initramfs it keeps on the host. btrfs-progs
# would have another initramfs built here, and no boot reads it.
printf '%s\n' 'update_initramfs=no' > /etc/initramfs-tools/update-initramfs.conf
apt-get "${apt_options[@]}" update
apt-get "${apt_options[@]}" install -y --no-upgrade --no-install-recommends sudo util-linux e2fsprogs fdisk udev btrfs-progs
modprobe loop
