#!/usr/bin/env bash
# An artifact upload waits, for a bounded time, until the artifact service
# accepts a connection (#680).
#
# `actions/upload-artifact` retries HTTP 429 and 5xx, and gives up at once when
# the connection is refused, so a moment's outage failed a job whose tests had
# passed. The upload-artifact action waits first and then uploads once.
#
# This runs the action's own steps in order: the wait is the real program under
# node, against a local server, and a stub stands in for the upload. What it
# must hold:
#
#   - a service that refuses and then accepts within the bound is waited for;
#   - one that never accepts ends the wait at its bound, and the upload still
#     runs, so the upload is the only verdict;
#   - every refused attempt is printed with its time;
#   - any HTTP answer counts, because only reachability is asked;
#   - a missing file is an error by default, a caller's inputs reach the
#     upload, and nothing uses `continue-on-error`.
#
#   bash tests/scripts/test-upload-artifact.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
command -v python3 >/dev/null 2>&1 || { echo "FAIL  python3 is required" >&2; exit 1; }
python3 -c 'import yaml' 2>/dev/null || {
    echo "FAIL  the python3 yaml module is required (pip install pyyaml)" >&2
    exit 1
}
# The runner brings the node that JavaScript actions run under, and does not
# put it on PATH. Its externals hold several builds, some for another libc
# (an alpine one fails to execute on a glibc runner), so take one that runs.
node=""
found="$(command -v node || true)"
if [ -n "$found" ] && [ -x "$found" ] && "$found" --version >/dev/null 2>&1; then
    node="$found"
fi
if [ -z "$node" ] && [ -n "${RUNNER_WORKSPACE:-}" ]; then
    for n in "$RUNNER_WORKSPACE"/../../externals/node*/bin/node; do
        if [ -x "$n" ] && "$n" --version >/dev/null 2>&1; then
            node="$n"
            break
        fi
    done
fi
[ -n "$node" ] || { echo "FAIL  node is required: none on PATH or in the runner's externals runs" >&2; exit 1; }
echo "node $("$node" --version) at $node"
[ -f "$REPO/.github/actions/upload-artifact/action.yml" ] || {
    echo "FAIL  there is no .github/actions/upload-artifact: an upload does not wait for the artifact service" >&2
    exit 1
}

python3 - "$REPO" "$node" <<'PY'
import os, re, socket, subprocess, sys, threading, time
from pathlib import Path

import yaml

REPO, NODE = Path(sys.argv[1]), sys.argv[2]
ACTION = yaml.safe_load((REPO / ".github/actions/upload-artifact/action.yml").read_text())
OWN = re.compile(r"antimatter-studios/rust-fs-core/(\.github/actions/[\w-]+)@latest$")
UPLOAD = re.compile(r"actions/upload-artifact@([0-9a-f]{40})$")
REFUSED = re.compile(r"^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z) .*attempt (\d+)\b.*ECONNREFUSED", re.M)
fails = 0


def check(what, good, detail=""):
    global fails
    print(f"ok    {what}" if good else f"FAIL  {what}\n{detail}", flush=True)
    fails += not good


