#!/usr/bin/env bash
# release-gate.sh -- a repository's release.yml attests the crate it publishes,
# and calls rust-fs-core's release-cli at the core tag the repository pins.
# Run it from the caller's root as `bash ../rust-fs-core/scripts/release-gate.sh`
# (or `scripts/core.sh release-gate`). This file is the only copy. It reads the
# CALLER's .github/workflows/release.yml and chores.yml ($FS_CORE_CALLER, else
# the git top level of the current directory).
#
# WHY A GATE. release.yml runs only on a version tag. A release that lost its
# attestation, or that packages its tools with another core than the one its
# crate is built against, publishes exactly as green as a correct one; the gap
# shows the first time someone verifies a download, or the next time the
# workflow is needed. Four repositories kept a Rust test for this, in four
# different versions, and five kept none (CI audit, 2026-12-04). This is the
# one check, run by every repository's lint.
#
# What must hold:
#
#   1. No write grant at the workflow level, and write grants only in the job
#      that publishes the crate and in the job that calls release-cli.
#   2. Exactly one job runs `cargo publish` (none when the workflow's top-level
#      env sets RELEASE_GATE_NO_CRATE to the reason the crate is not published). It holds `id-token: write` and
#      `attestations: write`, runs core's crate-is-on-crates-io.sh, and after
#      that attests `target/package/*.crate` with
#      actions/attest-build-provenance pinned to a full commit SHA.
#   3. (Not in rust-fs-core itself, which has no tools to package.) Exactly one
#      job calls antimatter-studios/rust-fs-core/.github/workflows/release-cli.yml
#      at a full commit SHA; its `core-ref` is chores.yml's FS_CORE_REF; and
#      that SHA is the commit the tag names in this core checkout. So release-cli,
#      the core it clones, and the core the crate is tested against are one.
#
# Overrides, from the environment:
#   RELEASE_GATE_WORKFLOW   the release workflow (.github/workflows/release.yml)
#   RELEASE_GATE_CHORES     the file holding FS_CORE_REF (chores.yml)
set -uo pipefail

RELEASE_GATE_API_VERSION=1
if [ "${1:-}" = "--version" ]; then
    printf 'rust-fs-core-release-gate %s\n' "$RELEASE_GATE_API_VERSION"
    exit 0
