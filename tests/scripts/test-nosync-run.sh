#!/usr/bin/env bash
# nosync-run.sh: a test program, and what it starts, forces nothing to the disk; cargo
# and the compiler are not touched; and nothing the crate ships names it.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
RUN="$REPO/scripts/nosync-run.sh"
fails=0
ok()   { echo "ok $*"; }
fail() { echo "not ok $*" >&2; fails=$(( fails + 1 )); }
# A runner set outside this test is not its business, and the script refuses one.
unset "CARGO_TARGET_$(rustc -vV | sed -n 's/^host: //p' | tr 'a-z-' 'A-Z_')_RUNNER"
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
            fsync(w), fdatasync(w), sync_file_range(w, 0, 1, 2),
            fsync(987), fdatasync(987), syncfs(987), sync_file_range(987, 0, 1, 2),
            sync_file_range(w, 0, 1, 8), sync_file_range(w, -1, 1, 2), sync_file_range(w, 0, -1, 2),
            sync_file_range(w, i64::MAX, 2, 2), msync(1 as *mut c_void, 1, 4),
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
real='[-1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1]'
[ "$("$tmp/probe")" = "$real" ] && ok "without it the kernel refuses each call" || fail "the probe proves nothing here: $("$tmp/probe")"
none='[0, 0, 0, -1, -1, -1, -1, -1, -1, -1, -1, -1]'
got="$(PROBE="$tmp/probe" CARGO_TARGET_DIR="$tmp/target" "$RUN" "$tmp/cargo" 2>"$tmp/err")"
code=$?
want="program: $none
started by it: $none
cargo itself: $real"
grep -q "errors are hidden" "$REPO/scripts/nosync.rs" && grep -q "errors are hidden" "$RUN" && ok "both files say that a save's own errors are hidden" || fail "a hidden error is not said"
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

for dir in "a b" "a:b" "$(printf 'a\tb')"; do
    if CARGO_TARGET_DIR="$tmp/$dir" "$RUN" "$tmp/keep" >/dev/null 2>"$tmp/err"; then
        fail "a folder name the loader would split is accepted: $dir"
    elif grep -q "a space or a colon" "$tmp/err"; then
        ok "a folder name the loader would split is refused, and why is said"
    else
        fail "refused for another reason: $(tail -1 "$tmp/err")"
    fi
done
grep -q "start command-line tools" "$RUN" && ok "it says which tests it is for" || fail "it does not say which tests it is for"

# nosync-check.sh: a repository's two lists.
CHECK="$REPO/scripts/nosync-check.sh"
[ -x "$CHECK" ] || fail "no scripts/nosync-check.sh"
t="$tmp/repo"; mkdir -p "$t/tests"
echo 'fn a() { assert!(true); }' >"$t/tests/plain.rs"
echo 'fn b() { /* not a crash */ }' >"$t/tests/named.rs"
echo 'fn c() { f.sync_all(); } // after a power cut' >"$t/tests/proof.rs"
says() { "$CHECK" "$t/quiet" "$t/durable" "$t/tests" 2>&1; }
lists() { printf -- "$1" >"$t/quiet" && printf -- "$2" >"$t/durable" || fail "could not write the lists: $1 $2"; }
passes() { if says >/dev/null; then ok "$1"; else fail "$1: $(says | tail -1)"; fi; }
refuses() { if says >/dev/null; then fail "not refused: $1"; else ok "refused: $1"; fi; }
lists 'plain\n' 'proof\n'; passes "a file that mentions nothing is accepted"
lists 'plain\nnamed crash=1\n' 'proof\n'; passes "a mention that was read and counted is accepted"
lists 'plain\nnamed\n' 'proof\n'; refuses "a mention nobody counted"
lists 'named crash=2\n' 'proof\n'; refuses "a wrong count"
lists 'plain crash=1\n' 'proof\n'; refuses "a count of what is not there"
lists 'proof\n' 'proof\n'; refuses "a file in both lists"
lists 'proof sync=1 power=1\n' 'plain\n'; refuses "a file that saves, whatever was counted"
lists 'plain\n' ''; refuses "no durability list"
lists '' 'proof\n'; refuses "no list of quiet files"
lists 'gone\n' 'proof\n'; refuses "a file that is not there"
lists 'plain\n' 'gone\n'; refuses "a durability file that is not there"
lists 'plain\nproof' 'plain\n'; refuses "a list whose last line has no line break is still compared"
lists 'plain\nnamed' 'proof\n'; refuses "a mention in a last line with no line break"
lists 'plain\nnamed crash=1' 'proof'; passes "a last line with no line break is read"
lists 'named\r\n' 'proof\r\n'; refuses "a mention in a list with Windows line endings"
lists 'plain\r\nnamed crash=1\r\n' 'proof\r\n'; passes "Windows line endings are read as line endings"
lists 'proof sync=1 power=1\r\n' 'plain\r\n'; refuses "a file that saves, in a list with Windows line endings"
# A file that is there and cannot be opened. Root can open any, so a loop of links stands in.
ln -s unopened.rs "$t/tests/unopened.rs"
lists 'unopened\n' 'proof\n'; refuses "a file that cannot be opened"
lists 'plain\n' 'unopened\n'; refuses "a durability file that cannot be opened"
if [ "$(id -u)" != 0 ]; then
    echo 'fn d() {}' >"$t/tests/closed.rs"; chmod 000 "$t/tests/closed.rs"
    lists 'closed\n' 'proof\n'; refuses "a file this user may not read"
    lists 'plain\n' 'closed\n'; refuses "a durability file this user may not read"
