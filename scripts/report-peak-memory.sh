#!/usr/bin/env bash
# Report what the runner job held: the cgroup v2 memory high-water mark
# without rounding away small overruns of the budget (#642), and the disk it
# read and wrote, which is the number a badly behaved pipeline shows in.
#
# cgroup v2 has no peak for I/O: `io.stat` counts every byte since the
# cgroup was made, which for a job's own cgroup is the job. So the I/O is
# the total at the end, and the memory is the peak, which is what each one
# can actually offer.
set -euo pipefail

# A host with no cgroup v2 (Windows, or a runner without it) has no
# /proc/self/cgroup either, and awk exits 2: the figure is unknown, not a
# failed job, so this asks and does not require.
group=$(awk -F: '$1 == "0" && $2 == "" { print $3; exit }' /proc/self/cgroup 2>/dev/null || true)
read -r root mount < <(awk '/ - cgroup2 / { print $4, $5; exit }' /proc/self/mountinfo 2>/dev/null) || true

peak=unknown
relative=
# mountinfo escapes whitespace and backslashes. Reject escaped paths and
# parent traversal so a namespaced runner cannot report an ancestor's peak.
if [[ -n "$group" && -n "$root" && -n "$mount" &&
      "$group$root$mount" != *\\* && "$group/" != *'/../'* ]]; then
    if [[ "$root" == / ]]; then
        relative=$group
    elif [[ "$group" == "$root" ]]; then
        relative=/
    elif [[ "$group" == "$root/"* ]]; then
        relative=${group#"$root"}
    fi
fi

if [[ -n "$relative" ]] &&
    read -r bytes 2>/dev/null <"$mount${relative%/}/memory.peak" &&
    [[ "$bytes" =~ ^[0-9]+$ ]]; then
    peak="$bytes bytes"
fi

# The job's own I/O, summed over every device its cgroup recorded.
read=0
written=0
if [[ -n "$relative" ]] && io="$(cat "$mount${relative%/}/io.stat" 2>/dev/null)"; then
    for field in $io; do
        case "$field" in
            rbytes=*) read=$((read + ${field#rbytes=})) ;;
            wbytes=*) written=$((written + ${field#wbytes=})) ;;
        esac
    done
fi

# The workspace's own size, which a job that wrote a 3 GiB fixture tree
# shows in and a job that read nothing does not.
#
# `du -sk`, NOT `-b`: macOS's du has no -b and exits 64, and with
# `set -o pipefail` that failed the whole step before it printed.
held=
if [[ -n "${GITHUB_WORKSPACE:-}" && -d "$GITHUB_WORKSPACE" ]]; then
    kib="$(du -sk "$GITHUB_WORKSPACE" 2>/dev/null | cut -f1)" || kib=
    case "$kib" in
        '' | *[!0-9]*) ;;
        *) held="$((kib * 1024))" ;;
    esac
fi

printf '%s: cgroup peak memory %s; read %d bytes; wrote %d bytes; workspace %s bytes\n' \
    "$GITHUB_JOB" "$peak" "$read" "$written" "${held:-unknown}" |
    tee -a "$GITHUB_STEP_SUMMARY"
