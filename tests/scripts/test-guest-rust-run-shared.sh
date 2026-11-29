#!/usr/bin/env bash
# Two runs of one driver at once in one shared guest, from different trees:
# each builds and tests its own tree and its own pin of a sibling (#437).
#
# Reproduce the harness's shared guest mounts. Each run has a private
# namespace and sees its own tree at /repo, share at /share, and lease of
# /var/cache. The copy of the tree is also visible at FLTH_RUN_ROOT/tree.
# Use real offline Cargo builds to check what each run actually tests.
#
# Every source is dated before either build, which is a tree checked out
# earlier than the other branch's last build: cargo takes outputs newer than
# the sources for fresh, whichever tree they were built from.
#
# It needs Linux, util-linux's unshare and the right to make a mount
# namespace (root, passwordless sudo, or unprivileged user namespaces).
# Missing any, it fails.
#
#   bash tests/scripts/test-guest-rust-run-shared.sh
# shellcheck disable=SC2015  # ok() always succeeds: `A && ok || bad` is if/else
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fails=0
passed=0
ok() { passed=$((passed + 1)); }
bad() { echo "FAIL  $1" >&2; fails=$((fails + 1)); }
need() { echo "FAIL  $1 is required to run this test" >&2; exit 1; }

for tool in flock unshare mount setpriv; do
    command -v "$tool" >/dev/null 2>&1 || need "$tool (Linux, util-linux)"
done

# How a mount namespace is made here. Through root or sudo, the run drops
# back to this user once its mounts are made, so what it writes is ours.
uid="$(id -u)"
gid="$(id -g)"
drop=(setpriv "--reuid=$uid" "--regid=$gid" --clear-groups)
if [ "$uid" -eq 0 ]; then
    isolate=(unshare --mount --propagation private)
    drop=()
elif sudo -n unshare --mount true >/dev/null 2>&1; then
    isolate=(sudo -n unshare --mount --propagation private)
elif unshare --user --map-root-user --mount true >/dev/null 2>&1; then
    isolate=(unshare --user --map-root-user --mount --propagation private)
    drop=()
else
    need "the right to make a mount namespace (root, 'sudo -n', or user namespaces)"
fi

# The real cargo and rustc, by path: the run points RUSTUP_HOME and
# CARGO_HOME at the guest's own, where only the stubs below are.
command -v rustc >/dev/null 2>&1 || need "rustc (the toolchain rust-toolchain.toml pins)"
sysroot="$(cd "$REPO" && rustc --print sysroot)" || need "rustc's sysroot"
[ -x "$sysroot/bin/cargo" ] || need "cargo in $sysroot/bin"

mkdir -p "$REPO/tmp"
SANDBOX="$(mktemp -d "$REPO/tmp/guest-rust-run-shared.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM
GUEST="$SANDBOX/guest"
VAR="$GUEST/var"
mkdir -p "$GUEST/repo" "$GUEST/share" "$VAR/cache" \
    "$SANDBOX/consumer-cache" "$SANDBOX/concurrent-cache"

# A rustup that has the toolchain whenever it is asked, so nothing is
# downloaded.
STUBS="$SANDBOX/stubs"
mkdir -p "$STUBS"
cat > "$STUBS/rustup" <<'STUB'
#!/usr/bin/env bash
case "${1:-}" in
    --version) echo "rustup 1.28.2 (stub)" ;;
    toolchain)
        mkdir -p "$RUSTUP_HOME/toolchains/$3-x86_64-unknown-linux-gnu"
        touch "$RUSTUP_HOME/toolchains/$3-x86_64-unknown-linux-gnu/.complete"
        ;;
    default) echo "$2" > "$RUSTUP_HOME/default" ;;
    run) echo "cargo 1.95.0 (stub)" ;;
    *) exit 2 ;;