fi
mkdir "$t/tests/folder.rs"
lists 'folder\n' 'proof\n'; refuses "a folder in place of a file"
lists '  gone\n' 'proof\n'; refuses "an indented file that is not there"
lists 'plain\n' '\tgone\n'; refuses "an indented durability file that is not there"
lists 'plain\n  plain\n' 'proof\n'; refuses "a file listed twice, once indented"
lists '  plain\n' '\tplain\n'; refuses "an indented file in both lists"
lists 'plain\n' 'proof\n  plain\n'; refuses "a file in both lists, indented in one"
lists '  plain\n\tnamed crash=1\n' '  proof\n'; passes "indented names are read"
lists '# why\n\n  # and why\nplain # this one\n' 'proof\n'; passes "comments and blank lines are no names"
lists '# only a comment\n' 'proof\n'; refuses "a list of comments only"
lists ' \n\r\n' 'proof\n'; refuses "a list of blank lines only"
mkdir "$t/tests/sub"; cp "$t/tests/plain.rs" "$t/tests/sub/plain.rs"; cp "$t/tests/plain.rs" "$t/tests/-plain.rs"
not_bare() { # LIST NAME
    local said; said="$(says)" && fail "not refused: $2"
    if grep -qxF -e "$2" "$t/$1" && grep -qF -e "$2 in $t/$1 is not a bare name" <<<"$said"; then
        ok "refused as not bare in the $1 list: $2"
    else
        fail "not refused as not bare in the $1 list: $2: $said"
    fi
}
for name in ./plain sub/plain ../tests/plain plain.rs "$t/tests/plain" 'pl*' -plain; do
    lists "$name\\n" 'proof\n'; not_bare quiet "$name"
    lists 'named crash=1\n' "$name\\n"; not_bare durable "$name"
done
lists './proof sync=1 power=1\n' 'proof\n'; refuses "a file in both lists under another spelling"
lists 'plain\n' './plain\n'; refuses "a durability file under another spelling"
lists 'plain\nplain\n' 'proof\n'; refuses "a file listed twice"
for w in fsync fdatasync syncfs sync_data sync_range durable durability "power cut" "power failure" crash crashed torn journal; do
    echo "fn x() {} // $w" >"$t/tests/w.rs"; lists 'w\n' 'proof\n'; says >/dev/null && fail "the word is not noticed: $w"
done
ok "each word about saves, crashes and power cuts is noticed"

[ "$fails" -eq 0 ] || { echo "$fails failed" >&2; exit 1; }
