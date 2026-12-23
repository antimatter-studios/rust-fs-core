#!/usr/bin/env bash
# A driver's release becomes public, and latest, only when it is complete (#674).
#
# release-cli's attach job is RUN here, not read: every `run:` step after the
# attestation, taken from the workflow file, against a stand-in `gh` that keeps
# the releases in a JSON file and records what a release held at each moment it
# became public or latest. An installer sees those moments, so they are what
# each case judges, not the wording of the commands.
#
# The stand-in follows GitHub's documented rules: a draft is never latest, and
# a release published without `--latest=false` takes latest, whatever its
# version. A gh command it does not know fails the case.
#
#   bash tests/scripts/test-release-cli-publishes-last.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORKFLOW="$REPO/.github/workflows/release-cli.yml"

fails=0
ok() { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

command -v jq >/dev/null 2>&1 || { echo "FAIL  jq is required" >&2; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo "FAIL  python3 is required" >&2; exit 1; }
python3 -c 'import yaml' 2>/dev/null ||
    { echo "FAIL  the python3 yaml module is required (pip install pyyaml)" >&2; exit 1; }

mkdir -p "$REPO/tmp"
SANDBOX="$(mktemp -d "$REPO/tmp/release-cli.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM
mkdir -p "$SANDBOX/bin"

{
    printf '#!%s\n' "$(python3 -c 'import sys; print(sys.executable)')"
    cat <<'PY'
"""gh, as far as a release job uses it, over the JSON file $GH_STATE."""
import glob, json, os, subprocess, sys

path = os.environ["GH_STATE"]
state = json.load(open(path))
argv = sys.argv[1:]

def die(message, status=1):
    print(message, file=sys.stderr)
    sys.exit(status)

def save():
    json.dump(state, open(path, "w"))

def find(tag):
    return next((r for r in state["releases"] if r["tag"] == tag), None)

def show(value, query):
    text = json.dumps(value)
    if query is None:
        print(text)
        return
    done = subprocess.run(["jq", "-r", query], input=text, text=True)
    if done.returncode:
        sys.exit(done.returncode)

def record(release):
    state["seen"].append({
        "tag": release["tag"],
        "latest": state["latest"] == release["tag"],
        "assets": [a["name"] for a in release["assets"] if a["state"] == "uploaded"],
    })

def reads_other_releases():
    if os.environ.get("GH_LIST_FAILS"):
        die("HTTP 502: Bad Gateway")

VALUED = {"--title", "-t", "--notes-file", "-F", "--notes", "-n", "--json", "--jq", "-q",
          "--repo", "-R", "--target", "--limit", "-L", "--method", "-X", "--header", "-H"}
SHORT = {"-t": "--title", "-F": "--notes-file", "-n": "--notes", "-q": "--jq", "-R": "--repo",
         "-L": "--limit", "-X": "--method", "-H": "--header"}

def parse(args):
    flags, words, i = {}, [], 0
    while i < len(args):
        a = args[i]
        if a in VALUED:
            flags[SHORT.get(a, a)] = args[i + 1]
            i += 1
        elif a.startswith("--"):
            name, _, value = a.partition("=")
            flags[name] = value or "true"
        else:
            words.append(a)
        i += 1
    return flags, words

def api_view(r):
    return {"tag_name": r["tag"], "draft": r["draft"], "prerelease": r["prerelease"],
            "assets": [dict(a) for a in r["assets"]]}

def publish(release, flags):
    release["draft"] = False
    if not release["prerelease"] and flags.get("--latest", "true") == "true":
        state["latest"] = release["tag"]
    record(release)

if argv[:1] == ["api"]:
    flags, words = parse(argv[1:])
    if flags.get("--method", "GET") != "GET" or len(words) != 1:
        die(f"stand-in gh: unknown api call {argv}")
    reads_other_releases()
    route = words[0].lstrip("/").split("?")[0]
    if route.endswith("/releases/latest"):
        if not state["latest"]:
            die("gh: Not Found (HTTP 404)")
        show(api_view(find(state["latest"])), flags.get("--jq"))
    elif route.endswith("/releases"):
        show([api_view(r) for r in state["releases"]], flags.get("--jq"))
    else:
        die(f"stand-in gh: unknown api route {route}")
    sys.exit(0)

if argv[:1] != ["release"] or len(argv) < 2:
    die(f"stand-in gh: unknown command {argv}")
flags, words = parse(argv[2:])
verb = argv[1]
if verb == "list":
    reads_other_releases()
    show([{"tagName": r["tag"], "isDraft": r["draft"], "isPrerelease": r["prerelease"],
           "isLatest": r["tag"] == state["latest"]} for r in state["releases"]
          if not (r["draft"] and "--exclude-drafts" in flags)], flags.get("--jq"))
    sys.exit(0)
if verb == "view" and not words:
    reads_other_releases()
    words = [state["latest"] or ""]
if not words:
    die(f"stand-in gh: no tag in {argv}")
tag, files = words[0], words[1:]
release = find(tag)
if verb == "create":
    if release:
        die(f"a release with the same tag name already exists: {tag}")
    release = {"tag": tag, "draft": True, "prerelease": flags.get("--prerelease") == "true",
               "assets": [{"name": os.path.basename(f), "state": "uploaded"} for f in files]}
    state["releases"].append(release)
    if flags.get("--draft") != "true":
        publish(release, flags)
    save()
    sys.exit(0)
if release is None:
    die("release not found")
if verb == "view":
    view = {"tagName": tag, "isDraft": release["draft"], "isPrerelease": release["prerelease"],
            "assets": release["assets"]}
    if "--json" in flags:
        view = {k: view[k] for k in flags["--json"].split(",")}
    show(view, flags.get("--jq"))
elif verb == "edit":
    if flags.get("--draft") == "true":
        release["draft"] = True
        if state["latest"] == tag:
            state["latest"] = None
    elif release["draft"] and flags.get("--draft") == "false":
        publish(release, flags)
    elif not release["draft"] and flags.get("--latest") == "true":
        state["latest"] = tag
        record(release)
    save()
elif verb == "upload":
    limit = int(os.environ.get("GH_UPLOAD_STOPS_AFTER", "-1"))
    for n, f in enumerate(files):
        if n == limit:
            save()
            die("HTTP 502: upload failed")
        if not os.path.isfile(f):
            die(f"no such file {f}")
        name = os.path.basename(f)
        if any(a["name"] == name for a in release["assets"]) and "--clobber" not in flags:
            die(f"asset under the same name already exists: {name}")
        release["assets"] = [a for a in release["assets"] if a["name"] != name]
        stuck = os.environ.get("GH_UPLOAD_STUCK") and n == len(files) - 1
        release["assets"].append({"name": name, "state": "starter" if stuck else "uploaded"})
    save()
else:
    die(f"stand-in gh: unknown release command {argv}")
PY
} > "$SANDBOX/bin/gh"
chmod +x "$SANDBOX/bin/gh"

# The attach job's `run:` steps after the attestation, one script each, with
# the env each declares. An expression this does not know is refused, so a new
# one cannot reach a script as an empty string.
python3 - "$WORKFLOW" "$SANDBOX" <<'PY' || { echo "FAIL  the attach job could not be read" >&2; exit 1; }
import json, os, re, sys
import yaml

workflow, out = sys.argv[1:]
doc = yaml.safe_load(open(workflow))
jobs = doc["jobs"]
attach = jobs["attach"]
known = {"github.token": "stand-in", "github.repository": "o/rust-fs-x",
         "inputs.crate": "@CRATE@", "inputs.windows && 5 || 3": "3"}
steps = attach["steps"]
at = next(i for i, s in enumerate(steps)
          if str(s.get("uses", "")).startswith("actions/attest-build-provenance@"))
n = 0
for step in steps[at + 1:]:
    if "run" not in step or "if" in step:
        sys.exit(f"step {step.get('name')!r} after the attestation is not a plain run step")
    env = []
    for key, value in {**(attach.get("env") or {}), **(step.get("env") or {})}.items():
        def expand(m):
            if m.group(1) not in known:
                sys.exit(f"unknown expression {m.group(0)}")
            return known[m.group(1)]
        env.append(f"{key}=" + re.sub(r"\$\{\{\s*(.*?)\s*\}\}", expand, str(value)))
    if "${{" in step["run"]:
        sys.exit("an expression is spliced into a run script")
    open(f"{out}/step-{n}.sh", "w").write(step["run"])
    open(f"{out}/step-{n}.env", "w").write("\n".join(env) + "\n")
    n += 1
if n == 0:
    sys.exit("no run step follows the attestation")
crate = (doc.get("on") or doc.get(True))["workflow_call"]["inputs"].get("crate") or {}
json.dump({
    "crate_input": crate.get("type") == "boolean" and crate.get("default") is False
                   and crate.get("required") is not True,
    "condition": attach.get("if", ""),
    "missing": [j for j in jobs if re.fullmatch(r"package-.*(?<!-gate)", j)
                and j not in attach["needs"]],
}, open(f"{out}/facts.json", "w"))
PY

TOOLS=(darwin-arm64 linux-arm64 linux-x86_64)

# release TAG draft|public ASSET...: one release, as JSON.
release() {
    local tag="$1" kind="$2"
    shift 2
    jq -nc --arg tag "$tag" --argjson draft "$([ "$kind" = draft ] && echo true || echo false)" \
        '{tag: $tag, draft: $draft, prerelease: false,
          assets: [$ARGS.positional[] | {name: ., state: "uploaded"}]}' --args "$@"
}

