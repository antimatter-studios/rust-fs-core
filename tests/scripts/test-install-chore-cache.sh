#!/usr/bin/env bash
# The chore installer survives an outage of the release storage by
# installing the last copy it verified.
#
# Every way to a chore release ends at one host: the release download and
# the REST API's asset endpoint both redirect to
# release-assets.githubusercontent.com. When that host answers HTTP 504 for
# longer than the retries last, a job failed before it tested anything
# (fs-linux-test-harness#212). So a verified tarball is kept in
# actions/cache, and an outage installs that.
#
# This runs the action's own steps, in the order and under the `if:` the
# runner would give them, with a stub `curl` that serves a fake release and
# injects the outage, a stub `sleep` that records the wait, and a directory
# standing in for the cache service. What it must hold:
#
#   - an outage installs the kept copy at once, and says which and why;
#   - a kept copy that fails the SHA-256 kept with it is never installed;
#   - with no usable copy an outage still waits, and then still fails;
#   - a healthy download always installs the newest, kept copy or not.
#
#   bash tests/scripts/test-install-chore-cache.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
command -v python3 >/dev/null 2>&1 || { echo "FAIL  python3 is required" >&2; exit 1; }
python3 -c 'import yaml' 2>/dev/null || {
    echo "FAIL  the python3 yaml module is required (pip install pyyaml)" >&2
    exit 1
}
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

python3 - "$REPO/.github/actions/install-chore" "$work" <<'PY'
import concurrent.futures, hashlib, io, json, os, re, shutil, subprocess, sys, tarfile
from pathlib import Path

import yaml

ACTION_DIR, ROOT = Path(sys.argv[1]), Path(sys.argv[2])
ACTION = yaml.safe_load((ACTION_DIR / "action.yml").read_text())
STEPS = ACTION["runs"]["steps"]
TOKEN = "test-token"
API = "https://api.github.com/repos/antimatter-studios/chore"
NEWEST = "0.25.0"
PREFIX_PLATFORM = "linux-x86_64"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def tarball(version, says=None):
    """A release tarball whose chore prints `says`, by default its version."""
    body = f"#!/bin/sh\necho 'chore {says or version}'\n".encode()
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        info = tarfile.TarInfo(f"chore-{version}/chore")
        info.size, info.mode = len(body), 0o755
        tar.addfile(info, io.BytesIO(body))
    return buf.getvalue()


def asset(version, platform=PREFIX_PLATFORM):
    return f"chore-{version}-{platform}.tar.gz"


# The stub curl. $STUB/state.json names the hosts that are down; `calls`
# counts down an outage that ends. An asset request to github.com or the API
# is answered with a redirect to the storage host, as the real ones are.
CURL = r'''
import json, os, re, sys
from pathlib import Path
stub = Path(os.environ["STUB"])
state = json.loads((stub / "state.json").read_text())
args, out, headers, write, accept, auth, retries, url = sys.argv[1:], None, None, "", "", "", "0", ""
takes = {"-o", "-H", "-w", "--write-out", "--dump-header", "--retry", "--retry-delay",
         "--retry-max-time", "--connect-timeout", "--max-time"}
while args:
    a = args.pop(0)
    v = args.pop(0) if a in takes else None
    if a == "-o": out = v
    elif a == "--dump-header": headers = v
    elif a in ("-w", "--write-out"): write = v
    elif a == "--retry": retries = v
    elif a == "-H" and v.startswith("Accept: "): accept = v[8:]
    elif a == "-H" and v.startswith("Authorization: "): auth = v[15:]
    elif not a.startswith("-"): url = a
with open(stub / "calls", "a") as log:
    log.write(f"{url}|accept={accept}|auth={auth}|retries={retries}\n")
n = len((stub / "calls").read_text().splitlines())
down = set(state["down"])
if state.get("ends_after") and n > state["ends_after"]:
    down = set()
head = []
def finish(status, host, body=b""):
    head.append(f"HTTP/2 {status}\r\n\r\n")
    if headers:
        with open(headers, "w") as h: h.write("".join(head))
    if status >= 400:
        for _ in range(int(retries) + 1):
            print(f"curl: (22) The requested URL returned error: {status}", file=sys.stderr)
        sys.exit(22)
    if out: Path(out).write_bytes(body) if out != "/dev/null" else None
    else: sys.stdout.buffer.write(body)
    if "url_effective" in write: sys.stdout.write(effective)
    sys.exit(0)
def storage(name):
    head.append("HTTP/2 302\r\nLocation: https://release-assets.githubusercontent.com/x?sig=private-query\r\n\r\n")
    if "storage" in down: finish(504, "storage")
    f = stub / "release" / name
    finish(200, "storage", f.read_bytes()) if f.is_file() else finish(404, "storage")
effective = url
api = state["api"]
if url == "https://github.com/antimatter-studios/chore/releases/latest":
    if "github" in down: finish(504, "github")
    effective = f"https://github.com/antimatter-studios/chore/releases/tag/v{state['newest']}"
    finish(200, "github")
m = re.fullmatch(r"https://github\.com/antimatter-studios/chore/releases/download/v[^/]+/([^/]+)", url)
if m:
    if "github" in down: finish(504, "github")
    storage(m[1])
if url.startswith(api):
    if "api" in down: finish(504, "api")
    if auth != "Bearer test-token": finish(401, "api")
    if url.endswith("/releases/latest") or "/releases/tags/v" in url:
        finish(200, "api", (stub / "release.json").read_bytes())
    m = re.search(r"/releases/assets/(\d+)$", url)
    if m:
        if accept != "application/octet-stream": finish(200, "api", b'{"id": 0}')
        storage(state["ids"][m[1]])
print(f"curl: (6) Could not resolve host: {url}", file=sys.stderr)
sys.exit(6)
'''


