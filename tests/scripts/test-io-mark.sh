#!/usr/bin/env bash
# io-mark.sh says what a step cost the disks, and how busy the machine's disks
# were meanwhile (#677). It never fails, whatever it can or cannot read.
#
# The fixture is a fake /proc, cgroup and /sys/dev/block. Its disks are the
# stack that makes a naive reader count every write several times: an LVM
# volume (dm) on an md RAID1 on two disks, each with its own `io.stat` line for
# the same writes, plus zram and a loop device.
#
#   bash tests/scripts/test-io-mark.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
MARK="$REPO/scripts/io-mark.sh"

fails=0
ok() { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

mkdir -p "$REPO/tmp"
root="$(mktemp -d "$REPO/tmp/io-mark.XXXXXX")"
trap 'rm -rf "$root"' EXIT HUP INT TERM

mkdir -p "$root/cg/job" "$root/proc/self" "$root/proc/100" "$root/proc/pressure" \
    "$root/dev/block" "$root/devices" "$root/caller"
disk() { # name major:minor slave...
    local name="$1" dev="$2" s
    shift 2
    mkdir -p "$root/devices/$name/slaves"
    for s in "$@"; do mkdir -p "$root/devices/$name/slaves/$s"; done
    ln -s "../../devices/$name" "$root/dev/block/$dev"
}
disk sda 8:0
disk sdb 8:16
disk md0 9:0 sda sdb
disk dm-10 253:10 md0
disk zram0 254:0
disk loop0 7:0

# disks GB-ON-SDA GB-ON-SDB WRITES-ON-SDA WRITES-ON-SDB
disks() {
    cat > "$root/cg/job/io.stat" <<IO
8:0 rbytes=1 wbytes=${1}000000000 rios=1 wios=$3 dbytes=0 dios=0
8:16 rbytes=1 wbytes=${2}000000000 rios=1 wios=$4 dbytes=0 dios=0
9:0 rbytes=1 wbytes=$(($1 + $2))000000000 rios=1 wios=$(($3 + $4)) dbytes=0 dios=0
253:10 rbytes=1 wbytes=$(($1 + $2))000000000 rios=1 wios=$(($3 + $4)) dbytes=0 dios=0
254:0 rbytes=1 wbytes=$(($3 + 9))000000000 rios=1 wios=$(($3 * 9)) dbytes=0 dios=0
7:0 rbytes=1 wbytes=$(($3 + 9))000000000 rios=1 wios=$(($3 * 9)) dbytes=0 dios=0
IO
}
# machine UPTIME-SECONDS SOME-US FULL-US. The averages are a trap: they cover
# the last seconds, not the step, and must not reach the line.
machine() {
    echo "$1 999.00" > "$root/proc/uptime"
    printf 'some avg10=91.00 avg60=92.00 avg300=93.00 total=%s\nfull avg10=94.00 avg60=95.00 avg300=96.00 total=%s\n' \
        "$2" "$3" > "$root/proc/pressure/io"
}

# mark LABEL...: run it as a caller does, from the caller's own directory.
# Sets `out` and `status`.
mark() {
    out="$(cd "$root/caller" && IO_MARK_CGROUP_ROOT="$root/cg" IO_MARK_DEV_BLOCK="$root/dev/block" \
        IO_MARK_PROC="$root/proc" bash "$MARK" "$@" 2>&1)"
    status=$?
}
# says WHAT TEXT...: it passed, and printed every TEXT.
says() {
    local what="$1" text
    shift
    [ "$status" -eq 0 ] || { fail "$what: status $status"$'\n'"$out"; return; }
    for text in "$@"; do
        [[ "$out" == *"$text"* ]] || { fail "$what: no '$text' in"$'\n'"$out"; return; }
    done
    ok "$what"
}
restart() { rm -rf "$root/caller/tmp"; }

echo "0::/job" > "$root/proc/self/cgroup"
echo "qemu-system-x86_64" > "$root/proc/100/comm"
echo "0::/job/vm" > "$root/proc/100/cgroup"

# --- What a step wrote. -------------------------------------------------------
machine 1000.50 5000000 1000000
disks 1 1 100 50
mark first
says "the first mark names the cgroup and counts from here" \
    "io: first: 0.00 GB written since the last mark" "this job's cgroup /job," "guest counted: QEMU pid 100 in it"
[[ "$out" != *" took "* ]] && ok "the first mark claims no step before it" || fail "the first mark timed a step: $out"
[ -e "$root/caller/tmp/io-mark.state" ] && ok "the state is kept in the caller's tmp/" ||
    fail "no tmp/io-mark.state in the caller's directory"

# --- The step's line. ---------------------------------------------------------
machine 1200.50 91000000 73000000
disks 4 2 7100 1050
mark slow
says "a write that passes through a stack of devices is counted once" \
    "4.00 GB written since the last mark, 4.00 GB since the first"
says "a step's line has its time, its write requests and the machine's stalls" \
    "io: slow: took 200 s, 40.0 write requests/s; the whole machine stalled on I/O: some 43%, full 36% of that time"

machine 1300.50 91000000 73000000
disks 5 2 7100 1050
mark calm
says "only the time since the last mark counts" \
    "1.00 GB written since the last mark, 5.00 GB since the first" \
    "io: calm: took 100 s, 0.0 write requests/s; the whole machine stalled on I/O: some 0%, full 0% of that time"

# --- A step its time limit stopped. -------------------------------------------
machine 1301.50 91000000 73000000
mark before
timeout -k 1 0.2 sleep 30
stopped=$?
machine 1421.50 151000000 121000000
disks 5 2 7340 1050
mark "the step the time limit stopped"
[ "$stopped" -eq 124 ] || fail "the step was to be stopped by its limit, and ended with $stopped"
says "a step its time limit stopped gets the same line" \
    "io: the step the time limit stopped: took 120 s, 2.0 write requests/s; the whole machine stalled on I/O: some 50%, full 40% of that time"

# --- Whose writes they are. ---------------------------------------------------
echo "0::/other/vm" > "$root/proc/100/cgroup"
mark joined
says "a guest in another cgroup is said not to be counted" "guest NOT counted: QEMU pid 100 is in another cgroup"

mv "$root/cg/job/io.stat" "$root/cg/io.stat"
restart
mark parent
says "counters read from a parent cgroup are said to include other work" "ancestor cgroup / (includes other work"
mv "$root/cg/io.stat" "$root/cg/job/io.stat"

# --- A machine without the figures. -------------------------------------------
# Each figure is reported or said to be missing by itself: one that cannot be
# read does not hide the others.
restart
machine 2000.00 0 0
mark start
machine 2060.00 30000000 6000000
mv "$root/proc/pressure/io" "$root/proc/pressure/gone"
disks 5 2 7940 1050
mark old-kernel
says "an older kernel's pressure is unmeasured, and the rest is still there" \
    "io: old-kernel: took 60 s, 10.0 write requests/s; the machine's I/O pressure not measured"
[[ "$out" != *"stalled on I/O"* ]] && ok "no stall share is claimed without the counters" || fail "a share without counters: $out"
mv "$root/proc/pressure/gone" "$root/proc/pressure/io"
machine 2090.00 45000000 6000000
mark pressure-is-back
says "a share is not taken from a mark that had no counters" \
    "io: pressure-is-back: took 30 s, 0.0 write requests/s; the machine's I/O pressure not measured"

restart
mv "$root/cg/job/io.stat" "$root/io.stat.gone"
machine 3000.00 0 0
mark start
machine 3100.00 20000000 10000000
mark no-counters
says "without write counters the time and the machine's stalls are still there" \
    "io: no-counters: not measured (no io.stat" \
    "io: no-counters: took 100 s, write requests not measured; the whole machine stalled on I/O: some 20%, full 10% of that time"
mv "$root/io.stat.gone" "$root/cg/job/io.stat"

restart
mv "$root/proc" "$root/proc.gone"
mark mac-start
says "a machine with none of it (macOS) is unmeasured" "io: mac-start: not measured (no cgroup v2 here)"
mark mac
says "and still says how long a step took" "io: mac: not measured (no cgroup v2 here)" "io: mac: took " \
    "write requests not measured; the machine's I/O pressure not measured"
mv "$root/proc.gone" "$root/proc"

# --- It never changes a step's verdict. ---------------------------------------
# A caller runs it between the steps of a `set -e` script, so any other status
# than 0 would fail a step that passed.
restart
machine 4000.00 0 0
mark
says "a call without a label passes" "io: "
mkdir -p "$root/caller/tmp"
for bad in "" "x y z" "- - - - - -" "1 2" '$(false) a[0] 0x 1 1 1' \
    "boot 3999000 0 a[0] 1 1 1" "boot 3999000 0"; do
    printf '%s\n' "$bad" > "$root/caller/tmp/io-mark.state"
    mark damaged
    says "a damaged state file ('$bad') passes" "io: damaged: "
    [[ "$out" != *" took "* && "$out" != *": line "* ]] || fail "a damaged state file ('$bad') was read as a mark: $out"
done
restart
: > "$root/caller/tmp"
mark no-state
says "a state that cannot be written is said, and passes" "io: no-state: " "cannot be kept"
rm "$root/caller/tmp"
mark later
machine 10.00 1 1
disks 0 0 0 0
mark rebooted
says "counters that went back make a first mark, not a negative figure" "io: rebooted: 0.00 GB written since the last mark"
[[ "$out" != *"-"[0-9]* && "$out" != *" took "* ]] && ok "no figure is taken across the reset" || fail "a figure across a reset: $out"
echo "8:0 wbytes=lots wios=" > "$root/cg/job/io.stat"
printf 'some total=\nfull nonsense\n' > "$root/proc/pressure/io"
echo "soon" > "$root/proc/uptime"
mark garbage
says "figures that are not numbers are unmeasured, and pass" "io: garbage: "
[[ "$out" != *": line "* ]] && ok "and print no shell error" || fail "a shell error reached the log: $out"

[ "$fails" -eq 0 ] || { echo "io-mark: $fails case(s) failed" >&2; exit 1; }
echo "io-mark: every case passed"
