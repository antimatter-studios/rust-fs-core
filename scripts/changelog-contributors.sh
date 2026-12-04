#!/usr/bin/env bash
# Thank the outside contributors whose work is in a release.
#
# Prints a `### Thanks to outside contributors` section for a release's
# CHANGELOG.md section (and so its notes), or nothing when everyone who
# worked on the release is inside the project. changelog-gather.sh appends
# it to the section it writes.
#
# Who counts: a person who worked on a pull request merged in the range and
# is not a member of the organisation and is not a bot. "Worked on" is any of
#   - the pull request's author;
#   - the author of one of its commits (a takeover keeps the original
#     author on the commits it carries);
#   - a person named by a `Co-authored-by:` trailer, in the squash commit on
#     the branch or in one of the pull request's commits;
#   - the author of a pull request this one says it continues, takes over or
#     supersedes ("Continues #340 by @someone"), so a contributor whose pull
#     request was rebased and reopened by the project is still thanked.
# A trailer is credited only when it resolves to a GitHub login (a
# users.noreply.github.com address, or an address one of the range's commits
# has under a login); one that does not is reported on stderr and left out,
# since membership cannot be told from a name. A noreply@ address is a
# tool's, and is left out without a word.
#
# The pull requests are the ones the range's commit subjects end with
# `(#N)`, the squash merge's form.
#
# Usage: changelog-contributors.sh [RANGE]
#   RANGE  a git range, default <newest final vX.Y.Z tag>..HEAD (all of
#          history when there is no tag yet)
# Environment:
#   FS_CORE_CALLER        the repository, as for changelog-gather.sh
#   CONTRIBUTORS_REPO     OWNER/NAME on GitHub, default from origin's URL
#   CONTRIBUTORS_ORG      the organisation, default the repository's owner
#   CONTRIBUTORS_EXCLUDE  more logins that are inside the project, spaces
# Needs gh (authenticated, to see private members) and jq. A failed API call
# fails the script, so a release never quietly loses its thanks.
set -euo pipefail

die() { echo "changelog-contributors: $*" >&2; exit 1; }
warn() { echo "changelog-contributors: $*" >&2; }

ROOT="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
command -v gh >/dev/null || die "gh is not installed"
command -v jq >/dev/null || die "jq is not installed"

repo="${CONTRIBUTORS_REPO:-}"
if [ -z "$repo" ]; then
    url="$(git -C "$ROOT" remote get-url origin 2>/dev/null)" || die "no origin remote; set CONTRIBUTORS_REPO"
    repo="$(printf '%s\n' "$url" | sed -nE 's#^(https://|git@|ssh://git@)github\.com[:/]([^/]+/[^/]+)$#\2#p')"
    repo="${repo%.git}"
    [ -n "$repo" ] || die "origin ($url) is not on GitHub; set CONTRIBUTORS_REPO"
fi
org="${CONTRIBUTORS_ORG:-${repo%%/*}}"

range="${1:-}"
if [ -z "$range" ]; then
    prev="$(git -C "$ROOT" tag --merged HEAD --sort=-v:refname --list 'v[0-9]*' |
        grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | head -n 1 || true)"
    range="${prev:+$prev..}HEAD"
fi

api() { gh api --paginate "$@"; }
# A pull request, or nothing when GitHub has none by that number (an issue,
# say: "Continues #451" may name one). Any other failure fails.
pull() {
    local out err
    err="$(mktemp "${TMPDIR:-/tmp}/changelog-contributors.XXXXXX")"
    if out="$(gh api "repos/$repo/pulls/$1" 2>"$err")"; then
        rm -f "$err"; printf '%s\n' "$out"; return 0
    fi
    if grep -q 'HTTP 404' "$err"; then rm -f "$err"; return 0; fi
    cat "$err" >&2; rm -f "$err"; return 1
}

members="$(api "orgs/$org/members" | jq -rs 'add // [] | .[].login')" ||
    die "could not list $org's members"
inside=" $(printf '%s ' $members ${CONTRIBUTORS_EXCLUDE:-}) "
inside="${inside,,}"    # logins are case-insensitive

# Every commit in the range: PR number from its subject, and its trailers.
log="$(git -C "$ROOT" log --format='%x1e%s%x1f%B' "$range")" || die "bad range: $range"

declare -A prs=()        # PR number -> "logins and emails, space separated"
declare -A from=()       # PR number -> the earlier PR it continues
declare -A email_login=()
order=()

