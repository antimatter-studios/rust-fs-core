#!/usr/bin/env bash
# transfer-floors.sh TIER -- check each transfer module's successful tests
# against the common and host-specific floors.
set -euo pipefail

if [ "$#" -ne 1 ]; then
    echo "usage: transfer-floors.sh TIER" >&2
    exit 2
fi
tier="$1"
host="$(uname -s)"
case "$host" in
    Linux) os=linux ;;
    Darwin) os=macos ;;
    MINGW* | MSYS*) os=windows ;;
    *)
        echo "transfer-floors.sh: no per-OS transfer floors for $host" >&2
        exit 1
        ;;
esac
root="$(cd "$(dirname "$0")/.." && pwd)"
log="$root/tmp/logs/$tier.log"
if [ ! -f "$log" ]; then
    echo "transfer-floors.sh: $log is missing -- the $tier tier did not run." >&2
    exit 1
fi

# The quiet transcript must show that every case in the combined binary
# passed. Then its own --list supplies the per-module split without adding
# hundreds of lines to the tier's transcript.
# The Linux CI runner uses complementary exact filters. Require both successful
# summaries and check that each side passed the number the other filtered out.
if ! read -r passed binary < <(awk -v split_main="${FS_CORE_SPLIT_MAIN:-0}" '
    { gsub(/\033\[[0-9;]*[a-zA-Z]/, ""); sub(/\r$/, ""); gsub(/\\/, "/") }
    /^[[:space:]]*Running / {
        main = $2 == "tests/main.rs"
        if (main) {
            binary = $0
            sub(/^[^(]*\(/, "", binary)
            sub(/\)$/, "", binary)
        }
        next
    }
    main && /^test result: / {
        summaries++
        if ($0 !~ /^test result: ok\. [0-9]+ passed; 0 failed; 0 ignored; 0 measured; [0-9]+ filtered out;/) bad = 1
        passed[summaries] = $4
        filtered[summaries] = $12
        main_binary = binary
    }
    END {
        if (bad) exit 1
        if (!split_main && summaries == 1 && filtered[1] == 0) print passed[1], main_binary
        if (split_main && summaries == 2 && passed[1] > 0 && passed[2] > 0 &&
            passed[1] == filtered[2] && passed[2] == filtered[1]) print passed[1] + passed[2], main_binary
    }
' "$log"); then
    echo "::error::$tier did not pass every test in tests/main.rs ($log)" >&2
    exit 1
fi

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
cd "$root"
case "$binary" in /* | [A-Za-z]:/*) ;; *) binary="./$binary" ;; esac
# An instrumented coverage harness can write a profile even for --list.
LLVM_PROFILE_FILE="$scratch/list.profraw" "$binary" --list > "$scratch/tests"
listed="$(awk '/: test\r?$/ { count++ } END { print count + 0 }' "$scratch/tests")"
if [ "$listed" -ne "$passed" ]; then
    echo "::error::$tier passed $passed tests in tests/main.rs, which lists $listed tests" >&2
    exit 1
fi

for file in transfer-test-floors.txt "transfer-$os-test-floors.txt"; do
    awk -v tier="$tier" -v floors=".github/$file" '
        { gsub(/\033\[[0-9;]*[a-zA-Z]/, ""); sub(/\r$/, "") }
        FILENAME == ARGV[1] {
            if ($1 != "" && $1 !~ /^#/) {
                if (NF != 2 || $2 !~ /^[0-9]+$/) {
                    printf "::error::%s contains an invalid floor: %s\n", floors, $0
                    invalid = 1
                }
                minimum[$1] = $2
            }
            next
        }
        /^transfer_[[:alnum:]_]+::[^ ]+: test$/ {
            split($1, name, "::")
            passed[name[1]]++
        }
        END {
            for (module in minimum) {
                checked++
                if (passed[module] < minimum[module]) {
                    printf "::error::%s executed %d tests, floor is %d (%s)\n",
                        module, passed[module], minimum[module], floors
                    invalid = 1
                }
            }
            if (!checked) {
                printf "::error::%s named no modules\n", floors
                invalid = 1
            }
            if (invalid) exit 1
            printf "%s: %d transfer module(s) met their floors (%s)\n", tier, checked, floors
        }
    ' "$root/.github/$file" "$scratch/tests"
done