esac
STUB
cat > "$STUBS/cargo" <<'STUB'
#!/usr/bin/env bash
echo "cargo 1.95.0 (stub)"
STUB
cat > "$STUBS/curl" <<STUB
#!/usr/bin/env bash
cat <<'INIT'
mkdir -p "\$CARGO_HOME/bin"
cp "$STUBS/rustup" "$STUBS/cargo" "\$CARGO_HOME/bin/"
INIT
STUB
chmod +x "$STUBS"/*

# THE SUITE: build from the working directory selected by the script and say what
# the binary it built holds.
cat > "$SANDBOX/suite" <<'STUB'
#!/usr/bin/env bash
set -eu
# Both concurrent suites must reach this point before either builds.
if [ -n "${READY_DIR:-}" ]; then
    touch "$READY_DIR/$SUITE_NAME"
    timeout 30 bash -c 'until [ -f "$1/alpha" ] && [ -f "$1/bravo" ]; do sleep 0.05; done' wait "$READY_DIR"
fi
RUSTC="$SYSROOT/bin/rustc" "$SYSROOT/bin/cargo" build --offline --quiet
"$CARGO_TARGET_DIR/debug/driver" > "$SUITE_REPORT"
STUB
chmod +x "$SANDBOX/suite"

# tree NAME ID -- a branch of the driver and the share its host staged: the
# same package names and versions as every other, with NAME in both sources.
tree() {
    local at="$SANDBOX/runs/$2"
    mkdir -p "$at/tree/scripts" "$at/tree/src" "$at/share/siblings/rust-sib/src"
    cp "$REPO/scripts/core.sh" "$at/tree/scripts/core.sh"
    printf '[toolchain]\nchannel = "1.95.0"\n' > "$at/tree/rust-toolchain.toml"
    cat > "$at/tree/Cargo.toml" <<'TOML'
[package]
name = "driver"
version = "0.1.0"
edition = "2021"

[dependencies]
rust-sib = { path = "../rust-sib" }

[workspace]
TOML
    cat > "$at/share/siblings/rust-sib/Cargo.toml" <<'TOML'
[package]
name = "rust-sib"
version = "0.1.0"
edition = "2021"
TOML
    printf 'fn main() {\n    println!("tree %s, sibling {}", rust_sib::PIN);\n}\n' "$1" > "$at/tree/src/main.rs"
    printf 'pub const PIN: &str = "%s";\n' "$1" > "$at/share/siblings/rust-sib/src/lib.rs"
    find "$at" -exec touch -t 202001010000 {} +
}

# start NAME ID CACHE [READY_DIR] -- one run with the specified cache lease.
start() {
    local at="$SANDBOX/runs/$2"
    # shellcheck disable=SC2016  # expanded by the inner bash
    "${isolate[@]}" bash -c '
        set -eu
        mount --bind "$1/tree" "$2/repo"
        mount --bind "$1/share" "$2/share"
        mount --bind "$3" "$2/var/cache"
        shift 3
        cd "$1"
        shift
        exec "$@"
    ' run "$at" "$GUEST" "$3" "$GUEST/repo" \
        ${drop[@]+"${drop[@]}"} env PATH="$STUBS:$PATH" FS_CORE_ROOT="$REPO" \
        FLTH_GUEST=1 FLTH_RUN_ROOT="$at" READY_DIR="${4:-}" SUITE_NAME="$1" \
        FS_CORE_GUEST_VAR="$VAR" SYSROOT="$sysroot" SUITE_REPORT="$SANDBOX/$1.report" \
        bash scripts/core.sh guest-rust-run fs-example "$GUEST/share" rust-sib -- "$SANDBOX/suite" \
        > "$SANDBOX/$1.out" 2>&1 &
}

check_binary() {
    local name="$1" run="$2" status=0 said
    wait "$run" || status=$?
    [ "$status" -eq 0 ] &&
        ok "the run of $name succeeds" ||
        bad "the run of $name failed (status $status): $(tail -n 20 "$SANDBOX/$name.out")"
    said="$(cat "$SANDBOX/$name.report" 2>/dev/null || true)"
    [ "$said" = "tree $name, sibling $name" ] &&
        ok "the binary $name tests holds $name's own code and sibling" ||
        bad "the run of $name tested '$said', not its own tree and sibling"
}

alpha_id=0a1b2c3d-00112233445566ff
bravo_id=9f8e7d6c-00112233445566ff
tree alpha "$alpha_id"
tree bravo "$bravo_id"
mkdir "$SANDBOX/ready"
start alpha "$alpha_id" "$SANDBOX/consumer-cache" "$SANDBOX/ready"
alpha_run=$!
start bravo "$bravo_id" "$SANDBOX/concurrent-cache" "$SANDBOX/ready"
bravo_run=$!
check_binary alpha "$alpha_run"
check_binary bravo "$bravo_run"

# After alpha exits, a different worktree can lease the same consumer cache.
# Its older source timestamps must not make Cargo reuse alpha's binary.
charlie_id=aabbccdd-00112233445566ff
tree charlie "$charlie_id"
start charlie "$charlie_id" "$SANDBOX/consumer-cache"
check_binary charlie "$!"

[ ! -e "$GUEST/rust-sib" ] && [ ! -L "$GUEST/rust-sib" ] &&
    ok "no sibling link is written to the shared guest root" ||
    bad "a sibling link was written to the shared guest root"

if [ "$fails" -gt 0 ]; then
    echo "test-guest-rust-run-shared: $fails check(s) failed" >&2
    exit 1
fi
echo "PASS  two runs at once in one shared guest each build their own tree ($passed checks)"
