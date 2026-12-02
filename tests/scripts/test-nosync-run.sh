#!/usr/bin/env bash
# nosync-run.sh: a test program, and what it starts, forces nothing to the disk; cargo
# and the compiler are not touched; and nothing the crate ships names it.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
RUN="$REPO/scripts/nosync-run.sh"
fails=0
ok()   { echo "ok $*"; }
fail() { echo "not ok $*" >&2; fails=$(( fails + 1 )); }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

[ -x "$RUN" ] || { fail "no scripts/nosync-run.sh"; exit 1; }
if grep -rn "nosync" "$REPO/src" "$REPO/Cargo.toml" "$REPO/.github/workflows" 2>/dev/null | grep -v "test-nosync" | grep -q .; then
    fail "the crate or a workflow names it"
else
    ok "the crate and the workflows do not name it"
fi

mkdir -p "$tmp/bin"
printf '#!/bin/sh\necho Darwin\n' >"$tmp/bin/uname"
chmod +x "$tmp/bin/uname"
if PATH="$tmp/bin:$PATH" "$RUN" true 2>/dev/null; then fail "it runs where it cannot work"; else ok "it refuses any system but Linux"; fi
[ "$(uname -s)" = Linux ] || { [ "$fails" -eq 0 ]; exit; }

# The kernel refuses to sync a pipe. So a pipe that syncs shows the call was not made,
# and a descriptor that is not open has to stay an error.
cat >"$tmp/probe.rs" <<'P'
use std::ffi::{c_int, c_uint, c_void};
extern "C" {
    fn pipe(fds: *mut c_int) -> c_int;
    fn fsync(fd: c_int) -> c_int;
    fn fdatasync(fd: c_int) -> c_int;
    fn syncfs(fd: c_int) -> c_int;
    fn sync_file_range(fd: c_int, at: i64, len: i64, flags: c_uint) -> c_int;
    fn msync(at: *mut c_void, len: usize, flags: c_int) -> c_int;
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("child") {
        let me = std::env::current_exe().unwrap();
        let ok = std::process::Command::new(me).status().unwrap().success();
        std::process::exit(i32::from(!ok));
    }
    let mut fds = [0; 2];
    unsafe {
        assert_eq!(pipe(fds.as_mut_ptr()), 0);
        let w = fds[1];
        let said = [
            fsync(w), fdatasync(w), sync_file_range(w, 0, 1, 2), msync(1 as *mut c_void, 1, 4),
            fsync(987), fdatasync(987), syncfs(987), sync_file_range(987, 0, 1, 2),
        ];
        println!("{said:?}");
    }
}
P
rustc --edition 2021 -o "$tmp/probe" "$tmp/probe.rs" || { fail "the probe does not build"; exit 1; }
cat >"$tmp/cargo" <<'P'
#!/usr/bin/env bash
v="CARGO_TARGET_$(rustc -vV | sed -n 's/^host: //p' | tr 'a-z-' 'A-Z_')_RUNNER"
echo "program: $(${!v:-} "$PROBE")"
echo "started by it: $(${!v:-} "$PROBE" child)"
echo "cargo itself: $("$PROBE")"
exit 7
P
chmod +x "$tmp/cargo"
real='[-1, -1, -1, -1, -1, -1, -1, -1]'
[ "$("$tmp/probe")" = "$real" ] && ok "without it the kernel refuses each call" || fail "the probe proves nothing here: $("$tmp/probe")"
none='[0, 0, 0, 0, -1, -1, -1, -1]'
got="$(PROBE="$tmp/probe" CARGO_TARGET_DIR="$tmp/target" "$RUN" "$tmp/cargo" 2>"$tmp/err")"
code=$?
want="program: $none
started by it: $none
cargo itself: $real"
[ "$got" = "$want" ] && ok "a test program and what it starts force nothing, and cargo is untouched" || fail "got: $got $(tail -1 "$tmp/err")"
[ "$code" = 7 ] && ok "its exit status is the command's" || fail "exit $code"
PROBE="$tmp/probe" CARGO_TARGET_DIR="$tmp/target" LD_PRELOAD='' "$RUN" "$tmp/cargo" >/dev/null 2>&1
[ "$(find "$tmp/target" -name '*.so*' | wc -l)" = 1 ] && ok "a second run leaves one library" || fail "leftovers: $(find "$tmp/target" -name '*.so*')"
cat >"$tmp/keep" <<'P'
#!/usr/bin/env bash
v="CARGO_TARGET_$(rustc -vV | sed -n 's/^host: //p' | tr 'a-z-' 'A-Z_')_RUNNER"
echo "${!v}"
P
chmod +x "$tmp/keep"
h="CARGO_TARGET_$(rustc -vV | sed -n 's/^host: //p' | tr 'a-z-' 'A-Z_')_RUNNER"
if env "$h=qemu" CARGO_TARGET_DIR="$tmp/target" "$RUN" "$tmp/keep" >/dev/null 2>&1; then fail "it replaces a runner that was set"; else ok "a runner that is set already is an error, not replaced"; fi

[ "$fails" -eq 0 ] || { echo "$fails failed" >&2; exit 1; }
