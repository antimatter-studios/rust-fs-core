#!/usr/bin/env bash
# changelog-contributors.sh thanks the people outside the project whose work
# is in a release, and changelog-gather.sh puts that thanks at the end of the
# release's section. GitHub is a fake `gh` here that answers from files, so
# the rule is tested without a network: an outside author is thanked, so is
# an outside Co-authored-by, so is the author of a pull request another one
# continues; members and bots are not; and with no one outside there is no
# section at all.
#
#   bash tests/scripts/test-changelog-contributors.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO/scripts/changelog-contributors.sh"
GATHER="$REPO/scripts/changelog-gather.sh"

fails=0
ok() { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

command -v jq >/dev/null || { echo "FAIL  jq is needed" >&2; exit 1; }

work="$(mktemp -d "${TMPDIR:-/tmp}/changelog-contributors-test.XXXXXX")"
trap 'rm -rf "$work"' EXIT
R="$work/r"
API="$work/api"
mkdir -p "$work/bin" "$API"

# The fake gh: `gh api [--paginate] PATH[?QUERY]` prints $API/PATH.json, with
# / as _. A path with no file is GitHub's 404; one with a .fail file, a 502.
cat >"$work/bin/gh" <<'EOF'
#!/usr/bin/env bash
[ "$1" = api ] || exit 2
shift
[ "$1" = --paginate ] && shift
f="$FAKE_API/$(printf '%s' "${1%%\?*}" | tr / _)"
[ -f "$f.fail" ] && { echo "gh: Bad Gateway (HTTP 502)" >&2; exit 1; }
[ -f "$f.json" ] || { echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
cat "$f.json"
EOF
chmod +x "$work/bin/gh"
export PATH="$work/bin:$PATH" FAKE_API="$API"

put() { printf '%s\n' "$2" >"$API/$(printf '%s' "$1" | tr / _).json"; }
# pr N AUTHOR BODY COMMIT_LOGIN COMMIT_EMAIL COMMIT_MESSAGE
pr() {
    put "repos/o/r/pulls/$1" "$(jq -n --arg u "$2" --arg b "$3" '{user: {login: $u}, body: $b, commits: 1}')"
    put "repos/o/r/pulls/$1/commits" "$(jq -n --arg l "$4" --arg e "$5" --arg m "$6" \
        '[{author: (if $l == "" then null else {login: $l} end), commit: {author: {email: $e}, message: $m}}]')"
}

put "orgs/o/members" '[{"login": "owner"}, {"login": "member2"}]'
pr 10 owner "" owner owner@example.com "feat: inside"
pr 11 outsider1 "" outsider1 o1@example.com "feat: from outside"
pr 12 owner "" owner owner@example.com "fix: helped"
pr 13 owner "Continues #9 by @outsider3, rebased onto main." outsider3 o3@example.com "perf: carried over"
pr 9 outsider3 "" outsider3 o3@example.com "perf: carried over"
pr 14 'dependabot[bot]' "" 'dependabot[bot]' bot@example.com "chore: bump"
pr 15 owner "" owner owner@example.com "fix: paired with a member"
pr 16 owner "" owner owner@example.com "docs: with a tool"
pr 17 owner "" owner owner@example.com $'feat: in a commit\n\nCo-authored-by: Five <o5@example.com>'
pr 18 outsider5 "" outsider5 o5@example.com "feat: their own"

g() { git -C "$R" -c user.name=t -c user.email=t@example.com "$@" >/dev/null 2>&1; }
c() { g commit -q --allow-empty -m "$1"; }

fresh() {
    rm -rf "$R" && mkdir -p "$R/changelog.d"
    printf '# Changelog\n\n## [0.1.0] — 2026-01-01\n\n### Added\n\n- **A start.**\n' >"$R/CHANGELOG.md"
    printf '# changelog.d\n' >"$R/changelog.d/README.md"
    g init -q -b main && g remote add origin https://github.com/o/r.git && g add -A && c "base (#1)" && g tag v0.1.0
}

contributors() { FS_CORE_CALLER="$R" bash "$SCRIPT" "$@" 2>"$work/err"; }

# The whole rule in one release.
fresh
c "feat: inside (#10)"
c "feat: from outside (#11)"
c $'fix: helped (#12)\n\nCo-authored-by: Two <123+Outsider2@users.noreply.github.com>'
c "perf: carried over (#13)"
c "chore: bump (#14)"
c $'fix: paired with a member (#15)\n\nCo-authored-by: M <7+Member2@users.noreply.github.com>'
c $'docs: with a tool (#16)\n\nCo-authored-by: A Tool <noreply@example.com>'
c "feat: in a commit (#17)"
c "feat: their own (#18)"
out="$(contributors)"
want='### Thanks to outside contributors

Thank you to the people outside the project for their work on these pull requests:

- @outsider1: #11
- @Outsider2: #12
- @outsider3: #13 (continuing #9)
- @outsider5: #17, #18'
if [ "$out" = "$want" ]; then
    ok "outside authors, co-authors and a takeover's original author are thanked, with their pull requests"
else
    fail "the thanks are wrong:"; diff <(printf '%s\n' "$want") <(printf '%s\n' "$out") >&2
fi
case "$out" in
    *owner*|*member2*|*bot*|*noreply*) fail "a member, a bot or a tool was thanked" ;;
    *) ok "members, bots and tools are not thanked" ;;
