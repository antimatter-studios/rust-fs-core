#!/usr/bin/env bash
# Every guest setup and its later test and teardown steps use the same engine.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

python3 - <<'PYTEST'
from pathlib import Path

import yaml


def read(path):
    return yaml.safe_load(path.read_text())


workflows = Path(".github/workflows")
assert not (workflows / "box-cache.yml").exists(), "the old box cache workflow is retired"
for filename, guest_jobs in {
    "ci.yml": ("coverage",),
    "release.yml": ("test",),
    "driver-job.yml": ("fixtures", "test", "guest-smoke"),
}.items():
    workflow = read(workflows / filename)
    for name in guest_jobs:
        job = workflow["jobs"][name]
        engine = job.get("env", {}).get("FLTH_ENGINE", workflow.get("env", {}).get("FLTH_ENGINE"))
        assert engine == "qemu", f"{filename}/{name}: expected FLTH_ENGINE=qemu, found {engine!r}"

steps = read(Path(".github/actions/zfs-guest/action.yml"))["runs"]["steps"]
setup, = [step for step in steps if ".zfs-harness/scripts/ci-setup-linux.sh" in step.get("run", "")]
assert setup.get("env", {}).get("FLTH_ENGINE") == "qemu", "ZFS host setup must use QEMU"
assert 'FLTH_ENGINE=%s' in setup["run"] and '>> "$GITHUB_ENV"' in setup["run"], (
    "the ZFS action must export its engine for subsequent guest commands"
)
print("ok the ZFS and driver guest jobs use QEMU")
PYTEST
