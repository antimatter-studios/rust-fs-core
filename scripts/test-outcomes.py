#!/usr/bin/env python3
"""Every test a cargo test log ran, by name, with its outcome.

    test-outcomes.py list LOG [OUT]      write `name<TAB>outcome`, sorted
    test-outcomes.py compare BASE NEW    list added, removed and changed tests

A count says how many tests passed, not which. Two runs with the same count
can still differ: one test lost and another gained, or a pass that became an
ignore. This list names every one, so two runs can be compared test by test.

A name is the test's target as cargo's `Running` line gives it, without the
build hash, then `::`, then libtest's test name:

    tests/kernel_readback.rs::reads_back             ok
    unittests src/lib.rs::tests::reads_a_leaf            ok
    Doc-tests crate::src/lib.rs - open (line 12)      ok

The target is part of the name because two test files may hold tests of the
same name. The outcome is libtest's word: `ok`, `FAILED` or `ignored`.

A target run with libtest's `--quiet` prints a dot per test and names only
the tests that failed. Such a target is one row, named by the target alone,
whose outcome is its `test result:` counts, plus a `FAILED` row for each
test it names as failed:

    tests/cache.rs                            8 passed; 0 failed; 0 ignored

Cargo headers and libtest blocks are paired in order, even if stderr headers
arrive inside the preceding stdout block. The ZFS guest marker introduces a
second tests/main.rs block for the tests filtered out of the host run.
For interleaved --nocapture output, names come from test lines and failures
from the final failures list; the result counts must agree with the named
outcomes.

`list` fails, writing nothing, when the log does not account for itself: a
target whose `running N tests` disagrees with the outcomes found under it
(or, when quiet, with its `test result:` counts), a test that has two
outcomes, or a log with no tests at all. A list that quietly missed a line
would hide exactly the change it exists to show.

`compare` exits 0 only when both lists hold the same names with the same
outcomes, and prints each difference otherwise.
"""
import re
import sys

ANSI = re.compile(r"\x1b\[[0-9;]*m")
RUNNING = re.compile(r"^\s+Running (.+?)(?: \([^()]*\))?$")
DOCTESTS = re.compile(r"^\s+(Doc-tests \S+)$")
ZFS_GUEST = re.compile(r"^Starting the \S+ RAM ZFS guest for:$")
COUNT = re.compile(r"^running (\d+) tests?$")
OUTCOME = re.compile(r"^test (.+) \.\.\. (ok|FAILED|ignored)(?:, .*)?$")
RESULT = re.compile(r"^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;")
FAILURE = re.compile(r"^---- (.+) stdout ----$")
NAME = re.compile(r"test (\S+(?: - .+?)?) \.\.\. (.*)$")
FAILED_NAME = re.compile(r"^    (\S.*)$")


