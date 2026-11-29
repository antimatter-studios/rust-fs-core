#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$root"/tests/fixtures/xfs/{disks.toml,make-clean.sh,zero-superblock.sh} "$work"

mkfs.xfs -V
resolve() {
    python3 "$root/scripts/fixture-image.py" --manifest "$work/disks.toml" "$@"
}

# Generate once, so both arms start with the same UUID and mkfs timestamps.
time seed=$(resolve --cache "$work/seed" clean)
digest=$(sha256sum "$seed")
sed -i 's/^from = "clean"$/from = "captured-clean"/' "$work/disks.toml"
cat >> "$work/disks.toml" <<EOF
[disk.captured-clean]
image = "$seed"
sha256 = "${digest%% *}"
EOF

measure() {
    local description=$1 start
    shift
    start=$(date +%s%N)
    "$@"
    local end
    end=$(date +%s%N)
    printf '%s milliseconds=%s\n' "$description" "$(((end - start) / 1000000))"
}

# Compare the same recipes and cache on a clean cache, changing the selection.
measure eager resolve --cache "$work/eager" bad-primary bad-secondary bad-third
measure demand resolve --cache "$work/demand" bad-primary
measure warm resolve --cache "$work/demand" bad-primary
for mode in eager demand; do
    du -B1 -s "$work/$mode"
    image=$(resolve --cache "$work/$mode" bad-primary)
    sha256sum "$image"
    blkid -p -o value -s TYPE "$seed" | grep -x xfs
    if blkid -p -o value -s TYPE "$image"; then
        echo "bad-primary was still recognised as XFS" >&2
        exit 1
    else
        [ "$?" -eq 2 ]
    fi
done
for name in bad-primary bad-secondary bad-third; do
    eager=$(resolve --cache "$work/eager" "$name")
    demand=$(resolve --cache "$work/demand" "$name")
    cmp "$eager" "$demand"
    printf '%s identical: ' "$name"
    sha256sum "$eager"
done
xfs_repair -n "$seed"
