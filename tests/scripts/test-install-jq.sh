#!/usr/bin/env bash
# CI gets the newest jq, verified, and an outage of the release storage gets
# the last copy that was verified (#660).
#
# Every release file is served by one host. When it answers HTTP 504 for
# longer than the retries last, a job that needs jq fails before it tests
# anything. The install-jq action keeps a verified copy in actions/cache.
#
# This runs the action's own steps, in the order and under the `if:` the
# runner would give them, with a stub `curl` that serves a fake release and
# injects the outage, a stub `sleep` that records the wait, and a list
# standing in for the cache service. What it must hold:
#
#   - a healthy download installs the newest release, kept copy or not;
#   - an outage installs the kept copy at once, and says which and why;
#   - a download that fails its checksum fails the job, kept copy or not;
#   - a kept copy that fails the SHA-256 kept with it is never installed;
#   - nor is one its release does not vouch for, whatever is kept with it;
#   - when nothing outside the cache answers, the kept copy is refused (#669);
#   - an outage with no usable copy waits, and then fails;
#   - a cache service that is down as well does not cut that wait short (#668);
#   - keep-jq.yml lets a consumer keep a copy on its default branch.
#
#   bash tests/scripts/test-install-jq.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
command -v python3 >/dev/null 2>&1 || { echo "FAIL  python3 is required" >&2; exit 1; }
python3 -c 'import yaml' 2>/dev/null || {
    echo "FAIL  the python3 yaml module is required (pip install pyyaml)" >&2
    exit 1
}
[ -f "$REPO/.github/actions/install-jq/action.yml" ] || {
    echo "FAIL  there is no .github/actions/install-jq: core ships no verified, kept jq download" >&2
    exit 1
}
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

python3 - "$REPO" "$work" <<'PY'
import hashlib, json, os, re, subprocess, sys
from pathlib import Path

import yaml

REPO, ROOT = Path(sys.argv[1]), Path(sys.argv[2])
ACTION_DIR = REPO / ".github/actions/install-jq"
ACTION = yaml.safe_load((ACTION_DIR / "action.yml").read_text())
NEWEST, OLDER = "1.9.0", "1.8.2"
WINDOWS = "jq-windows-amd64.exe"
ASSETS = {("Windows", "X64"): WINDOWS, ("Windows", "ARM64"): "jq-windows-arm64.exe",
          ("Linux", "X64"): "jq-linux-amd64", ("Linux", "ARM64"): "jq-linux-arm64",
          ("macOS", "X64"): "jq-macos-amd64", ("macOS", "ARM64"): "jq-macos-arm64"}


def binary(version, asset=WINDOWS):
    return f"#!/bin/sh\n# {asset}\necho jq-{version}\n".encode()


# What the releases API publishes for each file of each release.
DIGESTS = {v: {a: "sha256:" + hashlib.sha256(binary(v, a)).hexdigest() for a in ASSETS.values()}
           for v in (NEWEST, OLDER)}
DIGESTS["1.7.1"] = {a: None for a in ASSETS.values()}


