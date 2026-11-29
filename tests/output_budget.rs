//! Behavior contract for the canonical `scripts/output-budget.sh`.

use std::path::PathBuf;
use std::process::{Command, Output};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn bash() -> PathBuf {
    if cfg!(windows) {
        let git_bash = PathBuf::from(r"C:\Program Files\Git\bin\bash.exe");
        if git_bash.is_file() {
            return git_bash;
        }
    }
    PathBuf::from("bash")
}

fn log_path(name: &str) -> String {
    let directory = repo().join("tmp").join("output-budget-test");
    std::fs::create_dir_all(&directory).expect("create output-budget scratch directory");
    let _ = std::fs::remove_file(directory.join(name));
    format!("tmp/output-budget-test/{name}")
}

fn run(arguments: &[&str], verbose: bool) -> Output {
    run_with_environment(arguments, verbose, &[])
}

fn run_with_environment(arguments: &[&str], verbose: bool, environment: &[(&str, &str)]) -> Output {
    let mut command = Command::new(bash());
    command
        .current_dir(repo())
        .arg("scripts/output-budget.sh")
        .args(arguments);
    if verbose {
        command.env("OUTPUT_BUDGET_VERBOSE", "1");
    }
    for (name, value) in environment {
        command.env(name, value);
    }
    command.output().unwrap_or_else(|error| {
        panic!(
            "could not run the output-budget wrapper through {}: {error}",
            bash().display()
        )
    })
}

fn printed(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr)
}

#[test]
fn the_canonical_script_exposes_a_stable_api_version() {
    let output = run(&["--version"], false);
    assert!(output.status.success(), "{}", printed(&output));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "rust-fs-core-output-budget 1"
    );
}

#[test]
fn a_pass_is_quiet_but_kept_and_names_its_log() {
    let log = log_path("quiet.log");
    let output = run(
        &[
            "--log",
            &log,
            "--max-lines",
            "5",
            "--label",
            "quiet",
            "--",
            "echo",
            "hello",
        ],
        false,
    );
    let terminal = printed(&output);

    assert!(output.status.success(), "{terminal}");
    assert!(
        !terminal.contains("hello"),
        "passing output leaked: {terminal}"
    );
    assert!(terminal.contains("quiet: ok") && terminal.contains(&log));
    assert_eq!(
        std::fs::read_to_string(repo().join(log)).unwrap().trim(),
        "hello"
    );
}

#[test]
fn a_loud_pass_warns_and_succeeds() {
    let log = log_path("loud.log");
    let output = run(
        &[
            "--log",
            &log,
            "--max-lines",
            "2",
            "--label",
            "loud",
            "--",
            "sh",
            "-c",
            "printf 'one\\ntwo\\nthree\\n'",
        ],
        false,
    );

    assert!(output.status.success(), "{}", printed(&output));
    assert!(printed(&output).contains("3 lines (budget 2)"));
}

#[test]
fn a_loud_pass_shows_the_requested_tail() {
    let log = log_path("loud-tail.log");
    let output = run(
        &[
            "--log",
            &log,
            "--max-lines",
            "1",
            "--tail",
            "1",
            "--",
            "sh",
            "-c",
            "printf 'first\\nlast\\n'",
        ],
        false,
    );
    let terminal = printed(&output);
    assert!(output.status.success(), "{terminal}");
    assert!(
        terminal.contains("output-budget: WARNING over budget"),
        "{terminal}"
    );
    assert!(terminal.contains("last"), "{terminal}");
}

#[test]
fn a_byte_budget_warns_and_succeeds() {
    let log = log_path("bytes.log");
    let output = run(
        &["--log", &log, "--max-bytes", "4", "--", "echo", "12345678"],
        false,
    );
    assert!(output.status.success(), "{}", printed(&output));
}

/// AN OVER-BUDGET VERDICT SAYS WHERE THE RULE IS.
///
/// The two older copies of this script -- `fs-linux-test-harness`'s and
/// the fork `rust-img-qcow2` carried -- ended this verdict with "see the
/// output section of the consumer test contract". Core's copy dropped
/// the pointer when it became the canonical one, and with it the only
/// part of the message that answers the question the message provokes:
/// a run printed too much, and "raise the measured budget deliberately"
/// does not say what a deliberate raise has to carry. rust-fs-core#153.
#[test]
fn a_loud_pass_names_the_contract_it_breached() {
    let log = log_path("loud-pointer.log");
    let output = run(
        &[
            "--log",
            &log,
            "--max-lines",
            "1",
            "--label",
            "loud-pointer",
            "--",
            "sh",
            "-c",
            "printf 'one\\ntwo\\n'",
        ],
        false,
    );
    let terminal = printed(&output);

    assert!(output.status.success(), "{terminal}");
    assert!(terminal.contains("output-budget: WARNING over budget"));
    assert!(
        terminal.contains("docs/output-budget.md"),
        "the over-budget verdict did not say where the contract is: {terminal}"
    );
}

