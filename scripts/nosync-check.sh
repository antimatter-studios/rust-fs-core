#!/usr/bin/env bash
#
# nosync-check.sh QUIET DURABLE TESTS_DIR  check a repository's two lists of test files
#
# QUIET lists the test files that run through nosync-run.sh, one to a line, by name
# without `.rs` or a folder. Each was read whole before it was listed. DURABLE lists the
# files that prove saves, their order, a crash or recovery. Refused:
#
#   - a name that is not bare; an empty list;
#   - a file in both lists, listed twice, or not in TESTS_DIR;
#   - a QUIET file that makes a save call itself;
#   - a QUIET file that mentions saves, crashes or power cuts, unless its line counts the
#     mentions: `name crash=1`. The count makes a new mention be read too.
set -uo pipefail

[ "$#" -eq 3 ] || { echo "usage: nosync-check.sh QUIET DURABLE TESTS_DIR" >&2; exit 64; }
quiet="$1" durable="$2" tests="$3"
fails=0
no() { echo "nosync-check: $*" >&2; fails=$(( fails + 1 )); }

# Each list is read once, here: `name word=count ...` on each line, with comments, blank
# lines, indents and Windows line endings gone. Everything below uses what was read.
parse() { awk '{ gsub(/\r/, ""); sub(/#.*/, ""); if (NF) { $1 = $1; print } }' "$1"; }
quiet_lines="$(parse "$quiet")" || no "$quiet cannot be read"
durable_lines="$(parse "$durable")" || no "$durable cannot be read"
first_words() { [ -z "$1" ] || printf '%s\n' "$1" | cut -d' ' -f1; }
quiet_names="$(first_words "$quiet_lines")"
durable_names="$(first_words "$durable_lines")"

check_names() { # LIST NAMES
    local name twice
    [ -n "$2" ] || { no "$1 is empty or missing"; return; }
    twice="$(LC_ALL=C sort <<<"$2" | uniq -d)"
    [ -z "$twice" ] || no "$1 lists $twice twice"
    while IFS= read -r name; do
        # A bare name has one spelling, so the lists can be compared by name.
        [[ "$name" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || { no "$name in $1 is not a bare name"; continue; }
        [ -f "$tests/$name.rs" ] || { no "$name is in $1 and $tests/$name.rs is not there"; continue; }
        { : <"$tests/$name.rs"; } 2>/dev/null || no "$name is in $1 and $tests/$name.rs cannot be opened"
    done <<<"$2"
}
check_names "$quiet" "$quiet_names"
check_names "$durable" "$durable_names"
[ "$fails" -eq 0 ] || exit 1
both="$(LC_ALL=C comm -12 <(LC_ALL=C sort <<<"$quiet_names") <(LC_ALL=C sort <<<"$durable_names"))"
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
    read -r -a fields <<<"$line"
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
done <<<"$quiet_lines"
[ "$fails" -eq 0 ]