# attach NAME TAG CRATE LATEST RELEASE...: run the job's steps for TAG on top of
# those releases. Sets `status`, `said` and STATE.
attach() {
    local name="$1" tag="$2" crate="$3" latest="$4" dir step platform
    shift 4
    dir="$SANDBOX/$name"
    STATE="$dir/state.json"
    mkdir -p "$dir/dist" "$dir/notes"
    echo notes > "$dir/notes/release-notes.md"
    for platform in "${TOOLS[@]}"; do
        echo tool > "$dir/dist/rust-fs-x-${tag#v}-$platform.tar.gz"
    done
    printf '%s\n' "$@" | jq -sc --arg latest "$latest" \
        '{releases: ., latest: (if $latest == "" then null else $latest end), seen: []}' > "$STATE"
    status=0
    said=""
    for step in "$SANDBOX"/step-*.sh; do
        local env=()
        while IFS= read -r line; do
            [ -n "$line" ] && env+=("${line//@CRATE@/$crate}")
        done < "${step%.sh}.env"
        said+="$(cd "$dir" && env PATH="$SANDBOX/bin:$PATH" GH_STATE="$STATE" \
            GITHUB_REF_NAME="$tag" GITHUB_REF="refs/tags/$tag" GITHUB_REPOSITORY=o/rust-fs-x \
            RUNNER_TEMP="$dir" "${env[@]}" bash --noprofile --norc -eo pipefail "$step" 2>&1)"
        status=$?
        [ "$status" -eq 0 ] || break
    done
}