def parse(path):
    outcomes = {}
    targets = []
    blocks = []
    with open(path, encoding="utf-8", errors="replace") as log:
        for raw in log:
            line = ANSI.sub("", raw.rstrip("\r\n"))
            m = RUNNING.match(line) or DOCTESTS.match(line)
            if m:
                target = m.group(1)
                if target in targets:
                    raise SystemExit(f"test-outcomes: {path}: target ran twice: {target}")
                targets.append(target)
                continue
            if ZFS_GUEST.match(line):
                # The guest runs the same test binary directly, outside Cargo.
                if (len(targets) != len(blocks) or not targets
                        or targets[-1] != "tests/main.rs" or blocks[-1]["result"] is None
                        or targets.count("tests/main.rs") != 1):
                    raise SystemExit(f"test-outcomes: {path}: ZFS guest marker without a completed host pass")
                targets.append("tests/main.rs")
                continue
            m = COUNT.match(line)
            if m:
                blocks.append({"expected": int(m.group(1)), "tests": [], "result": None,
                               "failures": set(), "captured": set(), "in_failures": False})
                continue
            if not blocks:
                if OUTCOME.match(line):
                    raise SystemExit(f"test-outcomes: {path}: a test outcome before any test block: {line}")
                continue
            block = blocks[-1]
            m = RESULT.match(line)
            if m:
                block["result"] = tuple(int(n) for n in m.groups())
                block["in_failures"] = False
                continue
            m = FAILURE.match(line)
            if m:
                block["captured"].add(m.group(1))
            if line == "failures:":
                block["in_failures"] = True
                block["failures"] = set()
                continue
            if block["in_failures"]:
                m = FAILED_NAME.match(line)
                if m:
                    block["failures"].add(m.group(1))
                continue
            if block["result"] is not None:
                continue
            m = OUTCOME.match(line)
            if m:
                block["tests"].append((m.group(1), m.group(2), True))
                continue
            m = NAME.search(line)
            if m:
                block["tests"].append((m.group(1), "ignored" if m.group(2).startswith("ignored") else "ok", False))
    if len(targets) != len(blocks):
        raise SystemExit(f"test-outcomes: {path}: {len(targets)} targets but {len(blocks)} test blocks")
    for target, block in zip(targets, blocks):
        want = block["expected"]
        tests = block["tests"]
        result = block["result"]
        if len(tests) == want:
            noisy = any(not complete for _, _, complete in tests)
            bare = {name.split(" - should panic")[0] for name, _, _ in tests}
            if noisy and (result is None or block["failures"] - bare):
                raise SystemExit(f"test-outcomes: {path}: {target} has missing result or unknown failures")
            counts = [0, 0, 0]
            for test, outcome, _ in tests:
                if noisy and test.split(" - should panic")[0] in block["failures"]:
                    outcome = "FAILED"
                name = f"{target}::{test}"
                if name in outcomes:
                    raise SystemExit(f"test-outcomes: {path}: two outcomes for {name}")
                outcomes[name] = outcome
                counts[{"ok": 0, "FAILED": 1, "ignored": 2}[outcome]] += 1
            if noisy and tuple(counts) != result:
                raise SystemExit(f"test-outcomes: {path}: {target} result counts disagree with named outcomes")
            continue
        if tests or result is None:
            raise SystemExit(
                f"test-outcomes: {path}: {target} ran {want} tests but {len(tests)} outcomes were found")
        passed, nfailed, ignored = result
        failed = block["captured"]
        if passed + nfailed + ignored != want or len(failed) != nfailed:
            raise SystemExit(
                f"test-outcomes: {path}: {target} ran {want} tests but its result counts "
                f"{passed} passed, {nfailed} failed ({len(failed)} named), {ignored} ignored")
        if target in outcomes:
            raise SystemExit(f"test-outcomes: {path}: two outcomes for {target}")
        outcomes[target] = f"{passed} passed; {nfailed} failed; {ignored} ignored"
        for test in failed:
            name = f"{target}::{test}"
            if name in outcomes:
                raise SystemExit(f"test-outcomes: {path}: two outcomes for {name}")
            outcomes[name] = "FAILED"
    if not outcomes:
        raise SystemExit(f"test-outcomes: {path}: no test outcomes found")
    return outcomes


def read_list(path):
    rows = {}
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            name, sep, outcome = line.rstrip("\n").rpartition("\t")
            if not sep or not name:
                raise SystemExit(f"test-outcomes: {path}:{n}: not `name<TAB>outcome`")
            rows[name] = outcome
    return rows


def main(argv):
    if len(argv) in (2, 3) and argv[0] == "list":
        outcomes = parse(argv[1])
        text = "".join(f"{name}\t{outcomes[name]}\n" for name in sorted(outcomes))
        if len(argv) == 3:
            with open(argv[2], "w", encoding="utf-8") as out:
                out.write(text)
        else:
            sys.stdout.write(text)
        return 0
    if len(argv) == 3 and argv[0] == "compare":
        base, new = read_list(argv[1]), read_list(argv[2])
        added = sorted(set(new) - set(base))
        removed = sorted(set(base) - set(new))
        changed = sorted(n for n in set(base) & set(new) if base[n] != new[n])
        for name in added:
            print(f"added\t{name}\t{new[name]}")
        for name in removed:
            print(f"removed\t{name}\t{base[name]}")
        for name in changed:
            print(f"changed\t{name}\t{base[name]} -> {new[name]}")
        print(f"test-outcomes: {len(base)} before, {len(new)} after: "
              f"{len(added)} added, {len(removed)} removed, {len(changed)} changed")
        return 1 if added or removed or changed else 0
    print(__doc__.split("\n\n")[1], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