/// A VERDICT THAT CANNOT BE PRINTED IS NOT A FAILING TIER.
///
/// This script's exit status is a claim about the command it wrapped.
/// The final `printf` is the last statement, so without an explicit
/// `exit 0` its status becomes the script's: a caller that closed stdout,
/// or filled the device stdout pointed at, turns a green, in-budget run
/// into a failure with nothing in the log to explain it. Measured on the
/// copy before the fix:
///
/// ```text
/// $ bash -c 'bash scripts/output-budget.sh --log … --label demo -- echo hi >&-'
/// scripts/output-budget.sh: line 119: printf: write error: Bad file descriptor
/// exit=1
/// ```
///
/// The write error still reaches stderr afterwards -- it is real and is
/// not hidden. What changes is that it stops being reported as the
/// wrapped command's failure.
#[test]
fn a_verdict_that_cannot_be_written_is_not_a_failing_tier() {
    let log = log_path("closed-stdout.log");
    let output = Command::new(bash())
        .current_dir(repo())
        .arg("-c")
        .arg(format!(
            "bash scripts/output-budget.sh --log {log} --label closed -- echo hi >&-"
        ))
        .output()
        .unwrap_or_else(|error| panic!("could not run the wrapper with stdout closed: {error}"));

    assert_eq!(
        output.status.code(),
        Some(0),
        "an in-budget pass reported the verdict's own write error as the tier's status: {}",
        printed(&output)
    );
    assert_eq!(
        std::fs::read_to_string(repo().join(&log))
            .expect("the log is still written when the verdict is not")
            .trim(),
        "hi"
    );
}

#[test]
fn a_failure_keeps_the_commands_status_and_prints_its_tail_when_asked() {
    let log = log_path("failure.log");
    let output = run(
        &[
            "--log",
            &log,
            "--max-lines",
            "1",
            "--tail",
            "2",
            "--label",
            "failure",
            "--",
            "sh",
            "-c",
            "echo the-reason; exit 7",
        ],
        false,
    );

    assert_eq!(output.status.code(), Some(7), "{}", printed(&output));
    assert!(printed(&output).contains("the-reason"));
}

#[test]
fn a_failure_is_quiet_by_default_and_says_where_the_log_is() {
    let log = log_path("quiet-failure.log");
    let output = run(
        &[
            "--log",
            &log,
            "--label",
            "quiet-failure",
            "--",
            "sh",
            "-c",
            "echo the-reason; exit 7",
        ],
        false,
    );
    let terminal = printed(&output);

    assert_eq!(output.status.code(), Some(7), "{terminal}");
    assert!(
        !terminal.contains("the-reason"),
        "a failing run read its log aloud: {terminal}"
    );
    assert!(
        terminal.contains("quiet-failure: FAILED (exit 7)"),
        "the verdict did not name the status: {terminal}"
    );
    assert!(
        terminal.contains("1 lines") && terminal.contains(&log),
        "the verdict did not name the log and its size: {terminal}"
    );
}

#[test]
fn the_tail_can_be_restored_from_the_environment() {
    let log = log_path("env-tail.log");
    let output = run_with_environment(
        &[
            "--log",
            &log,
            "--label",
            "env-tail",
            "--",
            "sh",
            "-c",
            "echo the-reason; exit 7",
        ],
        false,
        &[("OUTPUT_BUDGET_FAIL_TAIL", "2")],
    );
    let terminal = printed(&output);

    assert_eq!(output.status.code(), Some(7), "{terminal}");
    assert!(
        terminal.contains("the-reason"),
        "OUTPUT_BUDGET_FAIL_TAIL did not restore the tail: {terminal}"
    );
}

#[test]
fn a_verbose_failure_does_not_repeat_the_run_it_already_streamed() {
    let log = log_path("verbose-tail.log");
    let output = run_with_environment(
        &[
            "--log",
            &log,
            "--tail",
            "40",
            "--label",
            "verbose-tail",
            "--",
            "sh",
            "-c",
            "echo the-reason; exit 7",
        ],
        true,
        &[],
    );
    let terminal = printed(&output);

    assert_eq!(output.status.code(), Some(7), "{terminal}");
    assert_eq!(
        terminal.matches("the-reason").count(),
        1,
        "the streamed run was read back a second time: {terminal}"
    );
}