esac
[ ! -s "$work/err" ] && ok "nothing is warned about" || { fail "unexpected warnings:"; cat "$work/err" >&2; }

# An address no login is known for is left out, and said so.
fresh
c $'fix: helped (#12)\n\nCo-authored-by: Someone <who@example.com>'
out="$(contributors)"
[ -z "$out" ] && ok "a co-author with no login is not credited" || fail "a co-author with no login was credited: $out"
grep -q 'who@example.com' "$work/err" && ok "an unresolved co-author is reported" || fail "no warning for an unresolved co-author"

# A number that is an issue, not a pull request, credits no one and stops nothing.
pr 21 owner "Part of #451. Continues #451's design." owner owner@example.com "fix: a part"
put "repos/o/r/issues/451" '{"number": 451}'

fresh
c "fix: a part (#21)"
c "fix: pushed for an issue (#451)"
if out="$(contributors)" && [ -z "$out" ]; then ok "an issue's number credits no one and fails nothing"; else fail "an issue's number: $out"; fi
grep -q '#451 is an issue, not a pull request' "$work/err" && ok "a subject naming an issue is reported" || fail "no word about #451"

# An issue's number credits no one, not even through the squash's trailers.
fresh
c $'fix: pushed for an issue (#451)\n\nCo-authored-by: Six <6+outsider6@users.noreply.github.com>'
out="$(contributors)"
[ -z "$out" ] && ok "a subject ending in an issue's number credits its trailers to no one" || fail "an issue earned credit: $out"

# A pull request GitHub has not got, and that is no issue either, stops the release.
fresh
c $'fix: gone (#98)\n\nCo-authored-by: Six <6+outsider6@users.noreply.github.com>'
if contributors >/dev/null; then fail "a number that is neither a pull request nor an issue passed"; else ok "a number that is neither a pull request nor an issue fails"; fi
pr 97 owner "" owner owner@example.com "fix: flaky"
: >"$API/repos_o_r_pulls_97_commits.fail"
fresh
c "fix: flaky (#97)"
if contributors >/dev/null; then fail "a GitHub error on a pull request's commits passed"; else ok "a GitHub error on a pull request's commits fails"; fi

# Every pull request a body says it continues counts, past an issue named first.
pr 22 owner "Continues #10. Supersedes #11." owner owner@example.com "feat: two at once"
pr 23 owner "Part of #451: continues #451, and takes over #9." owner owner@example.com "feat: after an issue"
fresh
c "feat: two at once (#22)"
c "feat: after an issue (#23)"
out="$(contributors)"
case "$out" in
    *'@outsider1: #22 (continuing #10, #11)'*'@outsider3: #23 (continuing #9)'*) ok "every takeover a body names is credited" ;;
    *) fail "takeovers after the first were missed: $out" ;;
esac

