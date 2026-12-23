#!/usr/bin/env bash
# A job that installs a cargo tool survives an outage of the release storage.
#
# taiki-e/install-action downloads its tools from GitHub's release storage.
# When that host answers HTTP 504 the action retries the same URL and fails;
# its fallbacks are for tools and platforms it does not know, not for a host
# that is down (#657). So each job must notice the outage before the action
# starts, and get the tool from somewhere else.
#
# This finds every job in .github/workflows that uses the action, and runs
# its install steps in order, under the `if:` the runner would give them,
# with a stub `curl` that injects the outage and a stub `cargo` standing in
# for crates.io. What each job must hold:
#
#   - with the release storage down, the tool and version the job names is
#     installed, and the action never starts;
#   - with everything up, the action installs it and nothing is built;
#   - with crates.io down too, or the wrong version built, the job fails;
#   - a 404 is an answer, not an outage, and is left to the action to report.
#
#   bash tests/scripts/test-cargo-tool-outage.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
command -v python3 >/dev/null 2>&1 || { echo "FAIL  python3 is required" >&2; exit 1; }
python3 -c 'import yaml' 2>/dev/null || {
    echo "FAIL  the python3 yaml module is required (pip install pyyaml)" >&2
    exit 1
}
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

python3 - "$REPO" "$work" <<'PY'
import os, re, subprocess, sys
from pathlib import Path

import yaml

REPO, ROOT = Path(sys.argv[1]), Path(sys.argv[2])
ACTION = "taiki-e/install-action"
# An action of this repository, by its path or by its published name.
OWN = re.compile(r"(?:\./|antimatter-studios/rust-fs-core/)(\.github/actions/[\w-]+)(?:@.*)?$")

# Every request ends at the release storage, as a release download does.
# `releases/latest` is answered by github.com itself.
CURL = r'''
import os, sys
status = os.environ["STORAGE"]
args, write, out, url = sys.argv[1:], "", None, ""
takes = {"-o", "-H", "-w", "--write-out", "-r", "--range", "--dump-header", "--retry",
         "--retry-delay", "--retry-max-time", "--connect-timeout", "--max-time"}
while args:
    a = args.pop(0)
    v = args.pop(0) if a in takes else None
    if a in ("-w", "--write-out"): write = v
    elif a == "-o": out = v
    elif not a.startswith("-"): url = a
with open(os.environ["LOG"], "a") as log: log.write(f"curl {url}\n")
final = url
if url.endswith("/releases/latest"):
    status, final = "200", url[:-len("latest")] + "tag/v9.9.9"
if out is None and status[0] == "2": sys.stdout.write("x")
sys.stdout.write(write.replace("%{http_code}", status).replace("%{url_effective}", final).replace("\\n", "\n"))
if status == "000": sys.exit(28)
sys.exit(0 if status[0] == "2" else 22)
'''

# `cargo install` puts a program in cargo's bin directory; `cargo x` runs
# `cargo-x`. $BUILDS is the version crates.io gives, or `down`.
CARGO = r'''
import os, re, subprocess, sys
from pathlib import Path
args = sys.argv[1:]
bin = Path(os.environ["HOME"]) / ".cargo/bin"
if args[:1] == ["install"]:
    with open(os.environ["LOG"], "a") as log: log.write("cargo " + " ".join(args) + "\n")
    if os.environ["BUILDS"] == "down": sys.exit("error: failed to download from crates.io")
    if "--locked" not in args: sys.exit("this test wants --locked")
    name, _, version = next(a for a in args[1:] if a.startswith("cargo-")).partition("@")
    if os.environ["BUILDS"] != "asked": version = os.environ["BUILDS"]
    bin.mkdir(parents=True, exist_ok=True)
    (bin / name).write_text(f"#!/bin/sh\necho '{name} {version or '9.9.9'}'\n")
    (bin / name).chmod(0o755)
    sys.exit(0)
program = bin / f"cargo-{args[0]}"
if not program.exists(): sys.exit(f"error: no such command: `{args[0]}`")
sys.exit(subprocess.run([program, *args]).returncode)
'''


def expand(text, scope):
    """`${{ a.b.c }}`, looked up in `scope`; anything else is refused."""
    def value(m):
        e = m[1].strip()
        if not re.fullmatch(r"[\w-]+(\.[\w-]+)+", e):
            raise SystemExit(f"FAIL  this test cannot evaluate ${{{{ {e} }}}}")
        at = scope
        for part in e.split("."):
            at = at.get(part, {}) if isinstance(at, dict) else {}
        return at if isinstance(at, str) else ""
    return re.sub(r"\$\{\{(.*?)\}\}", value, str(text))


def wanted(cond, scope, failed):
    """A step's `if:`, of ==, != and && over outputs and strings."""
    if failed:
        return False
    if cond is None:
        return True
    for clause in re.sub(r"^\$\{\{(.*)\}\}$", r"\1", str(cond).strip()).split("&&"):
        m = re.fullmatch(r"\s*([\w.-]+)\s*(==|!=)\s*'([^']*)'\s*", clause)
        if not m:
            raise SystemExit(f"FAIL  this test cannot evaluate if: {cond}")
        if (expand("${{ " + m[1] + " }}", scope) == m[3]) != (m[2] == "=="):
            return False
    return True


