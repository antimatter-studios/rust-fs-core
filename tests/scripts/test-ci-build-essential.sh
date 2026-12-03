#!/usr/bin/env bash
# Check the job wiring and exercise compiler setup without running apt.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
python3 - "$repo/.github/workflows/ci.yml" <<'PY'
import sys
import yaml

with open(sys.argv[1], encoding="utf-8") as workflow:
    jobs = yaml.safe_load(workflow)["jobs"]

command = "bash scripts/ensure-build-essential.sh"
errors = []
for name in ("test-linux", "fmt", "coverage", "msrv", "semver"):
    steps = jobs[name]["steps"]
    setup = [step for step in steps if "build-essential" in step.get("run", "")]
    if len(setup) != 1 or setup[0].get("run") != command:
        errors.append(f"{name} must use the guarded build-essential setup")
    elif setup[0].get("if") != "runner.os == 'Linux'" or setup[0].get("continue-on-error"):
        errors.append(f"{name} must require compiler setup on both kinds of Linux runner")

if errors:
    sys.exit("FAIL  " + "\nFAIL  ".join(errors))
print("PASS  all five Linux jobs use the package guard on hosted and self-hosted runners")
PY

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

cat > "$scratch/dpkg-query" <<'MOCK'
#!/usr/bin/env bash
if [[ "$*" != '-W -f=${db:Status-Eflag} ${db:Status-Status} build-essential' ]]; then
    echo "unexpected dpkg-query arguments: $*" >&2
    exit 2
fi
if [[ "$PACKAGE_STATUS" == absent ]]; then
    exit 1
fi
printf '%s' "$PACKAGE_STATUS"
MOCK

cat > "$scratch/sudo" <<'MOCK'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$APT_CALLS"
case "$*" in
    'apt-get -o APT::Update::Error-Mode=any update') exit "${UPDATE_STATUS}" ;;
    'apt-get install -y build-essential') exit "${INSTALL_STATUS}" ;;
    *) echo "unexpected sudo arguments: $*" >&2; exit 99 ;;
esac
MOCK
chmod +x "$scratch/dpkg-query" "$scratch/sudo"

refresh='apt-get -o APT::Update::Error-Mode=any update'
install='apt-get install -y build-essential'
both="$refresh"$'\n'"$install"

check() {
    local scenario="$1" package="$2" update="$3" installation="$4" expected="$5" calls="$6"
    local status=0
    : > "$scratch/calls"
    PATH="$scratch:$PATH" PACKAGE_STATUS="$package" UPDATE_STATUS="$update" \
        INSTALL_STATUS="$installation" APT_CALLS="$scratch/calls" \
        bash "$repo/scripts/ensure-build-essential.sh" || status=$?
    if [[ "$status" != "$expected" || $(cat "$scratch/calls") != "$calls" ]]; then
        printf 'FAIL  %s: exit %s (expected %s), apt calls:\n' "$scenario" "$status" "$expected" >&2
        cat "$scratch/calls" >&2
        exit 1
    fi
    echo "PASS  $scenario"
}

check "installed package bypasses apt" "ok installed" 0 0 0 ""
check "missing package refreshes and installs" absent 0 0 0 "$both"
check "unconfigured package refreshes and installs" "ok unpacked" 0 0 0 "$both"
check "failed refresh stops setup" absent 100 0 100 "$refresh"
check "failed installation stops setup" absent 0 100 100 "$both"