is_draft() { jq -r --arg t "$1" '.releases[] | select(.tag == $t) | .draft' "$STATE"; }
latest() { jq -r '.latest // "none"' "$STATE"; }
# Every moment TAG was public or latest without all of ASSETS.
early() {
    jq -c --arg t "$1" --argjson want "$2" \
        '[.seen[] | select(.tag == $t) | {latest, missing: ($want - .assets)}
          | select(.missing != [])]' "$STATE"
}
tools_of() {
    printf '%s\n' "${TOOLS[@]}" | jq -Rnc --arg v "${1#v}" '[inputs | "rust-fs-x-\($v)-\(.).tar.gz"]'
}

# published CASE TAG LATEST WITH_CRATE: TAG is public, LATEST is latest, and TAG
# was never visible incomplete.
published() {
    local want
    want="$(tools_of "$2")"
    [ "$4" = true ] && want="$(jq -c --arg c "rust-fs-x-${2#v}.crate" '. + [$c]' <<<"$want")"
    if [ "$status" -eq 0 ] && [ "$(is_draft "$2")" = false ] && [ "$(latest)" = "$3" ] &&
        [ "$(early "$2" "$want")" = "[]" ]; then
        ok "$1"
    else
        fail "$1: status $status, draft $(is_draft "$2"), latest $(latest) (want $3), public while missing $(early "$2" "$want")"$'\n'"$said"
    fi
}
# held CASE TAG LATEST: the job failed, TAG is a draft and never was public.
held() {
    if [ "$status" -ne 0 ] && [ "$(is_draft "$2")" = true ] && [ "$(latest)" = "$3" ] &&
        [ "$(jq -c '.seen' "$STATE")" = "[]" ]; then
        ok "$1"
    else
        fail "$1: status $status (want a failure), draft $(is_draft "$2"), latest $(latest) (want $3), seen $(jq -c .seen "$STATE")"$'\n'"$said"
    fi
}

OLD="$(release v0.9.0 public rust-fs-x-0.9.0.crate)"
OLDER="$(release v0.8.0 public rust-fs-x-0.8.0.crate)"

# --- A caller that has adopted this: a draft with its crate, `crate: true`. ---
attach adopted v0.10.0 true v0.9.0 "$OLD" "$(release v0.10.0 draft rust-fs-x-0.10.0.crate)"
published "a draft is published as latest once it holds the crate and every tool" v0.10.0 v0.10.0 true

attach first v0.1.0 true "" "$(release v0.1.0 draft rust-fs-x-0.1.0.crate)"
published "a repository's first release becomes latest" v0.1.0 v0.1.0 true

attach partial v0.10.0 true v0.9.0 "$OLD" \
    "$(release v0.10.0 draft rust-fs-x-0.10.0.crate rust-fs-x-0.10.0-darwin-arm64.tar.gz)"
published "a re-run after a partial attach completes the draft and publishes it" v0.10.0 v0.10.0 true

attach hotfix v0.8.1 true v0.9.0 "$OLDER" "$OLD" "$(release v0.8.1 draft rust-fs-x-0.8.1.crate)"
published "a hotfix of an older version is published and does not become latest" v0.8.1 v0.9.0 true

# --- What must stay a draft. --------------------------------------------------
attach tools-first v0.10.0 true v0.9.0 "$OLD" "$(release v0.10.0 draft)"
held "tools that finish before the crate leave the draft unpublished" v0.10.0 v0.9.0

attach no-release v0.10.0 true v0.9.0 "$OLD"
held "tools that finish before the release exists create only a draft" v0.10.0 v0.9.0

GH_UPLOAD_STOPS_AFTER=1
export GH_UPLOAD_STOPS_AFTER
attach upload-fails v0.10.0 true v0.9.0 "$OLD" "$(release v0.10.0 draft rust-fs-x-0.10.0.crate)"
unset GH_UPLOAD_STOPS_AFTER
held "an upload that stops half way leaves the draft unpublished" v0.10.0 v0.9.0

export GH_UPLOAD_STUCK=1
attach upload-stuck v0.10.0 true v0.9.0 "$OLD" "$(release v0.10.0 draft rust-fs-x-0.10.0.crate)"
unset GH_UPLOAD_STUCK
held "an asset GitHub never finished storing leaves the draft unpublished" v0.10.0 v0.9.0

export GH_LIST_FAILS=1
attach list-fails v0.10.0 true v0.9.0 "$OLD" "$(release v0.10.0 draft rust-fs-x-0.10.0.crate)"
unset GH_LIST_FAILS
held "a release list that cannot be read is not read as an empty one" v0.10.0 v0.9.0

# --- A caller that has not adopted it. ----------------------------------------
attach unadopted-public v0.10.0 false v0.10.0 "$OLD" \
    "$(release v0.10.0 public rust-fs-x-0.10.0.crate)"
if [ "$status" -eq 0 ] && [ "$(is_draft v0.10.0)" = false ] && [ "$(latest)" = v0.10.0 ] &&
    [ "$(jq -c --argjson want "$(tools_of v0.10.0)" \
        '$want - [.releases[] | select(.tag == "v0.10.0") | .assets[].name]' "$STATE")" = "[]" ]; then
    ok "a release its caller already published still gets its tools"
else
    fail "a release its caller already published: status $status, latest $(latest)"$'\n'"$said"
fi

attach unadopted-none v0.10.0 false v0.9.0 "$OLD"
published "a caller that attaches no crate gets a release with every tool from the start" \
    v0.10.0 v0.10.0 false

attach old-rerun v0.9.0 false v0.10.0 "$OLD" "$(release v0.10.0 public rust-fs-x-0.10.0.crate)"
if [ "$status" -eq 0 ] && [ "$(latest)" = v0.10.0 ]; then
    ok "a re-run of an older public release does not take latest back"
else
    fail "a re-run of an older public release: status $status, latest $(latest)"$'\n'"$said"
fi

# --- The job itself. ----------------------------------------------------------
if [ "$(jq -r .crate_input "$SANDBOX/facts.json")" = true ]; then
    ok "the crate input is an optional boolean that defaults to false"
else
    fail "release-cli declares no optional boolean input \`crate\` that defaults to false"
fi
condition="$(jq -r .condition "$SANDBOX/facts.json")"
if [ "$(jq -c .missing "$SANDBOX/facts.json")" = "[]" ] && [[ "$condition" == *"!cancelled()"* ]] &&
    [[ "$condition" == *"!failure()"* ]] && [[ "$condition" != *"always()"* ]] && [[ "$condition" != *"||"* ]]; then
    ok "the attach job needs every package leg, and its condition overrides no result"
else
    fail "the attach job can run without every package leg: if $condition, does not need $(jq -c .missing "$SANDBOX/facts.json")"
fi

# --- Which jobs start. --------------------------------------------------------
# The conditions are evaluated, not searched for words: every job of the
# workflow is walked in order, with one job's result forced, and what matters
# is whether attach-gate and attach start (#676). The rules are GitHub's:
#
# - `cancelled()` is about the run. One job that ends as cancelled, for want of
#   a runner, leaves it false, and `failure()` false too.
# - `failure()` and `success()` look at every job before this one, not only at
#   the ones it names.
# - A condition with no status function means `success() && (condition)`.
# - A job whose condition is false is skipped, and has no outputs.
#
# An expression this does not know is refused, never guessed.
python3 - "$WORKFLOW" > "$SANDBOX/starts.jsonl" <<'PY' || { echo "FAIL  the jobs' conditions could not be evaluated" >&2; exit 1; }
import json, re, sys
import yaml

jobs = yaml.safe_load(open(sys.argv[1]))["jobs"]
STATUS = ("always", "cancelled", "failure", "success")
TOKEN = re.compile(r"\s*(?:(&&|\|\||==|!=|[!(),])|'((?:[^']|'')*)'|([A-Za-z_][\w-]*(?:\.(?:[\w-]+|\*))*))")

def needs(name):
    n = jobs[name].get("needs") or []
    return [n] if isinstance(n, str) else n

def before(name):
    seen = set()
    todo = list(needs(name))
    while todo:
        n = todo.pop()
        if n not in seen:
            seen.add(n)
            todo += needs(n)
    return seen

def fold(v):
    return v.lower() if isinstance(v, str) else v

class Condition:
    def __init__(self, job, results, run_cancelled, windows):
        text = str(jobs[job].get("if", "success()")).strip()
        whole = re.fullmatch(r"\$\{\{(.*)\}\}", text, re.S)
        self.text = (whole.group(1) if whole else text).strip()
        self.job, self.results = job, results
        self.run_cancelled, self.windows = run_cancelled, windows
        self.tokens, at = [], 0
        while at < len(self.text):
            m = TOKEN.match(self.text, at)
            if not m:
                self.refuse(self.text[at:])
            kind = "op" if m.group(1) else "text" if m.group(2) is not None else "name"
            self.tokens.append((kind, m.group(m.lastindex)))
            at = m.end()
        self.at = 0

    def refuse(self, what):
        sys.exit(f"job {self.job}: cannot evaluate {what!r} in {self.text!r}")

    def peek(self, op):
        return self.at < len(self.tokens) and self.tokens[self.at] == ("op", op)

    def take(self, op):
        if self.peek(op):
            self.at += 1
            return True
        return False

    def value(self):
        v = self.either()
        if self.at != len(self.tokens):
            self.refuse(self.tokens[self.at][1])
        if not any(k == "name" and t in STATUS for k, t in self.tokens):
            v = self.call("success", []) and v
        return bool(v)

    def either(self):
        v = self.both()
        while self.take("||"):
            w = self.both()
            v = v or w
        return v

    def both(self):
        v = self.compare()
        while self.take("&&"):
            w = self.compare()
            v = v and w
        return v

    def compare(self):
        v = self.unary()
        if self.take("=="):
            return fold(v) == fold(self.unary())
        if self.take("!="):
            return fold(v) != fold(self.unary())
        return v

    def unary(self):
        if self.take("!"):
            return not self.unary()
        if self.take("("):
            v = self.either()
            if not self.take(")"):
                self.refuse("an open parenthesis")
            return v
        if self.at == len(self.tokens) or self.tokens[self.at][0] == "op":
            self.refuse("a missing value")
        kind, t = self.tokens[self.at]
        self.at += 1
        if kind == "text":
            return t.replace("''", "'")
        if self.take("("):
            args = []
            while not self.take(")"):
                args.append(self.either())
                if not self.take(",") and not self.peek(")"):
                    self.refuse("an argument list")
            return self.call(t, args)
        return self.lookup(t)

    def call(self, f, args):
        past = [self.results[n] for n in before(self.job)]
        if f in STATUS and not args:
            return {"always": True, "cancelled": self.run_cancelled,
                    "failure": "failure" in past,
                    "success": not self.run_cancelled and all(r == "success" for r in past)}[f]
        if f == "contains" and len(args) == 2 and isinstance(args[0], list):
            return fold(args[1]) in [fold(v) for v in args[0]]
        self.refuse(f"{f}()")

    def lookup(self, name):
        if name in ("true", "false"):
            return name == "true"
        if name == "inputs.windows":
            return self.windows
        if name == "needs.*.result":
            return [self.results[n] for n in needs(self.job)]
        m = re.fullmatch(r"needs\.([\w-]+)\.result", name)
        if m and m.group(1) in needs(self.job):
            return self.results[m.group(1)]
        self.refuse(name)

def walk(windows, forced, run_cancelled=False):
    """Every job's result, and which started, when the jobs in `forced` end so."""
    results, started = {}, set()
    while len(results) < len(jobs):
        ready = [j for j in jobs if j not in results and all(n in results for n in needs(j))]
        if not ready:
            sys.exit("the jobs need each other in a circle")
        for j in ready:
            if Condition(j, results, run_cancelled, windows).value():
                started.add(j)
                results[j] = forced.get(j, "success")
            else:
                results[j] = "skipped"
    return results, started

legs = [j for j in jobs if re.fullmatch(r"package-.*(?<!-gate)", j)]
if len(legs) != 5 or "attach-gate" not in jobs:
    sys.exit(f"expected five package legs and attach-gate, found {legs}")

def report(case, want, runs):
    """`runs` is [(what was forced, windows, forced, run_cancelled)]."""
    wrong = []
    for what, windows, forced, run_cancelled in runs:
        results, started = walk(windows, forced, run_cancelled)
        idle = [j for j in forced if j not in started]
        if idle:
            sys.exit(f"{case}: {idle} never started, so nothing was tried")
        for j in ("attach-gate", "attach"):
            if (j in started) != want:
                empty = j == "attach" and results["attach-gate"] != "success"
                wrong.append(f"{what}: {j} " + ("starts" if j in started else "does not start")
                             + (" with an empty runs-on" if empty and j in started else ""))
    print(json.dumps({"case": case, "tried": len(runs), "wrong": wrong}))

def each(names, result):
    found = []
    for windows in (True, False):
        for j in names:
            if windows or "windows" not in j:
                found.append((f"{j} {result}, windows {'on' if windows else 'off'}",
                              windows, {j: result}, False))
    return found

gates = [f"{j}-gate" for j in legs]
report("every leg passed, windows on: both start", True, [("all passed", True, {}, False)])
report("the Windows legs are skipped because windows is off: both start", True,
       [("windows off", False, {}, False)])
for result in ("failure", "cancelled"):
    report(f"a package leg that ends as {result} stops both", False, each(legs, result))
    report(f"a leg whose gate ends as {result} never ran, and stops both", False,
           each(gates, result))
report("a cancelled run starts neither", False, [("run cancelled", True, {}, True)])
wrong = []
for result in ("failure", "cancelled"):
    if "attach" in walk(True, {"attach-gate": result})[1]:
        wrong.append(f"attach-gate {result}: attach starts with an empty runs-on")
print(json.dumps({"case": "an attach-gate that picks no runner stops the attach", "tried": 2,
                  "wrong": wrong}))
PY
cases=0
while IFS= read -r line; do
    cases=$((cases + 1))
    what="$(jq -r '"\(.case) (\(.tried) tried)"' <<<"$line")"
    if [ "$(jq '.wrong | length' <<<"$line")" -eq 0 ]; then
        ok "$what"
    else
        fail "$what"$'\n'"$(jq -r '.wrong[] | "        " + .' <<<"$line")"
    fi
done < "$SANDBOX/starts.jsonl"
[ "$cases" -eq 8 ] || fail "8 sets of results were to be tried, $cases were"

[ "$fails" -eq 0 ] || { echo "release-cli-publishes-last: $fails case(s) failed" >&2; exit 1; }
echo "release-cli-publishes-last: every case passed"
