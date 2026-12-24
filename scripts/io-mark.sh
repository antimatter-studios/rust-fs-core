#!/usr/bin/env bash
# io-mark.sh LABEL  -- what the step before this call cost the disks (#677).
#
# Call it once before the first step and once after each, from one directory:
#
#   rm -f tmp/io-mark.state
#   bash ../rust-fs-core/scripts/io-mark.sh "before the tiers"
#   ... a step ...
#   bash ../rust-fs-core/scripts/io-mark.sh test:unit
#
#   io: test:unit: 1.20 GB written since the last mark, 1.20 GB since the first (...)
#   io: test:unit: took 200 s, 40.0 write requests/s; the whole machine stalled on I/O: some 43%, full 36% of that time
#
# A STEP ITS TIME LIMIT STOPPED is the one that needs the line most. The mark
# is a call of its own, not a wrapper around the step, so whatever cleans up
# after the limit (a chore task's `on_timeout`) can make it.
#
# IT NEVER CHANGES A VERDICT: it exits 0 whatever it can or cannot read, and
# says "not measured" for each figure it has no source for, by itself. It does
# not carry the step's own status either: `step || rc=$?`, mark, `exit $rc`.
#
# THE WRITES are the job's: the cgroup v2 `io.stat` of the cgroup this runs
# in, to which page-cache writeback is charged too. When that cgroup has no
# `io.stat`, the nearest ancestor with one is read, and the line names it.
# PHYSICAL DISKS ONLY: one write to an LVM volume on a RAID1 has a line for
# every layer, so a device counts only when nothing is under it and it is not
# a loop, zram or nbd device. A GUEST IS COUNTED ONLY WHEN ITS QEMU IS IN THIS
# CGROUP, not when another job booted it; the line says which.
#
# THE STALLS are the machine's: the `total=` counters of /proc/pressure/io,
# which a container reads for its host. `some` is the time at least one task
# waited for I/O, `full` the time every task that was not idle did. The job's
# own io.pressure does not tell a slow run from a fast one: in rust-fs-xfs#779
# it read 11-22% in a run 16 times slower than one that read 15-26%, while the
# machine's `full` read 36% against 11%. The avg10, avg60 and avg300 beside
# the counters cover the last seconds, not the step.
#
# IO_MARK_STATE is the file kept between marks (tmp/io-mark.state under the
# current directory). IO_MARK_CGROUP_ROOT, IO_MARK_DEV_BLOCK and IO_MARK_PROC
# replace /sys/fs/cgroup, /sys/dev/block and /proc for
# tests/scripts/test-io-mark.sh.
set -uo pipefail

label="${1:-a step with no label}"
state="${IO_MARK_STATE:-tmp/io-mark.state}"
cgroot="${IO_MARK_CGROUP_ROOT:-/sys/fs/cgroup}"
devblock="${IO_MARK_DEV_BLOCK:-/sys/dev/block}"
proc="${IO_MARK_PROC:-/proc}"

# The value when it is a plain number, `-` for anything else. Every figure and
# every field of the state passes through here before arithmetic sees it.
number() { if [[ "${1:-}" =~ ^[0-9]{1,18}$ ]]; then echo "$((10#$1))"; else echo -; fi; }

# A physical disk: nothing under it, and not loop, zram or nbd.
physical() {
    local node="$devblock/$1" name
    [ -e "$node" ] || return 1
    name="$(basename "$(readlink -f "$node")")"
    case "$name" in loop* | zram* | nbd*) return 1 ;; esac
    [ -z "$(ls -A "$node/slaves" 2>/dev/null)" ]
}

# --- The job's writes: `bytes` and `writes`, or why there are none. -----------
bytes=- writes=- missing="" scope=own measured=/
if [ ! -r "$proc/self/cgroup" ]; then
    missing="no cgroup v2 here"
else
    rel="$(sed -n 's/^0:://p' "$proc/self/cgroup" 2>/dev/null)"
    dir="$cgroot${rel%/}"
    while [ ! -r "$dir/io.stat" ] && [ "$dir" != "$cgroot" ] && [ "$dir" != / ]; do
        dir="$(dirname "$dir")"
        scope=ancestor
    done
    if [ -r "$dir/io.stat" ]; then
        measured="${dir#"$cgroot"}"
        measured="${measured:-/}"
        bytes=0 writes=0
        while read -r dev fields; do
            physical "$dev" || continue
            for field in $fields; do
                n="$(number "${field#*=}")"
                [ "$n" != - ] || continue
                case "$field" in
                wbytes=*) bytes=$((bytes + n)) ;;
                wios=*) writes=$((writes + n)) ;;
                esac
            done
        done < "$dir/io.stat"
    else
        missing="no io.stat for this cgroup or any parent"
    fi
fi