class Service:
    """A local artifact service. It refuses until `after` seconds have passed
    (None: for ever), then gives `answer`, or accepts and stays silent."""

    def __init__(self, after=0, answer=b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"):
        # Bound and not listening: a connection is refused, and nobody else gets the port.
        self.socket = socket.socket()
        self.socket.bind(("127.0.0.1", 0))
        self.url = f"http://127.0.0.1:{self.socket.getsockname()[1]}/"
        self.after, self.answer, self.held = after, answer, []
        if after is not None:
            threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        time.sleep(self.after)
        self.socket.listen()
        while True:
            peer, _ = self.socket.accept()
            if self.answer is None:
                self.held.append(peer)
                continue
            peer.recv(65536)
            peer.sendall(self.answer)
            peer.close()


def wait_action():
    for step in ACTION["runs"]["steps"]:
        own = OWN.match(step.get("uses", ""))
        if own:
            folder = REPO / own[1]
            return step, folder, yaml.safe_load((folder / "action.yml").read_text())
    sys.exit("FAIL  no step of the action runs one of this repository's own actions")


STEP, FOLDER, WAIT = wait_action()
(BOUND,) = WAIT["inputs"]


def wait(url, bound):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ACTIONS_", "INPUT_"))}
    env[f"INPUT_{BOUND.upper()}"] = str(bound)
    if url is not None:
        env["ACTIONS_RESULTS_URL"] = url
    start = time.monotonic()
    try:
        done = subprocess.run([NODE, str(FOLDER / WAIT["runs"]["main"])], env=env, timeout=30,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        status, out = done.returncode, done.stdout
    except subprocess.TimeoutExpired as late:
        status, out = "still running after 30 s", str(late.stdout)
    return status, out, time.monotonic() - start


def run(url, bound, reachable):
    """The action's steps as the runner takes them: what ran, and its result."""
    ran, result = [], "success"
    for step in ACTION["runs"]["steps"]:
        if result != "success" and step.get("if") != "always()":
            continue
        if step is STEP:
            status, out, took = wait(url, bound)
            ran.append("wait")
            good = status == 0
        else:
            ran.append("upload")
            good = reachable
        result = result if good else "failure"
    return ran, result, out, took


# --- An outage that ends within the bound. ------------------------------------
service = Service(after=1.5)
ran, result, out, took = run(service.url, 20, reachable=True)
check("a service that refuses and then accepts is waited for, and the upload runs",
      ran == ["wait", "upload"] and result == "success" and 1.4 <= took < 15, f"{ran} {result} {took:.1f} s\n{out}")
refused = REFUSED.findall(out)
check("each refused attempt is printed with its time, numbered from 1",
      refused and [int(n) for _, n in refused] == list(range(1, len(refused) + 1))
      and [t for t, _ in refused] == sorted({t for t, _ in refused}), out)

# --- An outage that outlasts the bound. ---------------------------------------
ran, result, out, took = run(Service(after=None).url, 2, reachable=False)
check("a service that never accepts ends the wait at its bound", 1.5 <= took < 8, f"{took:.1f} s\n{out}")
check("the upload still runs after it, and its failure is the job's",
      ran == ["wait", "upload"] and result == "failure", f"{ran} {result}\n{out}")
check("the wait itself is no verdict", wait(Service(after=None).url, 1)[0] == 0, out)
check("and it says that the service did not answer", "2 s" in out and len(REFUSED.findall(out)) >= 2, out)

status, out, took = wait(Service(answer=None).url, 2)
check("a service that accepts and never answers ends the wait at its bound too",
      status == 0 and 1.5 <= took < 8, f"{status} {took:.1f} s\n{out}")

# --- A service that answers. --------------------------------------------------
for line in (b"200 OK", b"404 Not Found", b"503 Service Unavailable"):
    status, out, took = wait(Service(answer=b"HTTP/1.1 " + line + b"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").url, 20)
    check(f"HTTP {line.decode()} is an answer, with no wait", status == 0 and took < 5 and not REFUSED.findall(out),
          f"{status} {took:.1f} s\n{out}")
service = Service()
status, out, _ = wait(service.url + "secret-path?token=hunter2", 20)
check("the address is printed without its path", status == 0 and service.url.rstrip("/") in out
      and "secret-path" not in out and "hunter2" not in out, out)

# --- What it cannot use is said, and never stops the upload. ------------------
status, out, took = wait(None, 20)
check("without an address it says so and does not wait",
      status == 0 and took < 5 and "ACTIONS_RESULTS_URL" in out, f"{status} {took:.1f} s\n{out}")
for bad in ("", "soon", "-1"):
    status, out, took = wait(Service().url, bad)
    check(f"a bound of '{bad}' is said and the default is used", status == 0 and "120" in out, f"{status}\n{out}")

# --- What the runner is told. -------------------------------------------------
check("the wait is a JavaScript action: a `run:` step is not given ACTIONS_RESULTS_URL",
      re.fullmatch(r"node\d+", WAIT["runs"]["using"]), WAIT["runs"])
uploads = [s for s in ACTION["runs"]["steps"] if UPLOAD.match(s.get("uses", ""))]
check("one step waits and then one uploads",
      [s is STEP for s in ACTION["runs"]["steps"]] == [True, False] and len(uploads) == 1, ACTION["runs"]["steps"])
workflow_uploads = {}
for path in sorted((REPO / ".github/workflows").glob("*.yml")):
    doc = yaml.safe_load(path.read_text()) or {}
    refs = []
    for job_name, job_doc in (doc.get("jobs") or {}).items():
        for step_doc in job_doc.get("steps") or []:
            use = step_doc.get("uses", "")
            if "upload-artifact" in use:
                refs.append((job_name, use, step_doc))
    if refs:
        workflow_uploads[path.name] = refs

CORE_UPLOAD = re.compile(r"antimatter-studios/rust-fs-core/\.github/actions/upload-artifact@[0-9a-f]{40}")
LOCAL_UPLOAD = "./.github/actions/upload-artifact"
every = [(name, job_name, use, step_doc)
         for name, refs in workflow_uploads.items()
         for job_name, use, step_doc in refs]
check("every workflow uploads through core's action, not actions/upload-artifact directly",
      every and all(use == LOCAL_UPLOAD or CORE_UPLOAD.fullmatch(use) for _, _, use, _ in every)
      and {"ci.yml", "fuzz.yml", "release.yml", "driver-job.yml", "release-cli.yml"} <= set(workflow_uploads),
      f"{workflow_uploads.keys()}")
for core_wf in ("ci.yml", "fuzz.yml", "release.yml"):
    refs = workflow_uploads.get(core_wf, [])
    check(f"{core_wf} calls this repository's local upload action",
          refs and all(use == LOCAL_UPLOAD for _, use, _ in refs), refs)
for shared_wf in ("driver-job.yml", "release-cli.yml"):
    refs = workflow_uploads.get(shared_wf, [])
    check(f"{shared_wf} calls the published upload action pinned to a full commit",
          refs and all(CORE_UPLOAD.fullmatch(use) for _, use, _ in refs), refs)
check("no workflow upload step uses continue-on-error",
      not any("continue-on-error" in step_doc for _, _, _, step_doc in every), every)
check("the upload runs whatever became of the wait", uploads and uploads[0].get("if") == "always()", uploads)
check("no step uses continue-on-error",
      not any("continue-on-error" in s for s in ACTION["runs"]["steps"]), ACTION["runs"]["steps"])

given = {"name", "path", "if-no-files-found", "retention-days", "compression-level", "overwrite", "include-hidden-files"}
check("every input of the upload is passed through",
      uploads and uploads[0]["with"] == {i: "${{ inputs.%s }}" % i for i in given} and given <= set(ACTION["inputs"]), uploads)
own_bound = set(ACTION["inputs"]) - given
check("the bound is the one input of its own, 120 seconds by default",
      len(own_bound) == 1 and str(ACTION["inputs"][min(own_bound)]["default"]) == "120"
      and STEP["with"] == {BOUND: "${{ inputs.%s }}" % min(own_bound)}, f"{own_bound} {STEP}")
check("a missing file is an error by default", ACTION["inputs"]["if-no-files-found"].get("default") == "error", ACTION["inputs"])
check("the upload's outputs are the action's",
      uploads and {k: v["value"] for k, v in ACTION.get("outputs", {}).items()}
      == {o: "${{ steps.%s.outputs.%s }}" % (uploads[0].get("id"), o) for o in ("artifact-id", "artifact-url", "artifact-digest")},
      ACTION.get("outputs"))

if fails:
    sys.exit(f"upload-artifact: {fails} case(s) failed")
print("upload-artifact: every case passed")
PY