# One person whose login is spelt two ways is one row, in GitHub's spelling.
pr 24 Same "" Same s@example.com "feat: mine"
fresh
c $'feat: mine (#24)\n\nCo-authored-by: S <8+same@users.noreply.github.com>'
c $'fix: helped again (#12)\n\nCo-authored-by: S <8+SAME@users.noreply.github.com>'
out="$(contributors)"
if [ "$(grep -ic '^- @same:' <<<"$out")" = 1 ] && grep -q '^- @Same: #12, #24$' <<<"$out"; then
    ok "a login's case does not split one person in two"
else
    fail "one person in two rows: $out"
fi

# More than 250 commits: GitHub's pull request list stops there, so the range
# is compared, and the comparison must be the pull request's own commits.
mine='{sha: ("c" + (. | tostring)), author: {login: "owner"}, commit: {author: {email: "owner@example.com"}, message: "work"}}'
late='{sha: "c250", author: {login: "outsider7"}, commit: {author: {email: "o7@example.com"}, message: "late"}}'
put "repos/o/r/pulls/25" '{"user": {"login": "owner"}, "body": "", "commits": 251, "base": {"sha": "b0"}, "head": {"sha": "c250"}}'
put "repos/o/r/pulls/25/commits" "$(jq -n "[range(250) | $mine]")"
put "repos/o/r/compare/b0...c250" "$(jq -n "{total_commits: 251, commits: ([range(250) | $mine] + [$late])}")"
fresh
c "feat: a long one (#25)"
out="$(contributors)"
case "$out" in *'@outsider7: #25'*) ok "a pull request of more than 250 commits is read whole" ;; *) fail "the 251st commit was missed: $out" ;; esac
put "repos/o/r/compare/b0...c250" "$(jq -n "{total_commits: 400, commits: [range(300) | $mine]}")"
if contributors >/dev/null; then fail "a comparison short of its total passed"; else ok "a comparison short of its total fails"; fi
put "repos/o/r/compare/b0...c250" "$(jq -n "{total_commits: 1, commits: [$late]}")"
if contributors >/dev/null; then fail "a comparison of one unrelated commit was credited"; else ok "a comparison that is not the pull request's commits fails"; fi
put "repos/o/r/compare/b0...c250" "$(jq -n "{total_commits: 251, commits: ([range(250) | $mine | .sha = \"x\" + .sha] + [$late])}")"
if contributors >/dev/null; then fail "a comparison whose first 250 differ from the list passed"; else ok "a comparison whose first 250 commits differ from the list fails"; fi
put "repos/o/r/compare/b0...c250" "$(jq -n "{total_commits: 252, commits: ([range(250) | $mine] + [$late, ($late | .sha = \"c251\")])}")"
if contributors >/dev/null; then fail "a comparison longer than the pull request passed"; else ok "a comparison of more commits than the pull request has fails"; fi

# A takeover is a whole word, and its number may be on the next line.
pr 26 owner $'Discontinues #999, which went nowhere. Continues\n#11 from outside.' owner owner@example.com "feat: words"
fresh
c "feat: words (#26)"
if out="$(contributors)"; then
    case "$out" in *'@outsider1: #26 (continuing #11)'*) ok "a takeover is a whole word, across a line break" ;; *) fail "the takeover was misread: $out" ;; esac
else
    fail "\"Discontinues #999\" was taken for a takeover"
fi

# Long commit messages: the commits are far past what one argument may hold.
big='{sha: ("c" + (. | tostring)), author: {login: "owner"}, commit: {author: {email: "owner@example.com"}, message: ("work " * 160)}}'
put "repos/o/r/pulls/29" '{"user": {"login": "owner"}, "body": "", "commits": 251, "base": {"sha": "b9"}, "head": {"sha": "c250"}}'
put "repos/o/r/pulls/29/commits" "$(jq -n "[range(250) | $big]")"
put "repos/o/r/compare/b9...c250" "$(jq -n "{total_commits: 251, commits: ([range(250) | $big] + [$late])}")"
fresh
c "feat: wordy (#29)"
if out="$(contributors)"; then
    case "$out" in *'@outsider7: #29'*) ok "a long pull request with long messages is read whole" ;; *) fail "the long pull request was misread: $out" ;; esac
else
    fail "a long pull request with long messages failed: $(tail -n 2 "$work/err")"
fi

# A pull request that reports more commits than its list gave is not read short.
pr 27 owner "" owner owner@example.com "feat: changing"
put "repos/o/r/pulls/27" '{"user": {"login": "owner"}, "body": "", "commits": 251, "base": {"sha": "b0"}, "head": {"sha": "c250"}}'
put "repos/o/r/pulls/27/commits" "$(jq -n "[range(249) | $mine]")"
fresh
c "feat: changing (#27)"
if contributors >/dev/null; then fail "251 reported and 249 listed was read as the whole pull request"; else ok "a list shorter than the reported count fails"; fi

# A phrase of two words may break between them.
pr 28 owner $'This one takes\n  over #11, and carries\ton #9.' owner owner@example.com "feat: phrases"
fresh
c "feat: phrases (#28)"
out="$(contributors)"
case "$out" in
    *'@outsider1: #28 (continuing #11, #9)'*) ok "a takeover phrase may break across a line" ;;
    *) fail "a takeover phrase across a line was missed: $out" ;;