# --- The time, in ms, and the machine's stalls, in us. ------------------------
# Seconds since boot where there is a /proc/uptime, because a corrected clock
# does not move it; the clock elsewhere. A state names which one it used.
clock=boot
up="$(sed -n '1s/^\([0-9][0-9]*\)\.\([0-9][0-9]\) .*/\1\20/p' "$proc/uptime" 2>/dev/null)"
at="$(number "$up")"
if [ "$at" = - ]; then
    clock='date'
    at="$(number "$(date +%s)000")"
fi
some="$(number "$(sed -n 's/^some .*total=//p' "$proc/pressure/io" 2>/dev/null)")"
full="$(number "$(sed -n 's/^full .*total=//p' "$proc/pressure/io" 2>/dev/null)")"

# --- The last mark. -----------------------------------------------------------
# All of it or none: a state that is damaged, was taken by the other clock, or
# holds a counter that has gone back since (a reboot, another cgroup) makes
# this the first mark.
marked=0
p_first=- p_bytes=- p_writes=- p_at=- p_some=- p_full=-
if [ -r "$state" ] && [ -f "$state" ]; then
    read -r p_clock p_at p_first p_bytes p_writes p_some p_full rest < "$state" || true
    if [ "${p_clock:-}" = "$clock" ] && [ -z "${rest:-}" ] && [ -n "${p_full:-}" ]; then
        marked=1
        [ "$(number "$p_at")" != - ] || marked=0
        for pair in "$p_at $at" "$p_first $p_bytes" "$p_bytes $bytes" "$p_writes $writes" "$p_some $some" "$p_full $full"; do
            then="${pair% *}" now="${pair#* }"
            [ "$then" = - ] || [ "$(number "$then")" != - ] || { marked=0; break; }
            [ "$then" = - ] || [ "$now" = - ] || [ "$now" -ge "$then" ] 2>/dev/null || { marked=0; break; }
        done
    fi
fi
[ "$marked" -eq 1 ] || p_first=- p_bytes=-
first="$p_first" last="$p_bytes"
[ "$first" != - ] || first="$bytes"
[ "$last" != - ] || last="$bytes"

{ mkdir -p "$(dirname "$state")" &&
    printf '%s %s %s %s %s %s %s\n' "$clock" "$at" "$first" "$bytes" "$writes" "$some" "$full" > "$state"; } 2>/dev/null ||
    echo "io: $label: $state cannot be kept, so the next step is not measured"

# --- What the step wrote. -----------------------------------------------------
if [ -n "$missing" ]; then
    echo "io: $label: not measured ($missing)"
else
    # Is QEMU in the measured cgroup (or under it)? Only then are the guest's
    # writes in the number.
    qemu_in="" qemu_out=""
    for comm in "$proc"/[0-9]*/comm; do
        [ -r "$comm" ] || continue
        case "$(cat "$comm" 2>/dev/null)" in qemu-system* | qemu-kvm) ;; *) continue ;; esac
        pid="$(basename "$(dirname "$comm")")"
        its="$(sed -n 's/^0:://p' "$proc/$pid/cgroup" 2>/dev/null)"
        case "$its/" in
        "${measured%/}/"*) qemu_in="$qemu_in $pid" ;;
        *) qemu_out="$qemu_out $pid" ;;
        esac
    done
    guest="no QEMU running"
    if [ -n "$qemu_in" ] && [ -n "$qemu_out" ]; then
        guest="QEMU pid$qemu_in counted, pid$qemu_out NOT (another cgroup)"
    elif [ -n "$qemu_in" ]; then
        guest="guest counted: QEMU pid$qemu_in in it"
    elif [ -n "$qemu_out" ]; then
        guest="guest NOT counted: QEMU pid$qemu_out is in another cgroup"
    fi
    where="this job's cgroup $measured"
    [ "$scope" = own ] || where="ancestor cgroup $measured (includes other work)"
    gb() { awk -v b="$1" 'BEGIN { printf "%.2f GB", b / 1e9 }'; }
    echo "io: $label: $(gb $((bytes - last))) written since the last mark, $(gb $((bytes - first))) since the first ($where, physical disks only; $guest)"
fi

# --- How long it took, and how busy the machine's disks were. -----------------
# A step shorter than the clock can tell has a time of 0 s and no rates.
[ "$marked" -eq 1 ] || exit 0
LABEL="$label" awk -v ms="$((at - p_at))" -v w0="$p_writes" -v w1="$writes" \
    -v s0="$p_some" -v s1="$some" -v f0="$p_full" -v f1="$full" 'BEGIN {
    line = sprintf("io: %s: took %.0f s, ", ENVIRON["LABEL"], ms / 1000)
    if (ms == 0 || w0 == "-" || w1 == "-") line = line "write requests not measured; "
    else line = line sprintf("%.1f write requests/s; ", (w1 - w0) * 1000 / ms)
    if (ms == 0 || s0 == "-" || s1 == "-" || f0 == "-" || f1 == "-")
        line = line "the machine\047s I/O pressure not measured"
    else line = line sprintf("the whole machine stalled on I/O: some %.0f%%, full %.0f%% of that time",
        (s1 - s0) / ms / 10, (f1 - f0) / ms / 10)
    print line
}'
exit 0