class Job:
    """One runner running the action once. `cache` is shared between jobs."""

    def __init__(self, name, cache=None, layout="hosted"):
        self.root = ROOT / name / layout
        # Two runners keep their temp and work directories in different
        # places, and a copy one saved must serve the other.
        self.temp = self.root / ("work/_temp" if layout == "hosted" else "_work/_temp")
        self.workspace = self.root / ("work/r/r" if layout == "hosted" else "_work/deeper/r/r")
        self.home, self.stub, self.bin = self.root / "home", self.root / "stub", self.root / "bin"
        for d in (self.temp, self.workspace, self.home, self.stub / "release", self.bin):
            d.mkdir(parents=True)
        self.cache = cache if cache is not None else []
        self.state = {"down": [], "newest": NEWEST, "api": API, "ids": {}}
        self.cache_down = False
        self.inputs = {k: (v or {}).get("default", "") for k, v in (ACTION.get("inputs") or {}).items()}
        self.publish(NEWEST, tarball(NEWEST))
        self.script("curl", f"#!{sys.executable} -I\n{CURL}")
        self.script("sleep", '#!/bin/sh\necho "$1" >> "$STUB/slept"\n')
        self.script("uname", '#!/bin/sh\ncase "$1" in -m) echo x86_64;; *) echo Linux;; esac\n')

    def script(self, name, text):
        (self.bin / name).write_text(text)
        (self.bin / name).chmod(0o755)

    def publish(self, version, data, listed=None, assets=None):
        rel = self.stub / "release"
        (rel / asset(version)).write_bytes(data)
        other = asset(version, "darwin-arm64")
        (rel / other).write_bytes(b"another platform")
        (rel / "checksums.txt").write_text(
            f"{sha(b'another platform')}  {other}\n{sha(listed or data)}  {asset(version)}\n")
        names = assets if assets is not None else ["checksums.txt", other, asset(version)]
        self.state["ids"] = {str(201 + i): n for i, n in enumerate(names)}
        self.state["newest"] = version
        # An uploader has a url of its own after the asset's name, and the
        # body quotes an asset's name.
        (self.stub / "release.json").write_text(json.dumps({
            "url": f"{API}/releases/100", "tag_name": f"v{version}", "name": f"v{version}",
            "assets": [{"url": f"{API}/releases/assets/{i}", "id": int(i), "name": n,
                        "uploader": {"url": "https://api.github.com/users/bot"}}
                       for i, n in self.state["ids"].items()],
            "body": f'Fixed, in order: one, "name": "{asset(version)}", two.'}, indent=2))

    # ---- the runner ----
    def expand(self, text, outputs):
        def value(m):
            e = m[1].strip()
            if e == "github.token":
                return TOKEN
            if e == "github.action_path":
                return str(ACTION_DIR)
            if e.startswith("inputs."):
                return self.expand(str(self.inputs[e[7:]]), outputs)
            s = re.fullmatch(r"steps\.([\w-]+)\.outputs\.([\w-]+)", e)
            if not s:
                raise SystemExit(f"FAIL  this test cannot evaluate ${{{{ {e} }}}}")
            return outputs.get(s[1], {}).get(s[2], "")
        return re.sub(r"\$\{\{(.*?)\}\}", value, str(text))

    def wanted(self, cond, outputs, failed):
        cond = re.sub(r"^\$\{\{(.*)\}\}$", r"\1", str(cond).strip())
        if "always()" not in cond and failed:
            return False
        cond = cond.replace("always()", "True")
        cond = re.sub(r"steps\.([\w-]+)\.outputs\.([\w-]+)",
                      lambda m: repr(outputs.get(m[1], {}).get(m[2], "")), cond)
        return bool(eval(cond.replace("&&", " and ").replace("||", " or "), {"__builtins__": {}}))

    def cache_action(self, which, given):
        """actions/cache: an entry is found by its key and its path, as
        written, and holds the files relative to the workspace."""
        if self.cache_down:
            return False, {}
        path, key = given["path"].strip(), given["key"]
        rel = os.path.relpath(self.workspace / os.path.expanduser(path), self.workspace)
        mine = [e for e in self.cache if e["path"] == path]
        if which == "save":
            if not any(e["key"] == key for e in mine):
                files = {f.name: f.read_bytes() for f in (self.workspace / rel).iterdir()}
                self.cache.append({"key": key, "path": path, "files": files})
                self.saved.append(key)
            return True, {}
        hit = [e for e in mine if e["key"] == key]
        for prefix in given.get("restore-keys", "").split():
            hit = hit or [e for e in mine if e["key"].startswith(prefix)]
        if hit and str(given.get("lookup-only", "")).lower() != "true":
            (self.workspace / rel).mkdir(parents=True, exist_ok=True)
            for name, data in hit[-1]["files"].items():
                (self.workspace / rel / name).write_bytes(data)
        return True, {"cache-hit": "true" if hit and hit[-1]["key"] == key else "false",
                      "cache-matched-key": hit[-1]["key"] if hit else ""}

    def run(self, *down, ends_after=None):
        self.state.update(down=list(down), ends_after=ends_after)
        (self.stub / "state.json").write_text(json.dumps(self.state))
        self.saved, outputs, failed, self.out = [], {}, False, ""
        path_file = self.root / "path"
        path_file.touch()
        for i, step in enumerate(STEPS):
            if not self.wanted(step.get("if", "True"), outputs, failed):
                continue
            sid = step.get("id", f"step{i}")
            if "uses" in step:
                action = step["uses"].split("@")[0]
                which = {"actions/cache/restore": "restore", "actions/cache/save": "save"}.get(action)
                if not which:
                    raise SystemExit(f"FAIL  this test does not know {action}")
                given = {k: self.expand(v, outputs) for k, v in step["with"].items()}
                ok, outputs[sid] = self.cache_action(which, given)
            else:
                text, output = self.root / f"step{i}.sh", self.root / f"output{i}"
                text.write_text(self.expand(step["run"], outputs))
                output.touch()
                env = {"PATH": f"{self.bin}:{os.environ['PATH']}", "HOME": str(self.home),
                       "STUB": str(self.stub), "RUNNER_TEMP": str(self.temp),
                       "GITHUB_WORKSPACE": str(self.workspace), "GITHUB_ACTION_PATH": str(ACTION_DIR),
                       "GITHUB_PATH": str(path_file), "GITHUB_OUTPUT": str(output),
                       **{k: self.expand(v, outputs) for k, v in (step.get("env") or {}).items()}}
                p = subprocess.run(["bash", "--noprofile", "--norc", "-e", "-o", "pipefail", str(text)],
                                   cwd=self.workspace, env=env, text=True,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
                self.out += p.stdout
                ok = p.returncode == 0
                outputs[sid] = dict(l.split("=", 1) for l in output.read_text().splitlines())
            failed = failed or not (ok or step.get("continue-on-error"))
        self.ok = not failed
        read = lambda f: f.read_text() if f.exists() else ""
        self.calls = read(self.stub / "calls").splitlines()
        self.slept = sum(int(x) for x in read(self.stub / "slept").split())
        chore = self.home / ".local/bin/chore"
        self.says = subprocess.run([chore], capture_output=True, text=True).stdout.strip() if chore.exists() else ""
        self.outputs = {n: self.expand(o["value"], outputs) for n, o in (ACTION.get("outputs") or {}).items()}
        self.on_path = path_file.read_text().split()
        return self


CASES = []
def case(f):
    CASES.append(f)
    return f


def kept(name, *versions):
    """The cache as healthy runs of these releases, oldest first, left it."""
    cache = []
    for v in versions:
        j = Job(f"{name}-keeps-{v}", cache)
        j.publish(v, tarball(v))
        j.run()
    return cache


@case
def healthy(want):
    j = Job("healthy", kept("healthy", "0.24.0")).run()
    want(j.ok and j.says == "chore 0.25.0", "installs the newest release although an older copy is kept")
    want(j.outputs.get("version") == "chore 0.25.0" and j.outputs.get("path") == f"{j.home}/.local/bin/chore",
         "reports the version and the path it installed")
    want(j.on_path == [f"{j.home}/.local/bin"], "puts the install directory on PATH")
    want("::warning::" not in j.out and j.slept == 0, "neither warns nor waits")
    want(not any("api.github.com" in c for c in j.calls), "does not ask the API when the download answers")
    want(len(j.saved) == 1 and PREFIX_PLATFORM in j.saved[0] and j.saved[0].endswith(NEWEST),
         "keeps the verified tarball under a key naming the os, the arch and the version")
    want(list(j.workspace.iterdir()) == [], "leaves nothing in the workspace")
    again = Job("healthy-again", j.cache).run()
    want(again.ok and again.saved == [], "does not save a version that is already kept")


@case
def cache_service_down(want):
    j = Job("cache-service-down")
    j.cache_down = True
    j.run()
    want(j.ok and j.says == "chore 0.25.0", "a cache service that fails does not fail a healthy install")


@case
def storage_outage(want):
    j = Job("storage-outage", kept("storage-outage", "0.23.0", "0.24.0"), layout="self-hosted").run("storage")
    want(j.ok and j.says == "chore 0.24.0", "installs the most recent kept copy, saved by another kind of runner")
    want(j.slept == 0, "does not wait for the outage when a good copy is kept")
    warned = [l for l in j.out.splitlines() if l.startswith("::warning::") and "0.24.0" in l]
    want(any("0.25.0" in l and "download" in l for l in warned),
         "warns, naming the version it installed and the release it could not download")
    want(j.outputs.get("version") == "chore 0.24.0", "reports the version it installed")
    want(j.saved == [], "saves nothing")
    want(list(j.workspace.iterdir()) == [], "leaves nothing in the workspace")
    want("504 from release-assets.githubusercontent.com" in j.out, "names the host that answered 504")
    want("302 from github.com" in j.out and "302 from api.github.com" in j.out,
         "names both hosts that redirected there")
    want("private-query" not in j.out, "prints no signed redirect")


@case
def total_outage(want):
    j = Job("total-outage", kept("total-outage", "0.24.0")).run("github", "api", "storage")
    want(j.ok and j.says == "chore 0.24.0", "installs the kept copy when the newest cannot be named")
    want(j.slept == 0, "does not wait when the newest cannot be named")
    want(any(l.startswith("::warning::") and "0.24.0" in l and "named" in l for l in j.out.splitlines()),
         "warns that the newest release could not be named")


@case
def newest_is_kept(want):
    j = Job("newest-is-kept", kept("newest-is-kept", "0.25.0", "0.24.0")).run("storage")
    want(j.ok and j.says == "chore 0.25.0", "prefers the kept copy of the newest release when it can be named")


@case
def tampered(want):
    evil = tarball("0.24.0", "tampered")
    def entry(change, name=""):
        cache = kept(f"tampered-{name or change.__name__}", "0.24.0")
        if cache:
            change(cache[-1]["files"])
        return cache
    def swapped(f): f[asset("0.24.0")] = evil
    def no_hash(f): f.pop("sha256", None); f[asset("0.24.0")] = evil
    def junk_hash(f): f["sha256"] = b"not a hash\n"
    def hostile_version(f): f["version"] = b"../../0.24.0\n"
    def empty(f): f.clear()
    for change in (swapped, no_hash, junk_hash, hostile_version, empty):
        name = change.__name__
        j = Job(f"tampered-{name}", entry(change)).run("storage")
        want(j.cache and not j.ok and j.says == "", f"{name}: the kept copy is refused, and nothing is installed")
        want("refused" in j.out, f"{name}: the refusal is said")
        want(j.slept >= 300, f"{name}: a refused copy does not shorten the wait")
    j = Job("tampered-recovers", entry(swapped, "recovers")).run("storage", ends_after=6)
    want(j.ok and j.says == "chore 0.25.0", "a refused copy leaves the download to be tried again")


@case
def nothing_kept(want):
    j = Job("nothing-kept").run("storage")
    want(not j.ok and j.says == "", "an outage with no kept copy fails, and installs nothing")
    want(j.slept >= 300, "it waits out at least five minutes first")
    want(j.saved == [], "it saves nothing")
    want(all(c.endswith("|retries=5") for c in j.calls), "every fetch keeps its retries")
    other = [{**e, "key": e["key"].replace(PREFIX_PLATFORM, "darwin-arm64")} for e in kept("other-platform", "0.24.0")]
    j = Job("other-platform", other).run("storage")
    want(not j.ok and j.says == "", "another platform's copy is not used")


@case
def outage_ends(want):
    j = Job("outage-ends").run("github", "api", "storage", ends_after=4)
    want(j.ok and j.says == "chore 0.25.0", "an outage with no kept copy that ends installs the newest")
    want(j.slept > 0, "it waited")
    want(len(j.saved) == 1, "it keeps the copy it then verified")


@case
def api_fallback(want):
    # github.com's own front end is down for downloads; the API is not.
    j = Job("api-fallback", kept("api-fallback", "0.24.0")).run("github")
    want(j.ok and j.says == "chore 0.25.0" and j.slept == 0, "fetches the newest through the API without a wait")
    assets = [c for c in j.calls if "/releases/assets/" in c]
    want([c.split("|")[0].rsplit("/", 1)[1] for c in assets] == ["203", "201"],
         "asks for this platform's tarball and the checksums, by their own ids")
    want(all(c.startswith("https://api.github.com/") for c in j.calls if "auth=Bearer" in c),
         "sends the token to the API only")


@case
def bad_download(want):
    j = Job("bad-download", kept("bad-download", "0.24.0"))
    j.publish(NEWEST, tarball(NEWEST, "tampered"), listed=tarball(NEWEST))
    j.run()
    want(not j.ok and j.says == "", "a download that fails its checksum fails the job, kept copy or not")
    want(j.saved == [], "and is not kept")
    j = Job("missing-asset")
    j.publish(NEWEST, tarball(NEWEST), assets=["checksums.txt"])
    j.run("github")
    want(not j.ok and j.slept == 0 and asset(NEWEST) in j.out,
         "a release without this platform fails at once, naming the asset")


@case
def destination(want):
    j = Job("destination")
    j.inputs["destination"] = str(j.root / "elsewhere")
    j.run()
    want(j.ok and (j.root / "elsewhere/chore").exists() and j.on_path == [str(j.root / "elsewhere")],
         "installs into the destination it is given")


def drive(f):
    lines, bad = [], 0
    def want(good, message):
        nonlocal bad
        lines.append(f"{'ok   ' if good else 'FAIL '} {f.__name__}: {message}")
        bad += not good
    try:
        f(want)
    except Exception as e:  # a case that cannot run is a failure, not a skip
        want(False, f"the case broke: {e!r}")
    return lines, bad


failed = 0
with concurrent.futures.ThreadPoolExecutor(4) as pool:
    for lines, bad in pool.map(drive, CASES):
        print("\n".join(lines))
        failed += bad
sys.exit(1 if failed else 0)
PY
rc=$?
[ "$rc" -eq 0 ] && echo "ok    install-chore survives an outage of the release storage on its last verified copy"
exit "$rc"