# Lines `Co-authored-by: Name <email>` -> the emails.
trailer_emails() { sed -nE 's/^[[:space:]]*[Cc]o-[Aa]uthored-[Bb]y:.*<([^>]+)>.*$/\1/p'; }

while IFS= read -r -d $'\x1e' rec || [ -n "$rec" ]; do
    [ -n "$rec" ] || continue
    subject="${rec%%$'\x1f'*}"
    body="${rec#*$'\x1f'}"
    n="$(printf '%s\n' "$subject" | sed -nE 's/.*\(#([0-9]+)\)[[:space:]]*$/\1/p')"
    [ -n "$n" ] || continue
    [ -n "${prs[$n]+x}" ] || order+=("$n")
    prs[$n]="${prs[$n]:-} $(printf '%s\n' "$body" | trailer_emails | tr '\n' ' ')"
done < <(printf '%s' "$log")

[ "${#order[@]}" -gt 0 ] || exit 0
mapfile -t order < <(printf '%s\n' "${order[@]}" | sort -n)

for n in "${order[@]}"; do
    pr="$(pull "$n")" || die "could not read pull request #$n"
    if [ -z "$pr" ]; then
        warn "#$n is not a pull request; nobody is thanked for it"
        continue
    fi
    commits="$(api "repos/$repo/pulls/$n/commits" | jq -s 'add // []')" ||
        die "could not read pull request #$n's commits"
    who="$(jq -r '.user.login' <<<"$pr")"
    who="$who $(jq -r '.[] | .author.login // empty' <<<"$commits" | tr '\n' ' ')"
    # Emails seen with a login resolve trailers anywhere in the range.
    while IFS=$'\t' read -r e l; do
        [ -n "$e" ] && [ -n "$l" ] && email_login[${e,,}]="$l"
    done < <(jq -r '.[] | select(.author.login != null) | [.commit.author.email, .author.login] | @tsv' <<<"$commits")
    who="$who $(jq -r '.[].commit.message' <<<"$commits" | trailer_emails | tr '\n' ' ')"
    # A pull request that continues another credits that one's author.
    m="$(jq -r '.body // ""' <<<"$pr" |
        grep -oiE '(continues|continuing|takes over|took over|supersedes|carries on|rebased from)[[:space:]]+(pull request[[:space:]]+)?#[0-9]+' |
        head -n 1 | grep -oE '[0-9]+$' || true)"
    if [ -n "$m" ] && [ "$m" != "$n" ]; then
        old="$(pull "$m")" || die "could not read pull request #$m, which #$n continues"
        if [ -n "$old" ]; then
            from[$n]="$m"
            who="$who $(jq -r '.user.login' <<<"$old")"
        fi
    fi
    prs[$n]="${prs[$n]} $who"
done

# Resolve each name to a login, keep the outside ones, and list their PRs.
declare -A credit=()   # login -> "#384 (continuing #340), #385"
people=()
for n in "${order[@]}"; do
    declare -A seen=()
    for x in ${prs[$n]}; do
        login="$x"
        if [[ "$x" == *@* ]]; then
            lx="${x,,}"
            if [[ "$lx" =~ ^([0-9]+\+)?([^@+]+)@users\.noreply\.github\.com$ ]]; then
                login="${x%%@*}"; login="${login#*+}"
            elif [ -n "${email_login[$lx]:-}" ]; then
                login="${email_login[$lx]}"
            elif [[ "$lx" == noreply@* || "$lx" == no-reply@* ]]; then
                continue    # a tool's address, not a person's
            else
                warn "#$n: a Co-authored-by of <$x> has no GitHub login; not credited"
                continue
            fi
        fi
        case "$login" in *'[bot]'|'') continue ;; esac
        [[ "$inside" == *" ${login,,} "* ]] && continue
        [ -n "${seen[$login]+x}" ] && continue
        seen[$login]=1
        entry="#$n"
        [ -n "${from[$n]:-}" ] && entry="$entry (continuing #${from[$n]})"
        [ -n "${credit[$login]+x}" ] || people+=("$login")
        credit[$login]="${credit[$login]:+${credit[$login]}, }$entry"
    done
    unset seen
done

[ "${#people[@]}" -gt 0 ] || exit 0
printf '### Thanks to outside contributors\n\n'
printf 'Thank you to the people outside the project for their work on these pull requests:\n\n'
for p in "${people[@]}"; do
    printf -- '- @%s: %s\n' "$p" "${credit[$p]}"
done