# $STUB/state.json names the hosts that are down. A release file is answered
# by the storage host, after a redirect from github.com, as the real ones are.
CURL = r'''
import json, os, re, sys
from pathlib import Path
stub = Path(os.environ["STUB"])
state = json.loads((stub / "state.json").read_text())
args, out, write, auth, retries, url = sys.argv[1:], None, "", "", 0, ""
takes = {"-o", "-H", "-w", "--retry", "--retry-delay", "--retry-max-time",
         "--connect-timeout", "--max-time"}
while args:
    a = args.pop(0)
    v = args.pop(0) if a in takes else None
    if a == "-o": out = v
    elif a == "-w": write = v
    elif a == "--retry": retries = int(v)
    elif a == "-H" and v.startswith("Authorization: "): auth = v[15:]
    elif not a.startswith("-"): url = a
with open(stub / "calls", "a") as log:
    log.write(f"{url}|auth={auth}|retries={retries}\n")
n = len((stub / "calls").read_text().splitlines())
down = set() if state["ends_after"] and n > state["ends_after"] else set(state["down"])
def finish(status, body=b"", effective=url):
    if status < 400:
        if out is None: sys.stdout.buffer.write(body)
        elif out != "/dev/null": Path(out).write_bytes(body)
        sys.stdout.flush()
    sys.stdout.write(write.replace("%{http_code}", str(status)).replace("%{url_effective}", effective))
    if status >= 400:
        print(f"curl: (22) The requested URL returned error: {status}", file=sys.stderr)
        sys.exit(22)
    sys.exit(0)
site = "https://github.com/jqlang/jq/releases"
if url == f"{site}/latest":
    finish(504) if "github" in down else finish(200, effective=f"{site}/tag/jq-{state['newest']}")
if url == "https://api.github.com/repos/jqlang/jq/releases/latest":
    finish(504) if "api" in down else finish(200, json.dumps({"tag_name": f"jq-{state['newest']}"}, indent=2).encode())
m = re.fullmatch(r"https://api\.github\.com/repos/jqlang/jq/releases/tags/jq-([^/]+)", url)
if m:
    if "api" in down: finish(504)
    if "api-quota" in down: finish(403)
    if m[1] not in state["digests"]: finish(404)
    # As the real one: `name` before `digest`, an uploader between them, and a
    # null digest for a release older than the field.
    finish(200, json.dumps({"tag_name": f"jq-{m[1]}", "name": f"jq {m[1]}", "assets": [
        {"name": a, "uploader": {"login": "x"}, "digest": d}
        for a, d in state["digests"][m[1]].items()], "body": '"digest": "sha256:0"'}, indent=2).encode())
m = re.fullmatch(re.escape(site) + r"/download/jq-([^/]+)/([^/]+)", url)
if m:
    if down & {"github", "storage", m[2]}: finish(504)
    f = stub / "release" / m[2]
    finish(200, f.read_bytes()) if m[1] == state["newest"] and f.is_file() else finish(404)
print(f"curl: (6) Could not resolve host: {url}", file=sys.stderr)
sys.exit(6)
'''