fi
[ $# -eq 0 ] || { echo "usage: release-gate.sh   (configured by RELEASE_GATE_* in the environment)" >&2; exit 2; }

CORE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
WORKFLOW="${RELEASE_GATE_WORKFLOW:-.github/workflows/release.yml}"
CHORES="${RELEASE_GATE_CHORES:-chores.yml}"

cd "$ROOT" || exit 1
command -v python3 >/dev/null || { echo "release-gate: python3 is required" >&2; exit 2; }
command -v git >/dev/null || { echo "release-gate: git is required" >&2; exit 2; }

python3 - "$WORKFLOW" "$CHORES" "$CORE" "$ROOT" <<'PY'
import os, re, subprocess, sys
wf, chores, core, root = sys.argv[1:]

try:
    import yaml
except ImportError:
    print(f"release-gate: PyYAML (the yaml module) is required by {sys.executable}.",
          file=sys.stderr)
    sys.exit(2)

if not os.path.exists(wf):
    print(f"release-gate: {wf} is missing", file=sys.stderr)
    sys.exit(1)

doc = yaml.safe_load(open(wf)) or {}
jobs = doc.get("jobs") or {}
is_core = os.path.realpath(root) == os.path.realpath(core)
fails = []

ATTEST = "actions/attest-build-provenance@"
RELEASE_CLI = "antimatter-studios/rust-fs-core/.github/workflows/release-cli.yml@"
CHECK = "scripts/crate-is-on-crates-io.sh"
CHECK_PATH = CHECK if is_core else "../rust-fs-core/" + CHECK
SUBJECT = "target/package/*.crate"
SHA = re.compile(r"^[0-9a-f]{40}$")

def write_grants(perms):
    if perms == "write-all":
        return ["write-all"]
    if isinstance(perms, dict):
        return sorted(k for k, v in perms.items() if v == "write")
    return []

def commands(step):
    run = step.get("run") if isinstance(step, dict) else None
    if not isinstance(run, str):
        return []
    return [l.strip() for l in run.splitlines() if l.strip() and not l.strip().startswith("#")]

def steps(job):
    s = job.get("steps") if isinstance(job, dict) else None
    return s if isinstance(s, list) else []

def uses(step):
    u = step.get("uses") if isinstance(step, dict) else None
    return u if isinstance(u, str) else ""

for g in write_grants(doc.get("permissions")):
    fails.append(f"the workflow-level permissions grant {g}: write to every job")

# A command that IS `cargo publish`, not an echo that mentions it, and not a
# dry run.
PUBLISH = re.compile(r"(^|&&|\|\||;)\s*cargo\s+publish\b(?!.*--dry-run)")
publish = [n for n, j in jobs.items()
           if any(PUBLISH.search(c) for s in steps(j) for c in commands(s))]
# A repository whose crate is not on crates.io says so, with its reason, in
# the workflow's top-level env, the way CI_GATE_NON_GATING is declared.
no_crate = str((doc.get("env") or {}).get("RELEASE_GATE_NO_CRATE", "")).strip()
cli = [n for n, j in jobs.items()
       if isinstance(j, dict) and str(j.get("uses", "")).startswith(RELEASE_CLI)]

for name, job in jobs.items():
    if not isinstance(job, dict) or name in publish or name in cli:
        continue
    for g in write_grants(job.get("permissions")):
        fails.append(f"job {name} publishes nothing and calls no release-cli, but holds {g}: write")

if no_crate and publish:
    fails.append(f"RELEASE_GATE_NO_CRATE says no crate is published ({no_crate}), "
                 f"but {publish} run `cargo publish`")
elif no_crate:
    pass
elif len(publish) != 1:
    fails.append(f"{len(publish)} jobs run `cargo publish`, not one: {publish}. A repository "
                 "that publishes no crate sets RELEASE_GATE_NO_CRATE to its reason in the "
                 "workflow's top-level env")
else:
    name = publish[0]
    job = jobs[name]
    grants = write_grants(job.get("permissions"))
    for need in ("id-token", "attestations"):
        if need not in grants and "write-all" not in grants:
            fails.append(f"job {name} publishes the crate without {need}: write, so it cannot attest it")
    ss = steps(job)
    check_at = [i for i, s in enumerate(ss) if any(CHECK_PATH in c for c in commands(s))]
    local = [i for i, s in enumerate(ss)
             if any(CHECK in c and CHECK_PATH not in c for c in commands(s))]
    attest_at = [i for i, s in enumerate(ss) if uses(s).startswith(ATTEST)]
    if local:
        fails.append(f"job {name} runs a local {CHECK}; run {CHECK_PATH}, the only copy")
    if not check_at:
        fails.append(f"job {name} never runs {CHECK_PATH}, so nothing holds the packaged crate "
                     "to the one crates.io serves")
    if len(attest_at) != 1:
        fails.append(f"job {name} has {len(attest_at)} {ATTEST}<sha> steps, not one")
    else:
        step = ss[attest_at[0]]
        pin = uses(step).split("@", 1)[1]
        if not SHA.match(pin):
            fails.append(f"job {name} uses {uses(step)}, which a moved tag can redirect; pin a full commit SHA")
        subject = (step.get("with") or {}).get("subject-path")
        if subject != SUBJECT:
            fails.append(f"job {name} attests {subject!r}, not {SUBJECT!r}")
        if check_at and min(check_at) > attest_at[0]:
            fails.append(f"job {name} attests the crate before {CHECK_PATH} has compared it with crates.io")

if not is_core:
    if len(cli) != 1:
        fails.append(f"{len(cli)} jobs call {RELEASE_CLI}<sha>, not one: {cli}")
    else:
        name = cli[0]
        pin = str(jobs[name]["uses"]).split("@", 1)[1].split()[0]
        core_ref = str((jobs[name].get("with") or {}).get("core-ref", ""))
        fs_core_ref = ""
        if os.path.exists(chores):
            m = re.search(r"^\s+FS_CORE_REF:\s*['\"]?([^'\"\s#]+)", open(chores).read(), re.M)
            fs_core_ref = m.group(1) if m else ""
        if not SHA.match(pin):
            fails.append(f"job {name} calls release-cli at {pin}, which a moved tag can redirect; pin a full commit SHA")
        if not fs_core_ref:
            fails.append(f"{chores} names no FS_CORE_REF to hold release-cli's core-ref to")
        elif core_ref != fs_core_ref:
            fails.append(f"job {name} passes core-ref {core_ref or '(none)'}, but {chores} pins "
                         f"FS_CORE_REF {fs_core_ref}: the tools would be built against another core than the crate")
        if core_ref and SHA.match(pin):
            got = subprocess.run(["git", "-C", core, "rev-parse", "--verify", "-q",
                                  f"refs/tags/{core_ref}^{{commit}}"],
                                 capture_output=True, text=True).stdout.strip()
            if not got:
                fails.append(f"tag {core_ref} is not in {core}; fetch its tags to check the release-cli pin")
            elif got != pin:
                fails.append(f"job {name} calls release-cli at {pin[:12]}, but {core_ref} is {got[:12]}: "
                             f"pin the workflow at the tag core-ref names")

if fails:
    print(f"release-gate: {wf} does not release the way the family does", file=sys.stderr)
    for f in fails:
        print(f"  - {f}", file=sys.stderr)
    sys.exit(1)

print(f"release-gate: {wf} attests its crate"
      + ("" if is_core else ", and calls release-cli at the core tag chores.yml pins"))
PY
