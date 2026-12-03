#!/usr/bin/env bash
# The cache fingerprints with bare rustc, which must also use the MSRV.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
python3 - "$repo/.github/workflows/ci.yml" <<'PY'
import sys
import yaml

with open(sys.argv[1], encoding="utf-8") as workflow:
    msrv = yaml.safe_load(workflow)["jobs"]["msrv"]

version = "1.89.0"
if msrv.get("env", {}).get("RUSTUP_TOOLCHAIN") != version:
    sys.exit(f"FAIL  the MSRV job must select Rust {version} for bare rustc")

steps = msrv["steps"]
setups = [
    step for step in steps
    if step.get("uses", "").startswith("dtolnay/rust-toolchain@")
]
if len(setups) != 1 or setups[0]["with"]["toolchain"] != version:
    sys.exit(f"FAIL  the MSRV job must install only Rust {version}")

for step in steps:
    if "RUSTUP_TOOLCHAIN" in step.get("env", {}):
        sys.exit("FAIL  a step overrides the MSRV job's RUSTUP_TOOLCHAIN")

if not any(step.get("run") == f"cargo +{version} check --locked --all-features"
           for step in steps):
    sys.exit(f"FAIL  the MSRV job must check all features with locked Rust {version}")

print(f"PASS  MSRV setup, cache and all-features check use Rust {version}")
PY