esac

# Only the range since the last release counts.
fresh
c "feat: from outside (#11)"
g tag v0.2.0
c "feat: inside (#10)"
out="$(contributors)"
[ -z "$out" ] && ok "pull requests before the last release are not thanked again" || fail "an older release's contributor was thanked: $out"
out="$(contributors v0.1.0..HEAD)"
case "$out" in *'@outsider1: #11'*) ok "a range given is used" ;; *) fail "the range given was not used: $out" ;; esac

# No one outside: no section.
fresh
c "feat: inside (#10)"
c "chore: bump (#14)"
out="$(contributors)"
[ -z "$out" ] && ok "a release made only inside the project has no thanks section" || fail "a section with no one in it: $out"

# A failed API call fails the script.
fresh
c "feat: unknown (#99)"
if contributors >/dev/null; then fail "a pull request GitHub cannot answer for passed"; else ok "a failed API call fails"; fi

# changelog-gather.sh: the thanks close the section, and a failure changes nothing.
fresh
printf '### Added\n\n- **A thing.**\n' >"$R/changelog.d/feat-x.md"
g add -A && c "feat: from outside (#11)"
FS_CORE_CALLER="$R" bash "$GATHER" 0.2.0 2026-12-04 >/dev/null 2>&1
want='# Changelog

## [0.2.0] — 2026-12-04

### Added

- **A thing.**

### Thanks to outside contributors

Thank you to the people outside the project for their work on these pull requests:

- @outsider1: #11

## [0.1.0] — 2026-01-01'
got="$(head -n 15 "$R/CHANGELOG.md")"
if [ "$got" = "$want" ]; then
    ok "changelog-gather.sh ends the release's section with the thanks"
else
    fail "changelog-gather.sh's section:"; diff <(printf '%s\n' "$want") <(printf '%s\n' "$got") >&2
fi

fresh
printf '### Added\n\n- **A thing.**\n' >"$R/changelog.d/feat-x.md"
g add -A && c "feat: unknown (#99)"
before="$(cat "$R/CHANGELOG.md")"
if FS_CORE_CALLER="$R" bash "$GATHER" 0.2.0 2026-12-04 >/dev/null 2>&1; then
    fail "changelog-gather.sh went on without the thanks"
elif [ "$(cat "$R/CHANGELOG.md")" = "$before" ] && [ -f "$R/changelog.d/feat-x.md" ]; then
    ok "changelog-gather.sh refuses, changing nothing, when the contributors cannot be named"
else
    fail "changelog-gather.sh changed files before refusing"
fi
if CHANGELOG_CONTRIBUTORS=skip FS_CORE_CALLER="$R" bash "$GATHER" 0.2.0 2026-12-04 >/dev/null 2>&1 &&
    ! grep -q 'Thanks to' "$R/CHANGELOG.md"; then
    ok "CHANGELOG_CONTRIBUTORS=skip gathers without the thanks"
else
    fail "CHANGELOG_CONTRIBUTORS=skip did not gather without the thanks"
fi

if [ "$fails" -gt 0 ]; then
    echo "$fails failure(s)" >&2
    exit 1
fi
echo "all passed"