#[test]
fn the_superseded_harness_variables_are_reported_rather_than_ignored() {
    let log = log_path("legacy-name.log");
    let output = run_with_environment(
        &["--log", &log, "--label", "legacy", "--", "echo", "hello"],
        false,
        &[("FLTH_VERBOSE", "1")],
    );
    let terminal = printed(&output);

    assert!(output.status.success(), "{terminal}");
    assert!(
        !terminal.contains("hello"),
        "the superseded name was honoured instead of reported: {terminal}"
    );
    assert!(
        terminal.contains("FLTH_VERBOSE") && terminal.contains("OUTPUT_BUDGET_VERBOSE"),
        "a superseded variable was ignored in silence: {terminal}"
    );
}

#[test]
fn verbose_streams_without_lifting_the_budget() {
    let log = log_path("verbose.log");
    let output = run(
        &[
            "--log",
            &log,
            "--max-lines",
            "1",
            "--",
            "sh",
            "-c",
            "printf 'one\\ntwo\\n'",
        ],
        true,
    );

    assert!(output.status.success(), "{}", printed(&output));
    assert!(String::from_utf8_lossy(&output.stdout).contains("one"));
}

#[test]
fn verbose_still_returns_a_failing_commands_status() {
    let log = log_path("verbose-failure.log");
    let output = run(&["--log", &log, "--", "sh", "-c", "echo no; exit 9"], true);
    assert_eq!(output.status.code(), Some(9), "{}", printed(&output));
}

#[test]
fn the_floor_counts_all_test_binaries_and_rejects_a_short_run() {
    let directory = repo().join("tmp").join("logs");
    std::fs::create_dir_all(&directory).unwrap();
    let log = directory.join("floor-contract.log");
    std::fs::write(
        &log,
        "test result: ok. 3 passed; 0 failed\n\
         test result: ok. 4 passed; 0 failed\n",
    )
    .unwrap();

    let pass = Command::new(bash())
        .current_dir(repo())
        .args(["scripts/test-floor.sh", "floor-contract", "7"])
        .output()
        .unwrap();
    assert!(pass.status.success(), "{}", printed(&pass));

    let fail = Command::new(bash())
        .current_dir(repo())
        .args(["scripts/test-floor.sh", "floor-contract", "8"])
        .output()
        .unwrap();
    assert_eq!(fail.status.code(), Some(1), "{}", printed(&fail));
}

/// A log with no `test result:` line at all -- a build that produced no test
/// binary -- is the case the floor exists for, and it must say so. grep
/// finding nothing exits 1, and under `set -euo pipefail` that used to end the
/// script at its count: still status 1, but with no verdict and no
/// `::error::` annotation naming the tier (#185).
#[test]
fn the_floor_names_a_tier_that_ran_zero_tests() {
    let directory = repo().join("tmp").join("logs");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("floor-empty.log"),
        "compiled; no test binary\n",
    )
    .unwrap();

    let output = Command::new(bash())
        .current_dir(repo())
        .args(["scripts/test-floor.sh", "floor-empty", "1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", printed(&output));
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("only 0 tests executed in the floor-empty tier, floor is 1"),
        "the floor failed without naming the tier: {}",
        printed(&output)
    );
}

#[test]
fn local_tasks_and_automation_use_budgeted_tiers_and_keep_the_logs() {
    let chores = std::fs::read_to_string(repo().join("chores.yml")).unwrap();
    let ci = std::fs::read_to_string(repo().join(".github/workflows/ci.yml")).unwrap();
    let release = std::fs::read_to_string(repo().join(".github/workflows/release.yml")).unwrap();

    for expected in [
        "scripts/tier.sh \"test (debug)\" debug 700 35000 -- cargo test --locked --all-targets",
        "scripts/tier.sh \"test (release)\" release 1000 60000 -- cargo test --locked --release --all-targets",
        "scripts/tier.sh coverage coverage 1200 70000 -- cargo llvm-cov",
    ] {
        assert!(
            chores.contains(expected) || ci.contains(expected) || release.contains(expected),
            "the configured tier is missing: {expected}"
        );
    }
    assert!(ci.matches("actions/upload-artifact@v4").count() >= 2);
    assert!(release.contains("actions/upload-artifact@v4"));
}

