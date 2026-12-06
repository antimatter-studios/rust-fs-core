#!/usr/bin/env bash
# Check the job wiring and exercise compiler setup without running apt.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
python3 - "$repo/.github/workflows/ci.yml" <<'PY'
import sys
import yaml

with open(sys.argv[1], encoding="utf-8") as workflow:
    document = yaml.safe_load(workflow)
    jobs = document["jobs"]
    wrapper = document["env"]["CI_APT_WRAPPER"]

command = 'bash scripts/ci-ensure-packages.sh --via "$CI_APT_WRAPPER" build-essential'
errors = []
if wrapper != "sudo":
    errors.append(f"CI_APT_WRAPPER is {wrapper!r}, and the runners need sudo")
for name in ("fmt", "coverage", "msrv", "semver"):
    steps = jobs[name]["steps"]
    setup = [step for step in steps if "build-essential" in step.get("run", "")]
    if len(setup) != 1 or setup[0].get("run") != command:
        errors.append(f"{name} must use the guarded build-essential setup")
    elif setup[0].get("if") != "runner.os == 'Linux'" or setup[0].get("continue-on-error"):
        errors.append(f"{name} must require compiler setup on both kinds of Linux runner")

if errors:
    sys.exit("FAIL  " + "\nFAIL  ".join(errors))
print("PASS  all four Linux jobs use the package guard with the runner's prefix")
PY