class Job:
    """One runner running the action once. `cache` is shared between jobs."""
    count = 0

    def __init__(self, cache=None, runner=("Windows", "X64"), version=NEWEST):
        Job.count += 1
        self.root = ROOT / str(Job.count)
        self.temp, self.workspace = self.root / "temp", self.root / "workspace"
        self.stub, self.bin = self.root / "stub", self.root / "bin"
        for d in (self.temp, self.workspace, self.stub / "release", self.bin):
            d.mkdir(parents=True)
        self.cache = [] if cache is None else cache
        self.cache_down, self.runner, self.version = False, runner, version
        self.files = {a: binary(version, a) for a in ASSETS.values()}
        self.files["sha256sum.txt"] = "".join(
            f"{hashlib.sha256(d).hexdigest()}  {a}\n" for a, d in self.files.items()).encode()
        self.script("curl", f"#!{sys.executable} -I\n{CURL}")
        self.script("sleep", '#!/bin/sh\necho "$1" >> "$STUB/slept"\n')

    def script(self, name, text):
        (self.bin / name).write_text(text)
        (self.bin / name).chmod(0o755)

    def expand(self, text, outputs):
        def value(m):
            e = m[1].strip()
            if e == "github.token":
                return "test-token"
            s = re.fullmatch(r"steps\.([\w-]+)\.outputs\.([\w-]+)", e)
            if not s:
                raise SystemExit(f"FAIL  this test cannot evaluate ${{{{ {e} }}}}")
            return outputs.get(s[1], {}).get(s[2], "")
        return re.sub(r"\$\{\{(.*?)\}\}", value, str(text))

    def wanted(self, cond, outputs, failed):
        if "always()" not in cond and failed:
            return False
        cond = re.sub(r"steps\.([\w-]+)\.outputs\.([\w-]+)",
                      lambda m: repr(outputs.get(m[1], {}).get(m[2], "")), cond)
        cond = cond.replace("always()", "True").replace("&&", " and ").replace("||", " or ")
        return bool(eval(cond, {"__builtins__": {}}))

    def cache_action(self, which, given):
        if self.cache_down:
            return False, {}
        where, key = self.workspace / given["path"].strip(), given["key"]
        if which == "save":
            if not any(e["key"] == key for e in self.cache):
                self.cache.append({"key": key, "files": {f.name: f.read_bytes() for f in where.iterdir()}})
                self.saved.append(key)
            return True, {}
        hit = [e for e in self.cache if e["key"] == key]
        for prefix in given.get("restore-keys", "").split():
            hit = hit or [e for e in self.cache if e["key"].startswith(prefix)]
        if hit and str(given.get("lookup-only", "")).lower() != "true":
            where.mkdir(parents=True, exist_ok=True)
            for name, data in hit[-1]["files"].items():
                (where / name).write_bytes(data)
        return True, {"cache-hit": "true" if hit and hit[-1]["key"] == key else "false"}

    def run(self, *down, ends_after=0):
        for name, data in self.files.items():
            (self.stub / "release" / name).write_bytes(data)
        (self.stub / "state.json").write_text(json.dumps(
            {"down": down, "ends_after": ends_after, "newest": self.version, "digests": DIGESTS}))
        self.saved, outputs, failed, self.out = [], {}, False, ""
        path_file, summary = self.root / "path", self.root / "summary"
        path_file.touch()
        summary.touch()
        for i, step in enumerate(ACTION["runs"]["steps"]):
            if not self.wanted(str(step.get("if", "True")), outputs, failed):
                continue
            sid = step.get("id", f"step{i}")
            if "uses" in step:
                which = {"actions/cache/restore": "restore", "actions/cache/save": "save"}[step["uses"].split("@")[0]]
                ok, outputs[sid] = self.cache_action(
                    which, {k: self.expand(v, outputs) for k, v in step["with"].items()})
            else:
                output = self.root / f"output{i}"
                output.touch()
                env = {"PATH": f"{self.bin}:{os.environ['PATH']}", "HOME": str(self.root),
                       "STUB": str(self.stub), "RUNNER_TEMP": str(self.temp),
                       "RUNNER_OS": self.runner[0], "RUNNER_ARCH": self.runner[1],
                       "GITHUB_WORKSPACE": str(self.workspace), "GITHUB_ACTION_PATH": str(ACTION_DIR),
                       "GITHUB_PATH": str(path_file), "GITHUB_OUTPUT": str(output),
                       "GITHUB_STEP_SUMMARY": str(summary),
                       **{k: self.expand(v, outputs) for k, v in (step.get("env") or {}).items()}}
                p = subprocess.run(["bash", "--noprofile", "--norc", "-e", "-o", "pipefail", "-c", step["run"]],
                                   cwd=self.workspace, env=env, text=True,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
                self.out += p.stdout
                ok = p.returncode == 0
                outputs[sid] = dict(l.split("=", 1) for l in output.read_text().splitlines())
            failed = failed or not (ok or step.get("continue-on-error"))
        self.ok = not failed
        read = lambda f: f.read_text() if f.exists() else ""
        self.calls = read(self.stub / "calls").splitlines()
        self.slept = sum(map(int, read(self.stub / "slept").split()))
        self.summary = summary.read_text()
        self.outputs = {n: self.expand(o["value"], outputs) for n, o in ACTION["outputs"].items()}
        # What a later step finds on PATH.
        name = "jq.exe" if self.runner[0] == "Windows" else "jq"
        found = [Path(d) / name for d in path_file.read_text().splitlines() if (Path(d) / name).is_file()]
        self.jq = found[0] if found else None
        self.says = subprocess.run([self.jq], capture_output=True, text=True).stdout.strip() if found else ""
        return self

    def warned(self, *words):
        return any(l.startswith("::warning::") and all(w in l for w in words) for l in self.out.splitlines())


bad = 0
def want(good, message):
    global bad
    bad += not good
    print(f"{'ok   ' if good else 'FAIL '} {message}")


def kept(*versions):
    """The cache as healthy runs of these releases, oldest first, left it."""
    cache = []
    for v in versions:
        Job(cache, version=v).run()
    return cache


want("version" not in (ACTION.get("inputs") or {}), "the action takes no version input")

j = Job(kept(OLDER)).run()
want(j.ok and j.says == f"jq-{NEWEST}", "healthy: the newest release is installed although an older copy is kept")
want(j.outputs["version"] == f"jq-{NEWEST}" and j.outputs["path"] == str(j.jq), "healthy: its version and path are outputs")
want(NEWEST in j.summary, "healthy: the version used is recorded in the run's summary")
want("::warning::" not in j.out and j.slept == 0, "healthy: neither warns nor waits")
want(len(j.saved) == 1 and WINDOWS in j.saved[0] and j.saved[0].endswith(NEWEST),
     "healthy: the verified copy is kept under its file and version")
want(list(j.workspace.iterdir()) == [], "healthy: nothing is left in the workspace")
again = Job(j.cache).run()
want(again.ok and again.saved == [], "healthy: a version already kept is not saved again")

for runner, asset in ASSETS.items():
    j = Job(runner=runner).run()
    want(j.ok and asset in j.jq.read_text() and j.says == f"jq-{NEWEST}", f"{'-'.join(runner)}: installs {asset}")
j = Job(runner=("Linux", "S390X")).run()
want(not j.ok and "::error::" in j.out and not j.calls, "a runner it has no build for fails, and says so")

j = Job()
j.cache_down = True
want(j.run().ok and j.says == f"jq-{NEWEST}", "a cache service that is down does not fail a healthy install")

j = Job(kept("1.7.1", OLDER)).run("storage")
want(j.ok and j.says == f"jq-{OLDER}" and j.slept == 0, "storage down: the most recent kept copy is installed at once")
want(j.warned(OLDER, NEWEST, "download"), "storage down: warns with the version installed and the one it could not download")
want(j.outputs["version"] == f"jq-{OLDER}" and OLDER in j.summary, "storage down: the kept version is the one recorded")
want(j.saved == [] and list(j.workspace.iterdir()) == [], "storage down: saves nothing and leaves nothing")

j = Job(kept(OLDER)).run("github", "api", "storage")
want(not j.ok and j.says == "" and "refused" in j.out,
     "all down: the kept copy is refused when the newest cannot be named")
want(j.slept == 360 and j.saved == [], "all down: it waits for a host before failing, and saves nothing")

j = Job(kept(OLDER)).run("sha256sum.txt")
want(j.ok and j.says == f"jq-{OLDER}", "checksums down: a download that cannot be verified is not installed")

j = Job(kept(NEWEST, OLDER)).run("storage")
want(j.ok and j.says == f"jq-{NEWEST}", "storage down: a kept copy of the newest is preferred")

j = Job(kept(OLDER))
j.files[WINDOWS] = binary(NEWEST) + b"# tampered\n"
j.run()
want(len(j.cache) == 1 and not j.ok and j.says == "", "a download that fails its checksum fails the job, kept copy or not")
want("::error::" in j.out and j.slept == 0 and j.saved == [], "a failed checksum is an error, is not waited on and is not kept")
j = Job(kept(OLDER))
j.files["sha256sum.txt"] = b"0" * 64 + b"  jq-linux-amd64\n"
j.run()
want(not j.ok and j.says == "", "a download its release lists no checksum for fails the job")
j = Job(kept(OLDER))
del j.files[WINDOWS]
j.run()
want(not j.ok and j.slept == 0 and WINDOWS in j.out, "a release without this file fails at once, naming it")

def swapped(f): f[WINDOWS] = binary("6.6.6")
def truncated(f): f[WINDOWS] = f[WINDOWS][:-5]
def no_hash(f): f.pop("sha256")
def junk_hash(f): f["sha256"] = b"junk\n"
def hostile_version(f): f["version"] = b"../../1.8.2\n"
def empty(f): f.clear()
for damage in (swapped, truncated, no_hash, junk_hash, hostile_version, empty):
    cache = kept(OLDER)
    damage(cache[0]["files"])
    j = Job(cache).run("storage")
    want(not j.ok and j.says == "" and "refused" in j.out, f"kept copy {damage.__name__}: refused, and the job fails")
cache = kept(OLDER)
swapped(cache[0]["files"])
j = Job(cache).run("storage", ends_after=4)
want(j.ok and j.says == f"jq-{NEWEST}", "a refused copy still lets a download that recovers be installed")

# The kept SHA-256 is in the same cache entry as the copy, so whoever can
# replace one can replace both (#669).
def substituted(version=OLDER):
    cache = kept(version)
    f = cache[0]["files"]
    swapped(f)
    f["sha256"] = hashlib.sha256(f[WINDOWS]).hexdigest().encode() + b"\n"
    return cache


j = Job(substituted()).run("storage")
want(not j.ok and j.says == "" and "refused" in j.out,
     "kept copy and its kept SHA-256 both replaced: refused, and the job fails")
j = Job(substituted()).run("github", "api", "storage")
want(not j.ok and j.says == "" and "refused" in j.out,
     "kept copy and its kept SHA-256 both replaced, every host down: refused, and the job fails")
j = Job(substituted(NEWEST)).run(WINDOWS, "api")
want(not j.ok and j.says == "" and "refused" in j.out,
     "both replaced, API down: refused by the release's own sha256sum.txt")
j = Job(substituted()).run("storage", "api-quota")
want(not j.ok and j.says == "" and "refused" in j.out,
     "both replaced, API refuses to answer: that is no outage, and the copy is refused")
j = Job(kept("1.7.1")).run("storage")
want(not j.ok and j.says == "" and "refused" in j.out,
     "a kept copy whose release publishes no digest is refused")
j = Job(kept(OLDER)).run("storage")
want(j.ok and j.says == f"jq-{OLDER}" and not j.warned("outside the cache"),
     "a kept copy its release vouches for is installed, without a warning that it is unverified")
j = Job(kept(OLDER)).run("github", "api", "storage")
want(not j.ok and j.warned(OLDER, "refused", "outside the cache"),
     "all down: nothing outside the cache vouches for the copy, so it is refused")

j = Job().run("storage")
want(not j.ok and j.says == "" and "::error::" in j.out, "nothing kept: an outage fails the job")
want(j.slept >= 300 and j.saved == [], "nothing kept: it waits at least five minutes first, and saves nothing")
want(all(c.endswith("|retries=5") for c in j.calls), "nothing kept: every fetch keeps its retries")
j = Job(kept(OLDER), runner=("Windows", "ARM64")).run("storage")
want(not j.ok and j.says == "", "another platform's copy is not used")
# The older copy is there to be missed: a restore that worked would install it
# without a wait. The storage is still down at the first try after a wait (#668).
j = Job(kept(OLDER))
j.cache_down = True
j.run("storage", ends_after=4)
want(j.ok and j.says == f"jq-{NEWEST}" and j.slept > 0,
     "storage and cache service both down: it waits, and installs the newest once the storage recovers")
j = Job().run("github", "api", "storage", ends_after=3)
want(j.ok and j.says == f"jq-{NEWEST}" and j.slept > 0 and len(j.saved) == 1,
     "nothing kept: an outage that ends installs the newest and keeps it")
want(all(c.startswith("https://api.github.com/") for c in j.calls if "auth=Bearer" in c)
     and any("auth=Bearer" in c for c in j.calls), "the token is sent to the API only")

keep = REPO / ".github/workflows/keep-jq.yml"
flow = yaml.safe_load(keep.read_text()) if keep.is_file() else {}
on = flow.get(True) or {}
want("workflow_call" in on, "keep-jq.yml is there for a consumer to call from its default branch")
want(any(str(s.get("uses", "")).startswith("antimatter-studios/rust-fs-core/.github/actions/install-jq@")
         for job in flow.get("jobs", {}).values() for s in job.get("steps", [])),
     "keep-jq.yml installs jq with this action, which is what keeps it")
sys.exit(1 if bad else 0)
PY
rc=$?
[ "$rc" -eq 0 ] && echo "ok    install-jq installs the newest verified jq, and survives an outage on its last verified copy"
exit "$rc"
