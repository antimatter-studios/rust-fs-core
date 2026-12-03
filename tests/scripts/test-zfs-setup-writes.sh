#!/usr/bin/env bash
# The ZFS guest's setup writes little: the guest's disk is on the host's SSDs
# and is thrown away. Runs the setup with stand-in tools and boots nothing.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
mkdir -p "$scratch/bin" "$scratch/etc/initramfs-tools"
export LOG="$scratch/log" CONF="$scratch/etc/initramfs-tools/update-initramfs.conf"
for tool in apt-get modprobe; do
    cat > "$scratch/bin/$tool" <<'STUB'
#!/usr/bin/env bash
echo "${0##*/} initramfs=$(cat "$CONF" 2>/dev/null || true) $*" >> "$LOG"
STUB
done
chmod +x "$scratch/bin/"*
sed "s#/etc/#$scratch/etc/#g" "$root/.github/actions/zfs-guest/setup-oracles.sh" > "$scratch/setup.sh"
PATH="$scratch/bin:$PATH" bash "$scratch/setup.sh"

fail() { echo "FAIL  $1" >&2; cat "$LOG" >&2; exit 1; }
[[ "$(grep -c '^apt-get ' "$LOG")" == 2 ]] || fail "the setup updates once and installs once"
for option in Dir::Cache::pkgcache= Dir::Cache::srcpkgcache= Acquire::GzipIndexes=true Acquire::Languages=none \
    Acquire::IndexTargets::deb-src::Sources::DefaultEnabled=false; do
    [[ "$(grep '^apt-get ' "$LOG" | grep -c -- "-o $option")" == 2 ]] || fail "apt is not given $option"
done
install="$(grep ' install ' "$LOG")"
[[ "$install" == *" --no-upgrade "* ]] || fail "the install upgrades packages the guest already has"
[[ "$install" == *"initramfs=update_initramfs=no "* ]] || fail "the install rebuilds an initramfs no boot reads"
for package in sudo util-linux e2fsprogs fdisk udev btrfs-progs; do
    [[ " $install " == *" $package "* ]] || fail "the install leaves out $package"
done
grep -q '^modprobe .* loop$' "$LOG" || fail "the loop module is not loaded"
echo 'PASS  the ZFS guest setup keeps its writes small'
