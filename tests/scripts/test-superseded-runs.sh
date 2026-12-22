#!/usr/bin/env bash
# A newer run of a pull request cancels the older one, and no other run is
# ever cancelled or replaced.
#
#   bash tests/scripts/test-superseded-runs.sh
#
# THREE KINDS OF RUN MUST SURVIVE A LATER ONE:
#
#   - the run of a pull request titled "red:", the evidence that its test
#     fails;
#   - a run that is not a pull request's: a push, the merge queue, the
#     schedule, a manual run;
#   - a pull request's working run, when the later event does no work. The
#     run-pipeline gate holds back a draft without the label
#     `run-pipeline:true`, so cancelling for one would leave no result.
#
# SURVIVING TAKES A GROUP OF ITS OWN. GitHub keeps one waiting run per group
# and replaces it with the next, even with cancel-in-progress off, so a run
# that shares a group is not safe.
#
# A REUSABLE WORKFLOW SETS NO GROUP. Its expressions see the caller's event,
# so a group there could cancel runs of the repository that calls it.
#
# The expressions are evaluated rather than compared, so a reworded one is
# judged by what it does. Settings known to be right and wrong go through the
# same judgement first, so it is itself shown to work. Needs python3 with
# PyYAML, as test-ci-gate.sh does.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.." || exit 1
python3 - <<'PY'
import glob, re, sys, yaml

def text(v):
    return "" if v is None else str(v).lower() if isinstance(v, bool) else str(v)

def evaluate(expr, github):
    def lookup(path):
        v = github
        for key in path.split("."):
            if key == "*":
                v = v or []
            elif isinstance(v, list):
                v = [item.get(key) for item in v]
            else:
                v = v.get(key) if isinstance(v, dict) else None
        return v
    def contains(where, what):
        if isinstance(where, list):
            return text(what).lower() in [text(item).lower() for item in where]
        return text(what).lower() in text(where).lower()
    expr = expr.replace("&&", " and ").replace("||", " or ")
    expr = re.sub(r"!(?!=)", " not ", expr)
    expr = re.sub(r"\bgithub\.([A-Za-z_.*]+)", r"_g('\1')", expr)
    return eval(expr.strip(), {"__builtins__": {}, "_g": lookup, "true": True, "false": False,
        "contains": contains,
        "startsWith": lambda s, p: text(s).lower().startswith(text(p).lower()),
        "format": lambda t, *a: re.sub(r"\{(\d+)\}", lambda m: text(a[int(m[1])]), t)})

def fill(setting, github):
    return re.sub(r"\$\{\{(.*?)\}\}", lambda m: text(evaluate(m[1], github)), text(setting))

RUN_IDS = iter(range(1000, 10**9))

def run(event, sha="a", workflow="CI"):
    return {"workflow": workflow, "event_name": event, "run_id": next(RUN_IDS), "sha": sha,
            "ref": "refs/heads/main", "ref_name": "main", "head_ref": "", "event": {}}

def pr(number, sha="a", title="fix: the bound is checked", draft=False, labels=(), workflow="CI"):
    github = run("pull_request", workflow=workflow)
    # github.sha is the merge commit there, not the head.
    github.update(sha="merge-" + sha, ref=f"refs/pull/{number}/merge",
                  ref_name=f"{number}/merge", head_ref=f"fix/{number}")
    github["event"] = {"pull_request": {"number": number, "title": title, "draft": draft,
        "head": {"sha": sha}, "labels": [{"name": name} for name in labels]}}
    return github

RUN_LABEL = ("run-pipeline:true",)
RED = "red: the bound is checked"
EVENTS = ("push", "merge_group", "schedule", "workflow_dispatch")
NOT_CANCELLED = "a push does not cancel the pull request's superseded run"
READY_PAIR = "marking a labelled draft ready leaves two full runs of one commit"
OTHER_PR = "one pull request's run can stop another's"
IDLE = "an event that does no work can cancel a run that does"
RED_LOST = "a red: pull request's run can be cancelled or replaced"
def lost(event): return f"a {event} run can be cancelled or replaced"