#[test]
fn every_debug_tier_is_budgeted_at_what_the_quiet_tier_prints() {
    // The quiet debug tier prints 353 lines / 13,971 bytes, and a budget of
    // 1200 / 80,000 let it gain several hundred lines unnoticed. The owner
    // approved 700 / 35,000 on 2026-11-28 (#520).
    let expected = "scripts/tier.sh \"test (debug)\" debug 700 35000 -- ";
    let mut wrong = Vec::new();
    for name in [
        "chores.yml",
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
    ] {
        let text = std::fs::read_to_string(repo().join(name)).unwrap();
        let runs: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .filter(|line| line.contains("scripts/tier.sh \"test (debug)\" debug "))
            .collect();
        assert!(!runs.is_empty(), "{name} runs no debug tier");
        for run in runs {
            if !run.contains(expected) {
                wrong.push(format!("{name}: {}", run.trim()));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "these debug tiers are not budgeted as `{expected}`:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn the_debug_tier_prints_progress_not_one_line_per_test() {
    // The debug tier printed 1187 lines against a 1200-line budget (run
    // 45857521244): 843 of them were libtest's one line per test (#518).
    // --quiet goes after cargo's `--`: before it, cargo drops the `Running`
    // lines that the per-target floors read.
    let expected = "-- cargo test --locked --all-targets --features cli,layers -- --quiet";
    let mut listing = Vec::new();
    for name in [
        "chores.yml",
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
    ] {
        let text = std::fs::read_to_string(repo().join(name)).unwrap();
        let runs: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .filter(|line| line.contains("scripts/tier.sh \"test (debug)\" debug "))
            .collect();
        assert!(!runs.is_empty(), "{name} runs no debug tier");
        for run in runs {
            // chores.yml quotes the whole command.
            if !run.trim_end().trim_end_matches('\'').ends_with(expected) {
                listing.push(format!("{name}: {}", run.trim()));
            }
        }
    }
    assert!(
        listing.is_empty(),
        "these debug tiers list every test instead of ending `{expected}`:\n{}",
        listing.join("\n")
    );
}

#[test]
fn the_release_tier_prints_progress_not_one_line_per_test() {
    // v0.3.16's release run printed 1014 lines against a 1000-line budget
    // (run 39203088290): 657 of them were libtest's one `... ok` line per
    // test, so the transcript grew with every test added. libtest's --quiet
    // prints a dot per test but keeps the `Running` and `test result:` lines
    // that test-floor.sh counts.
    let chores = std::fs::read_to_string(repo().join("chores.yml")).unwrap();
    let release = std::fs::read_to_string(repo().join(".github/workflows/release.yml")).unwrap();
    let expected = "scripts/tier.sh \"test (release)\" release 1000 60000 -- cargo test --locked --profile test-opt --all-targets --features cli,layers -- --quiet";
    assert!(
        chores.contains(expected),
        "chores.yml's release tier lists every test: {expected}"
    );
    let release_expected = "scripts/tier.sh \"test (release)\" release 1000 60000 -- cargo test --locked --release --all-targets --features cli,layers -- --quiet";
    assert!(
        release.contains(release_expected),
        "release.yml's release tier lists every test: {release_expected}"
    );
}

#[test]
fn the_profile_the_tests_build_in_has_no_debug_info() {
    // `test` and `test-opt` inherit `dev`, so `dev` decides (#534). Neither
    // may turn debug info back on for itself.
    let cargo = std::fs::read_to_string(repo().join("Cargo.toml")).unwrap();
    let section = |name: &str| {
        cargo
            .split(&format!("[profile.{name}]"))
            .nth(1)
            .map(|rest| {
                rest.split('\n')
                    .take_while(|line| !line.starts_with('['))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
    };
    let dev = section("dev").expect("Cargo.toml has a [profile.dev]");
    assert!(
        dev.lines().any(|line| line.trim() == "debug = false"),
        "[profile.dev] does not say `debug = false`:\n{dev}"
    );
    for name in ["test", "test-opt"] {
        if let Some(profile) = section(name) {
            assert!(
                !profile
                    .lines()
                    .any(|line| line.split('=').next().map(str::trim) == Some("debug")),
                "[profile.{name}] sets its own debug info:\n{profile}"
            );
        }
    }
}

#[test]
fn optimized_test_profile_keeps_test_codegen_defaults_and_release_profile_intact() {
    let cargo = std::fs::read_to_string(repo().join("Cargo.toml")).unwrap();
    let profile = cargo
        .split("[profile.test-opt]")
        .nth(1)
        .map(|rest| {
            rest.split('\n')
                .take_while(|line| !line.starts_with('['))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();

    assert!(profile.contains("inherits = \"dev\""));
    assert!(profile.contains("opt-level = 3"));
    assert!(!profile.contains("lto"));
    assert!(!profile.contains("codegen-units"));

    let release = cargo
        .split("[profile.release]")
        .nth(1)
        .map(|rest| {
            rest.split('\n')
                .take_while(|line| !line.starts_with('['))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    assert!(release.contains("lto = true"));
    assert!(release.contains("codegen-units = 1"));
}