class Run:
    """One job's install steps on one runner."""

    def __init__(self, name, job, steps, storage, builds):
        self.root = ROOT / name
        self.home, self.bin, self.temp = (self.root / d for d in ("home", "bin", "temp"))
        for d in (self.home, self.bin, self.temp):
            d.mkdir(parents=True)
        for tool, body in (("curl", CURL), ("cargo", CARGO)):
            (self.bin / tool).write_text(f"#!{sys.executable} -I\n{body}")
            (self.bin / tool).chmod(0o755)
        (self.bin / "sleep").write_text("#!/bin/sh\n")
        (self.bin / "sleep").chmod(0o755)
        self.log, self.path = self.root / "log", self.root / "path"
        self.log.touch(), self.path.touch()
        self.env = {"PATH": f"{self.bin}:{os.environ['PATH']}", "HOME": str(self.home),
                    "LOG": str(self.log), "STORAGE": storage, "BUILDS": builds,
                    "RUNNER_TEMP": str(self.temp), "GITHUB_WORKSPACE": str(self.root),
                    "GITHUB_PATH": str(self.path)}
        self.action_ran, self.out, self.n = False, "", 0
        scope = {"env": {k: str(v) for k, v in (job.get("env") or {}).items()},
                 "runner": {"os": "Linux"}}
        self.ok = self.steps(steps, scope)
        self.did = self.log.read_text().splitlines()
        self.built = [l for l in self.did if l.startswith("cargo install")]
        said = [subprocess.run([p, "x"], capture_output=True, text=True).stdout.strip()
                for p in sorted((self.home / ".cargo/bin").glob("cargo-*"))]
        self.has = said[0] if len(said) == 1 else said

    def steps(self, steps, scope):
        scope, failed = {**scope, "steps": {}}, False
        for step in steps:
            if not wanted(step.get("if"), scope, failed):
                continue
            uses, outputs = step.get("uses", ""), {}
            if uses.startswith(ACTION):
                self.action_ran = True
                ok = self.env["STORAGE"] == "200"
            elif uses:
                ok, outputs = self.composite(OWN.match(uses)[1], step.get("with") or {}, scope)
            else:
                ok, outputs = self.shell(step, scope)
            scope["steps"][step.get("id", f"_{self.n}")] = {"outputs": outputs}
            failed = failed or not ok
        self.scope = scope
        return not failed

    def composite(self, path, given, scope):
        action = yaml.safe_load((REPO / path / "action.yml").read_text())
        inputs = {k: str((v or {}).get("default", "")) for k, v in (action.get("inputs") or {}).items()}
        inputs.update({k: expand(v, scope) for k, v in given.items()})
        inner = {"inputs": inputs, "runner": scope["runner"],
                 "github": {"action_path": str(REPO / path), "token": "test-token"}}
        ok = self.steps(action["runs"]["steps"], inner)
        return ok, {k: expand(v["value"], self.scope) for k, v in (action.get("outputs") or {}).items()}

    def shell(self, step, scope):
        self.n += 1
        text, output = self.root / f"step{self.n}.sh", self.root / f"output{self.n}"
        text.write_text(expand(step["run"], scope))
        output.touch()
        env = {**self.env, "GITHUB_OUTPUT": str(output),
               "GITHUB_ACTION_PATH": scope.get("github", {}).get("action_path", ""),
               **{k: expand(v, scope) for k, v in (step.get("env") or {}).items()}}
        p = subprocess.run(["bash", "--noprofile", "--norc", "-e", "-o", "pipefail", str(text)],
                           cwd=self.root, env=env, text=True,
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.out += p.stdout
        return p.returncode == 0, dict(l.split("=", 1) for l in output.read_text().splitlines())


failures = 0
def want(good, message):
    global failures
    print(f"{'ok   ' if good else 'FAIL '} {message}")
    failures += not good


found = 0
for file in sorted((REPO / ".github/workflows").glob("*.yml")):
    for name, job in (yaml.safe_load(file.read_text()).get("jobs") or {}).items():
        steps = job.get("steps") or []
        for step in [s for s in steps if s.get("uses", "").startswith(ACTION)]:
            found += 1
            env = {"env": {k: str(v) for k, v in (job.get("env") or {}).items()}}
            # `install-action@cargo-llvm-cov` names its tool in the ref.
            spec = expand((step.get("with") or {}).get("tool") or step["uses"].split("@")[1], env)
            tool, _, version = spec.partition("@")
            # The install is this step, and the steps of this repository's
            # own actions that are given the same tool.
            mine = [s for s in steps if s is step or (
                OWN.match(s.get("uses", "")) and
                expand((s.get("with") or {}).get("tool", ""), env) == spec)]
            where = f"{file.name} {name} ({spec})"
            def run(case, storage, builds="asked"):
                return Run(f"{file.stem}-{name}-{found}-{case}", job, mine, storage, builds)

            for storage, what in (("504", "answering 504"), ("000", "not answering")):
                r = run(f"down-{storage}", storage)
                want(r.ok and r.has == f"{tool} {version or '9.9.9'}",
                     f"{where}: the release storage {what}: the tool is installed")
                want(not r.action_ran,
                     f"{where}: the release storage {what}: the action, which would only retry, never starts")
                want("::warning::" in r.out and tool in r.out,
                     f"{where}: the release storage {what}: a warning says so")

            r = run("up", "200")
            want(r.ok and r.action_ran and r.built == [],
                 f"{where}: everything up: the action installs it, and nothing is built")
            r = run("missing", "404")
            want(r.action_ran and r.built == [],
                 f"{where}: a 404: left to the action, not taken for an outage")
            r = run("both-down", "504", "down")
            want(not r.ok and not r.action_ran and r.built != [],
                 f"{where}: crates.io down too: the job fails, having tried it")
            if version:
                r = run("wrong-version", "504", "0.0.1")
                want(not r.ok and r.built != [],
                     f"{where}: another version built: refused")

want(found >= 3, f"the workflows use {ACTION} in {found} jobs, at least the 3 there were")
sys.exit(1 if failures else 0)
PY
rc=$?
[ "$rc" -eq 0 ] && echo "ok    every job that installs a cargo tool survives an outage of the release storage"
exit "$rc"
