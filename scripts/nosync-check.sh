#!/usr/bin/env bash
#
# nosync-check.sh QUIET DURABLE TESTS_DIR  check a repository's two lists of test files
#
# QUIET lists the test files that run through nosync-run.sh, one to a line, by name
# without `.rs`. Each was read whole before it was listed. DURABLE lists the files that
# prove saves, their order, a crash or recovery. Refused:
#
#   - a file in both lists, listed twice, or not in TESTS_DIR; an empty list;
#   - a QUIET file that makes a save call itself;
#   - a QUIET file that mentions saves, crashes or power cuts, unless its line counts the
#     mentions: `name crash=1`. The count makes a new mention be read too.
set -uo pipefail

[ "$#" -eq 3 ] || { echo "usage: nosync-check.sh QUIET DURABLE TESTS_DIR" >&2; exit 64; }
quiet="$1" durable="$2" tests="$3"
fails=0
no() { echo "nosync-check: $*" >&2; fails=$(( fails + 1 )); }

# A list's lines: no Windows line endings, and the last one ends in a line break too.
lines() { tr -d '\r' <"$1" | awk 1; }
names() { lines "$1" | sed -e 's/#.*//' -e 's/[[:space:]].*//' | grep -v '^$'; }
for list in "$quiet" "$durable"; do
    [ -s "$list" ] && [ -n "$(names "$list")" ] || { no "$list is empty or missing"; continue; }
    twice="$(names "$list" | LC_ALL=C sort | uniq -d)"
    [ -z "$twice" ] || no "$list lists $twice twice"
    while IFS= read -r name; do
        [ -f "$tests/$name.rs" ] || { no "$name is in $list and $tests/$name.rs is not there"; continue; }
        { : <"$tests/$name.rs"; } 2>/dev/null || no "$name is in $list and $tests/$name.rs cannot be opened"
    done < <(names "$list")
done
[ "$fails" -eq 0 ] || exit 1
both="$(LC_ALL=C comm -12 <(names "$quiet" | LC_ALL=C sort) <(names "$durable" | LC_ALL=C sort))"
[ -z "$both" ] || no "in both lists: $both"

CALLS='\b(fsync|fdatasync|syncfs|sync_all|sync_data|sync_file_range|msync)[[:space:]]*\('
# word -> what counts as a mention of it, in any case
word_re() {
    case "$1" in
        sync) echo '\b(fsync|fdatasync|syncfs|sync_all|sync_data|sync_range|sync_file_range|msync)' ;;
        durable) echo '\bdurab' ;;
        power) echo '\bpower[ _-]?(cut|fail|loss|off)' ;;
        crash) echo '\bcrash' ;;
        torn) echo '\btorn\b' ;;
        journal) echo '\bjournal' ;;
    esac
}
while IFS= read -r line; do
    line="${line%%#*}"
    read -r -a fields <<<"$line"
    [ "${#fields[@]}" -gt 0 ] || continue
    file="$tests/${fields[0]}.rs"
    if grep -qE "$CALLS" "$file"; then no "${fields[0]} makes a save itself"; fi
    for word in sync durable power crash torn journal; do
        want=0
        for field in "${fields[@]:1}"; do [ "${field%%=*}" != "$word" ] || want="${field#*=}"; done
        got="$(grep -oiE "$(word_re "$word")" "$file" | wc -l)"
        [ "$got" = "$want" ] || no "${fields[0]} mentions $word $got times, and its line says $want: read it"
    done
    for field in "${fields[@]:1}"; do
        case "$field" in sync=*|durable=*|power=*|crash=*|torn=*|journal=*) ;; *) no "${fields[0]}: what is $field" ;; esac
    done
done < <(lines "$quiet")
[ "$fails" -eq 0 ]