def judge(group, cancel):
    """What a workflow with these two settings gets wrong."""
    def same_group(old, new):
        # Group names are case-insensitive.
        return fill(group, old).lower() == fill(group, new).lower()
    def cancels(old, new):
        return same_group(old, new) and fill(cancel, new) == "true"
    faults = []
    if not cancels(pr(7, "a"), pr(7, "b")):
        faults.append(NOT_CANCELLED)
    if not cancels(pr(7, draft=True, labels=RUN_LABEL), pr(7, labels=RUN_LABEL)):
        faults.append(READY_PAIR)
    if same_group(pr(7), pr(8)):
        faults.append(OTHER_PR)
    # A draft that lost the label, or that only got an unrelated one.
    working = (pr(7), pr(7, draft=True, labels=RUN_LABEL))
    if any(same_group(old, pr(7, draft=True, labels=labels))
           for old in working for labels in ((), ("claimed",))):
        faults.append(IDLE)
    # A label event starts a second run of the same commit, and the fix may be
    # pushed before or after the title loses its "red:".
    red = dict(title=RED, draft=True, labels=RUN_LABEL)
    if any(same_group(pr(7, "a", **red), later)
           for later in (pr(7, "a", **red), pr(7, "b", **red), pr(7, "b"))):
        faults.append(RED_LOST)
    for event in EVENTS:
        # The same commit twice is still two runs, and so is a later commit.
        if any(same_group(run(event), later) for later in (run(event), run(event, "b"), pr(7))):
            faults.append(lost(event))
    return faults

IS_PR = "github.event_name == 'pull_request'"
NOT_RED = "!startsWith(github.event.pull_request.title, 'red:')"
WORKS = ("(!github.event.pull_request.draft"
         " || contains(github.event.pull_request.labels.*.name, 'run-pipeline:true'))")
def grouped(*when): return "ci-${{ " + " && ".join(when) + " && github.ref || github.run_id }}"
BY_COMMIT = ("${{ startsWith(github.event.pull_request.title, 'red:')"
             " && format('-red-{0}', github.event.pull_request.head.sha) || '' }}")
REST = [lost(event) for event in EVENTS]
KNOWN = [
    ("a right one", grouped(IS_PR, NOT_RED, WORKS), True, []),
    ("nothing is cancelled", grouped(IS_PR, NOT_RED, WORKS), False, [NOT_CANCELLED, READY_PAIR]),
    ("one group for everything", "ci", True, [OTHER_PR, IDLE, RED_LOST] + REST),
    ("a group per run", "ci-${{ github.run_id }}", True, [NOT_CANCELLED, READY_PAIR]),
    ("a group per ref", "ci-${{ github.ref }}", True, [IDLE, RED_LOST] + REST),
    ("a group per commit off pull requests",
     "ci-${{ github.event.pull_request.number || github.sha }}", True, [IDLE, RED_LOST] + REST),
    ("events that do no work share the group", grouped(IS_PR, NOT_RED), True, [IDLE]),
    ("only ready pull requests are grouped",
     grouped(IS_PR, NOT_RED, "!github.event.pull_request.draft"), True, [READY_PAIR]),
    ("red: runs share the pull request's group", grouped(IS_PR, WORKS), True, [RED_LOST]),
    ("red: runs of one commit share a group", grouped(IS_PR, WORKS) + BY_COMMIT, True, [RED_LOST]),
]
wrong = 0
for name, group, cancel, expected in KNOWN:
    found = judge(group, cancel)
    if sorted(found) != sorted(expected):
        wrong += 1
        print(f"FAIL  this guard misjudges '{name}': expected {expected}, found {found}")
if wrong:
    sys.exit(1)

faults, judged = [], {}
for path in sorted(glob.glob(".github/workflows/*.yml")):
    with open(path, encoding="utf-8") as handle:
        workflow = yaml.safe_load(handle)
    on = workflow.get("on", workflow.get(True))  # YAML 1.1 reads `on` as true.
    on = on if isinstance(on, dict) else dict.fromkeys([on] if isinstance(on, str) else on)
    setting = workflow.get("concurrency")
    if "workflow_call" in on:
        if setting or any(job.get("concurrency") for job in workflow["jobs"].values()):
            faults.append(f"{path}: a reusable workflow sets a group, which can cancel a caller's runs")
        continue
    # A workflow that only answers a pull request closing has no newer run.
    if "pull_request" not in on or (on["pull_request"] or {}).get("types") == ["closed"]:
        continue
    if not isinstance(setting, dict) or not {"group", "cancel-in-progress"} <= set(setting):
        faults.append(f"{path}: no concurrency group with cancel-in-progress, "
                      "so a push never cancels the run it supersedes")
        continue
    faults += [f"{path}: {fault}" for fault in judge(setting["group"], setting["cancel-in-progress"])]
    # Groups are the repository's, not the workflow's.
    name = fill(setting["group"], pr(7, workflow=workflow.get("name", path))).lower()
    if name in judged:
        faults.append(f"{path}: shares a group with {judged[name]}, so one cancels the other")
    judged[name] = path
if not judged and not faults:
    faults.append("no workflow runs on pull requests, so nothing was judged")
for fault in faults:
    print("FAIL  " + fault)
if faults:
    sys.exit(1)
print(f"PASS  only a pull request's superseded run is cancelled, in {len(judged)} workflows "
      f"({len(KNOWN) - 1} ways to break it are caught)")
PY
