//! One reusable workflow runs a driver's CI jobs, and this is its guard.
//!
//! Every driver in this constellation has its own `ci.yml` with the same jobs
//! copied into it, and the copies drifted apart: four ways to install the C
//! toolchain, seven copies of the chore installer, five verdict implementations,
//! cargo caches with and without `target/`, and `test:unit` repeated in three
//! jobs of five drivers (the 2026-12-04 audit, section 2). `.github/workflows/
//! driver-job.yml` is the one copy of a driver's job. A repository calls it
//! from its own `ci.yml`, once per job it has:
//!
//! ```yaml
//! unit:
//!   needs: [changes, unit-gate]
//!   uses: antimatter-studios/rust-fs-core/.github/workflows/driver-job.yml@<sha> # vX.Y.Z
//!   with:
//!     job: unit
//!     runner: ${{ needs.unit-gate.outputs.runner }}
//!     core-ref: v0.5.1
//!     harness-ref: v0.12.0
//! ```
//!
//! It runs in another repository, and only when something calls it there, so
//! nothing here would notice it losing a property until a driver's next pull
//! request found it. This file is that notice. The workflow is PARSED rather
//! than scanned, so a comment or a quoted string cannot satisfy a check meant
//! for a real key or step, and the header is read as text because it is the
//! only place the arguments are written down.
//!
//! It has a second half for the same reason `tests/scripts/test-ci-gate.sh`
//! has one: a gate that cannot fail is indistinguishable from no gate, so each
//! rule is driven again against a copy this file breaks itself.
//!
//! Five shapes are checked as shapes rather than as prose, because the squashfs
//! pilot (rust-fs-squashfs#292) could convert one job of eight until this file
//! had them: `fixtures: false` for a driver that makes its images where it
//! reads them, `guest-smoke-command` for a script no chore task names,
//! `cli-path-command` for the handoff between installing the CLI and testing
//! it, and the `semver` shape every driver has. Each is reachable only through
//! its own input, and each has a mutation below that proves the check is not
//! satisfied by a comment.

use saphyr::{LoadableYamlNode, Yaml};
use std::collections::BTreeSet;
use std::path::Path;

const WORKFLOW: &str = ".github/workflows/driver-job.yml";

/// The runner every job must name: the caller's gate picked it, and a job that
/// names a label of its own is the caller's decision taken back.
const RUNNER: &str = "${{ inputs.runner }}";

/// The ten jobs a call may name, which is exactly what `refuse` refuses
/// anything else from.
const JOBS: &[&str] = &[
    "unit",
    "fixtures",
    "images",
    "oracle",
    "kernel",
    "guest-smoke",
    "cli",
    "test-arm64",
    "semver",
    "lint",
];

/// The jobs that decide whether a call is allowed and run no tier: they are
/// not selected by a name of their own.
const REFUSALS: &[&str] = &["refuse", "refuse-kernel", "refuse-fixtures"];

/// The four things the caller keeps, because GitHub requires them there and
/// this file cannot do them for it.
const CALLER_KEEPS: &[&str] = &["concurrency", "permissions", "changes", "ci-ok"];

/// The two platform limits the header must state: how deep calls nest, and how
/// many unique workflows one run may hold.
const LIMITS: &[&str] = &["FOUR levels", "TWENTY unique workflows"];

/// The inputs a caller must name, because nothing here can answer them.
const REQUIRED: &[&str] = &["job", "runner", "core-ref"];

/// The inputs whose default makes the common call short: the newest chore, no
/// guest package of its own, the job's own tiers, no third implementation, no
/// harness, and no handoff of a shape the caller did not need.
const SHORT: &[(&str, &str)] = &[
    ("chore-version", "latest"),
    ("guest-packages", ""),
    ("tiers", ""),
    ("third-implementation-command", ""),
    ("harness-ref", ""),
    ("guest-smoke-command", ""),
    ("cli-path-command", ""),
    ("cli-post-command", ""),
];

/// The three switches, and the state the common call leaves them in: a caller
/// with a fixtures job, a kernel tier, and no Windows leg.
const SWITCHES: &[(&str, bool)] = &[
    ("kernel-tier", true),
    ("windows", false),
    ("fixtures", true),
];

fn load(yaml: &str) -> Yaml<'_> {
    let mut docs = Yaml::load_from_str(yaml).expect("the workflow parses as YAML");
    assert_eq!(docs.len(), 1, "one YAML document");
    docs.remove(0)
}

/// The workflow's text, with the checkout's line endings read as `\n`.
///
/// `the_reader_discriminates` breaks the workflow by splicing multi-line
/// literals into it, and a Windows checkout has CRLF, so every one of those
/// splices would match nothing and that test would report a gap the workflow
/// does not have. Normalised here, once, rather than as a `\r\n` variant of
/// each literal below; it is what `src/ffi.rs` does in front of its markers
/// for the same reason.
fn workflow() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(WORKFLOW);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {WORKFLOW}: {e}"));
    text.replace("\r\n", "\n")
}

/// The text above `on:`: the header is where the arguments are written, and a
/// limit stated inside a job would be a sentence nobody reads first.
fn header(yaml: &str) -> String {
    yaml.lines()
        .take_while(|line| line.trim() != "on:")
        .map(|line| line.trim_start_matches('#').trim())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every string in the document, keys included.
fn texts(node: &Yaml<'_>, out: &mut Vec<String>) {
    if let Some(s) = node.as_str() {
        out.push(s.to_owned());
    }
    if let Some(sequence) = node.as_sequence() {
        for item in sequence {
            texts(item, out);
        }
    }
    if let Some(mapping) = node.as_mapping() {
        for (key, value) in mapping {
            texts(key, out);
            texts(value, out);
        }
    }
}

/// The `inputs.<name>` every expression in the document names.
fn inputs_used(doc: &Yaml<'_>) -> BTreeSet<String> {
    let mut strings = Vec::new();
    texts(doc, &mut strings);
    let mut used = BTreeSet::new();
    for string in &strings {
        for rest in string.split("inputs.").skip(1) {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if !name.is_empty() {
                used.insert(name);
            }
        }
    }
    used
}

/// Every `run:` script in a job.
fn scripts(job: &Yaml<'_>) -> Vec<String> {
    job.as_mapping_get("steps")
        .and_then(Yaml::as_sequence)
        .map(|steps| {
            steps
                .iter()
                .filter_map(|step| step.as_mapping_get("run").and_then(Yaml::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// A job by name, from the workflow document.
fn job<'a, 'input>(doc: &'a Yaml<'input>, name: &str) -> Option<&'a Yaml<'input>> {
    doc.as_mapping_get("jobs")?.as_mapping_get(name)
}

/// A named step of a job.
fn step<'a, 'input>(job: &'a Yaml<'input>, name: &str) -> Option<&'a Yaml<'input>> {
    job.as_mapping_get("steps")?
        .as_sequence()?
        .iter()
        .find(|step| step.as_mapping_get("name").and_then(Yaml::as_str) == Some(name))
}

/// The `if:` of a job or a step, or `""` when it has none.
fn when<'a, 'input>(node: &'a Yaml<'input>) -> &'a str {
    node.as_mapping_get("if")
        .and_then(Yaml::as_str)
        .unwrap_or("")
}

/// Where a named step sits in its job, for the two that must stay in this
/// order: the tier that tests the tools, then the packaging after it.
fn place(job: &Yaml<'_>, name: &str) -> Option<usize> {
    job.as_mapping_get("steps")
        .and_then(Yaml::as_sequence)
        .and_then(|steps| {
            steps
                .iter()
                .position(|step| step.as_mapping_get("name").and_then(Yaml::as_str) == Some(name))
        })
}

/// The `run:` script of a step, or `""` when it has none.
fn script<'a, 'input>(step: &'a Yaml<'input>) -> &'a str {
    step.as_mapping_get("run")
        .and_then(Yaml::as_str)
        .unwrap_or("")
}

/// One step's `env.<name>`, or `None`.
fn env<'a, 'input>(step: &'a Yaml<'input>, name: &str) -> Option<&'a str> {
    step.as_mapping_get("env")?
        .as_mapping_get(name)
        .and_then(Yaml::as_str)
}

/// The four shapes the squashfs pilot found missing
/// (rust-fs-squashfs#292), each reachable only through the input that names
/// it. A job that downloads a fixture artifact the caller never made fails
/// before its first test, a job that runs a tier where the caller has a script
/// fails at the task lookup, and a CLI suite run before its tools are on PATH
/// passes having tested something else -- none of which this file would
/// otherwise notice until a driver's next pull request found it.
fn shape_gaps(yaml: &str) -> Vec<String> {
    let doc = load(yaml);
    let mut gaps = Vec::new();

    // `fixtures: false`: no download, no unpack, no `chore fixtures`, and a
    // call that names the job anyway is refused rather than passing empty.
    match job(&doc, "fixtures") {
        None => gaps.push("there is no fixtures job to run or refuse".to_owned()),
        Some(fixtures) => {
            if !when(fixtures).contains("inputs.fixtures") {
                gaps.push(
                    "the fixtures job runs `chore fixtures` for a caller that has none: \
                     it is not gated on `inputs.fixtures`"
                        .to_owned(),
                );
            }
        }
    }
    match job(&doc, "refuse-fixtures") {
        None => gaps.push(
            "a call that names the fixtures job on a caller with `fixtures: false` is not refused"
                .to_owned(),
        ),
        Some(refusal) => {
            let condition = when(refusal);
            if !condition.contains("inputs.job == 'fixtures'")
                || !condition.contains("!inputs.fixtures")
            {
                gaps.push(
                    "the fixtures refusal is not \
                     `inputs.job == 'fixtures' && !inputs.fixtures`"
                        .to_owned(),
                );
            }
        }
    }
    let test = job(&doc, "test");
    match test.and_then(|test| step(test, "The fixtures the fixtures job made")) {
        None => gaps.push("the test job has no fixture download to gate".to_owned()),
        Some(download) => {
            if !when(download).contains("inputs.fixtures") {
                gaps.push(
                    "the test job downloads the fixtures whatever `fixtures` says".to_owned(),
                );
            }
        }
    }
    match test.and_then(|test| step(test, "Unpack the sparse fixtures")) {
        None => gaps.push("the test job has no fixture unpack to gate".to_owned()),
        Some(unpack) => {
            if !when(unpack).contains("inputs.fixtures") {
                gaps.push("the test job unpacks the fixtures whatever `fixtures` says".to_owned());
            }
        }
    }

    // `guest-smoke-command`: the tier runs only when the input is empty, and
    // the command only when it is set.
    match job(&doc, "guest-smoke") {
        None => gaps.push("there is no guest-smoke job to shape".to_owned()),
        Some(guest) => {
            match step(guest, "The tiers this call names") {
                None => gaps.push("the guest-smoke job has no tier step".to_owned()),
                Some(tiers) => {
                    if !when(tiers).contains("inputs.guest-smoke-command == ''") {
                        gaps.push(
                            "the guest-smoke job runs a chore tier even when this call names a \
                             command"
                                .to_owned(),
                        );
                    }
                }
            }
            match step(guest, "The guest-smoke command this call names") {
                None => gaps.push(
                    "the guest-smoke job has no command step for `guest-smoke-command`".to_owned(),
                ),
                Some(command) => {
                    if !when(command).contains("inputs.guest-smoke-command != ''") {
                        gaps.push(
                            "the guest-smoke job runs the command of a call that named none"
                                .to_owned(),
                        );
                    }
                    if env(command, "COMMAND") != Some("${{ inputs.guest-smoke-command }}") {
                        gaps.push(
                            "the guest-smoke command does not come from `inputs.\
                             guest-smoke-command` through env"
                                .to_owned(),
                        );
                    }
                    if !script(command).contains("bash -c \"$COMMAND\"") {
                        gaps.push(
                            "the guest-smoke command step runs something other than the command \
                             this call names"
                                .to_owned(),
                        );
                    }
                }
            }
            match step(guest, "Keep the tier logs") {
                None => gaps.push("the guest-smoke job keeps no tier log".to_owned()),
                Some(logs) => {
                    if !when(logs).contains("steps.smoke") {
                        gaps.push(
                            "the guest-smoke job drops the command's log, which is the only \
                             record of a failure"
                                .to_owned(),
                        );
                    }
                }
            }
        }
    }

    // `cli-path-command`: the handoff sits between the tiers that install and
    // the last one, which tests the tools as installed.
    match job(&doc, "cli") {
        None => gaps.push("there is no cli job to shape".to_owned()),
        Some(cli) => match step(cli, "The tiers this call names") {
            None => gaps.push("the cli job has no tier step".to_owned()),
            Some(tiers) => {
                if env(tiers, "COMMAND") != Some("${{ inputs.cli-path-command }}") {
                    gaps.push(
                        "the cli job does not take its handoff from `inputs.cli-path-command`"
                            .to_owned(),
                    );
                }
                let script = script(tiers);
                if !script.contains("[ -z \"$COMMAND\" ]") {
                    gaps.push(
                        "the cli job's PATH handoff is not behind `cli-path-command` being set"
                            .to_owned(),
                    );
                }
                let handoff = script.find(">> \"$GITHUB_PATH\"");
                let last = script.rfind("chore \"${tiers[${#tiers[@]}-1]}\"");
                match (handoff, last) {
                    (None, _) => gaps.push(
                        "the cli job never puts the staged tools' directory on PATH".to_owned(),
                    ),
                    (Some(_), None) => gaps.push(
                        "the cli job has no tier after the PATH handoff to test the tools it \
                         staged"
                            .to_owned(),
                    ),
                    (Some(handoff), Some(last)) if handoff > last => gaps.push(
                        "the cli job's PATH handoff runs after the tier that tests the tools"
                            .to_owned(),
                    ),
                    _ => {}
                }
            }
        },
    }

    // `cli-post-command`: what a suite packages from the build its tiers
    // tested runs after them, and a call that named none runs nothing.
    match job(&doc, "cli") {
        None => {}
        Some(cli) => match step(cli, "The post-tier command this call names") {
            None => gaps
                .push("the cli job has no step after its tiers for `cli-post-command`".to_owned()),
            Some(post) => {
                if !when(post).contains("inputs.cli-post-command != ''") {
                    gaps.push(
                        "the cli job runs a post-tier command of a call that named none".to_owned(),
                    );
                }
                if env(post, "COMMAND") != Some("${{ inputs.cli-post-command }}") {
                    gaps.push(
                        "the cli job does not take its post-tier command from \
                         `inputs.cli-post-command`"
                            .to_owned(),
                    );
                }
                if !script(post).contains("bash -c \"$COMMAND\"") {
                    gaps.push(
                        "the post-tier step runs something other than the command this call \
                         names"
                            .to_owned(),
                    );
                }
                match (
                    place(cli, "The tiers this call names"),
                    place(cli, "The post-tier command this call names"),
                ) {
                    (Some(tiers), Some(post)) if post > tiers => {}
                    (None, _) => gaps.push(
                        "the cli job has no tier step to run before its packaging".to_owned(),
                    ),
                    _ => gaps.push(
                        "the cli job packages before the tiers that test the tools it packages"
                            .to_owned(),
                    ),
                }
            }
        },
    }

    // A pin `chore siblings` fetched by name lives in FETCH_HEAD and nowhere
    // under refs/tags or refs/heads: the check compares that, or a checkout
    // exactly at the pin is refused as one that has no pin at all.
    match job(&doc, "test").and_then(|test| step(test, "The siblings are the refs this call names"))
    {
        None => gaps.push("the test job has no check of the refs it names".to_owned()),
        Some(refs) => {
            let script = script(refs);
            if !script.contains("fetch_head \"$ref\"") {
                gaps.push(
                    "the refs check refuses a pin that was fetched into FETCH_HEAD".to_owned(),
                );
            }
        }
    }

    // `semver`: the tier and the failure tail every driver's job uses.
    match job(&doc, "semver") {
        None => gaps.push("there is no semver shape".to_owned()),
        Some(semver) => {
            if when(semver) != "inputs.job == 'semver'" {
                gaps.push("the semver shape is not selected by `job: semver` alone".to_owned());
            }
            let job_env = |name: &str| {
                semver
                    .as_mapping_get("env")
                    .and_then(|env| env.as_mapping_get(name))
                    .and_then(Yaml::as_str)
            };
            if job_env("CARGO_SEMVER_CHECKS_VERSION") != Some("0.50.0") {
                gaps.push(
                    "the semver shape does not pin the cargo-semver-checks version the drivers \
                     use"
                    .to_owned(),
                );
            }
            if job_env("OUTPUT_BUDGET_FAIL_TAIL") != Some("200") {
                gaps.push(
                    "the semver shape hides which items broke, where the drivers print the tail"
                        .to_owned(),
                );
            }
            let installs = semver
                .as_mapping_get("steps")
                .and_then(Yaml::as_sequence)
                .map(|steps| {
                    steps.iter().any(|step| {
                        step.as_mapping_get("uses")
                            .and_then(Yaml::as_str)
                            .unwrap_or("")
                            .starts_with("taiki-e/install-action")
                            && step
                                .as_mapping_get("with")
                                .and_then(|with| with.as_mapping_get("tool"))
                                .and_then(Yaml::as_str)
                                .unwrap_or("")
                                .starts_with("cargo-semver-checks@")
                    })
                })
                .unwrap_or(false);
            if !installs {
                gaps.push("the semver shape never installs cargo-semver-checks".to_owned());
            }
            match step(semver, "The tiers this call names") {
                None => gaps.push("the semver shape has no tier step".to_owned()),
                Some(tiers) => {
                    if !script(tiers).contains("${TIERS:-check:semver}") {
                        gaps.push(
                            "the semver shape does not run the `check:semver` tier that carries \
                             the drivers' budget"
                                .to_owned(),
                        );
                    }
                }
            }
        }
    }

    gaps
}

/// Every grant in `permissions` that is `write`, by name. `write-all` grants
/// every one.
fn write_grants(permissions: Option<&Yaml<'_>>) -> Vec<String> {
    let Some(permissions) = permissions else {
        return Vec::new();
    };
    if permissions.as_str() == Some("write-all") {
        return vec!["*".to_owned()];
    }
    permissions
        .as_mapping()
        .map(|map| {
            map.iter()
                .filter(|(_, value)| value.as_str() == Some("write"))
                .filter_map(|(key, _)| key.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Everything wrong with `yaml` as the family's driver-job workflow; empty when
/// nothing is.
fn gaps(yaml: &str) -> Vec<String> {
    let doc = load(yaml);
    let mut gaps = Vec::new();

    // Callable, and only callable: a driver's jobs triggered by a push here
    // would run against this repository, which has no driver to run them on.
    let on_node = doc.as_mapping_get("on");
    let on = on_node.and_then(Yaml::as_mapping);
    let triggers: Vec<&str> = on
        .map(|map| {
            map.iter()
                .map(|(key, _)| key)
                .filter_map(Yaml::as_str)
                .collect()
        })
        .unwrap_or_default();
    if triggers != ["workflow_call"] {
        gaps.push(format!(
            "the workflow is triggered by {triggers:?}, not by workflow_call alone"
        ));
    }

    let inputs = on_node
        .and_then(|node| node.as_mapping_get("workflow_call"))
        .and_then(|call| call.as_mapping_get("inputs"));
    let declared: BTreeSet<String> = inputs
        .and_then(Yaml::as_mapping)
        .map(|map| {
            map.iter()
                .filter_map(|(key, _)| key.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    for input in REQUIRED {
        let required = inputs
            .and_then(|i| i.as_mapping_get(input))
            .and_then(|i| i.as_mapping_get("required"))
            .and_then(Yaml::as_bool);
        if required != Some(true) {
            gaps.push(format!("input {input} is not declared required"));
        }
    }
    for (input, want) in SHORT {
        let default = inputs
            .and_then(|i| i.as_mapping_get(input))
            .and_then(|i| i.as_mapping_get("default"))
            .and_then(Yaml::as_str);
        if default != Some(want) {
            gaps.push(format!(
                "input {input} does not default to {want:?}, so the common call is not short"
            ));
        }
    }
    for (input, want) in SWITCHES {
        let default = inputs
            .and_then(|i| i.as_mapping_get(input))
            .and_then(|i| i.as_mapping_get("default"))
            .and_then(Yaml::as_bool);
        if default != Some(*want) {
            gaps.push(format!("input {input} does not default to {want}"));
        }
    }

    // Every input declared is one this file answers with, and every input it
    // reads is one a caller was told to pass. A name on one side only is a
    // caller passing a value nobody reads, or an expression that resolves to
    // nothing at all.
    let used = inputs_used(&doc);
    for name in &declared {
        if !used.contains(name) {
            gaps.push(format!("input {name} is declared and never used"));
        }
    }
    for name in &used {
        if !declared.contains(name) {
            gaps.push(format!("inputs.{name} is used and not declared"));
        }
    }

    // A caller's input is text: spliced into a script it is code. It reaches a
    // step through `env:` instead.
    let jobs_node = doc.as_mapping_get("jobs").expect("the workflow has jobs");
    let jobs = jobs_node
        .as_mapping()
        .expect("the workflow's jobs are a mapping");
    for (key, job) in jobs {
        let name = key.as_str().unwrap_or("?").to_owned();
        for script in scripts(job) {
            if script.contains("inputs.") {
                gaps.push(format!(
                    "job {name} expands a caller's input inside a run script; pass it through env"
                ));
            }
        }
    }

    // The runner is the caller's gate's: every job names `inputs.runner`, and
    // none names a label of its own.
    let want_runner = RUNNER;
    for (key, job) in jobs {
        let name = key.as_str().unwrap_or("?").to_owned();
        let runs_on = job
            .as_mapping_get("runs-on")
            .and_then(Yaml::as_str)
            .unwrap_or("");
        if runs_on != want_runner {
            gaps.push(format!(
                "job {name} runs on {runs_on:?}, not on the runner this call names"
            ));
        }
        // Every job is one `job` the call may name, so no job runs for a call
        // that did not ask for it.
        let condition = job
            .as_mapping_get("if")
            .and_then(Yaml::as_str)
            .unwrap_or("");
        if !condition.contains("inputs.job") {
            gaps.push(format!(
                "job {name} runs whatever job this call names, not one of them"
            ));
        }
    }

    // Only read. The grants belong to the caller, which caps everything it
    // calls, so a grant here could only narrow it -- and a job that needs one
    // is a job that belongs in the caller's `ci.yml`.
    let top = doc.as_mapping_get("permissions");
    if top.is_none() || !write_grants(top).is_empty() {
        gaps.push("the workflow asks for grants, which are the caller's".to_owned());
    }
    for (key, job) in jobs {
        let name = key.as_str().unwrap_or("?").to_owned();
        for grant in write_grants(job.as_mapping_get("permissions")) {
            gaps.push(format!("job {name} holds {grant}: write"));
        }
    }

    // The ten job names a call may use, and nothing else: `refuse` fails a
    // call that names another name, so a typo is refused rather than passing
    // as a call whose every job skipped.
    let listed: BTreeSet<String> = jobs_node
        .as_mapping_get("refuse")
        .and_then(|job| job.as_mapping_get("if"))
        .and_then(Yaml::as_str)
        .and_then(|condition| {
            let start = condition.find("fromJSON('")? + "fromJSON('".len();
            let end = condition.rfind("')")?;
            load(&condition[start..end]).as_sequence().map(|sequence| {
                sequence
                    .iter()
                    .filter_map(Yaml::as_str)
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>()
            })
        })
        .unwrap_or_default();
    let want_jobs: BTreeSet<String> = JOBS.iter().map(|job| (*job).to_owned()).collect();
    if listed != want_jobs {
        gaps.push(format!(
            "refuse names {listed:?}, not the ten jobs {want_jobs:?}"
        ));
    }

    // Every name runs something, and every job is reached by a name: a job no
    // name selects would have to be reached some other way, and a name no job
    // answers would be a call that passes having run nothing.
    for job in JOBS {
        let reached = jobs.iter().any(|(key, body)| {
            !REFUSALS.contains(&key.as_str().unwrap_or(""))
                && body
                    .as_mapping_get("if")
                    .and_then(Yaml::as_str)
                    .unwrap_or("")
                    .contains(&format!("'{job}'"))
        });
        if !reached {
            gaps.push(format!("no job runs {job}"));
        }
    }
    for (key, body) in jobs {
        let name = key.as_str().unwrap_or("?");
        if REFUSALS.contains(&name) {
            continue;
        }
        let condition = body
            .as_mapping_get("if")
            .and_then(Yaml::as_str)
            .unwrap_or("");
        if !JOBS
            .iter()
            .any(|job| condition.contains(&format!("'{job}'")))
        {
            gaps.push(format!("job {name} is not selected by a job name"));
        }
    }

    // The four things the caller keeps, and the two platform limits, are
    // stated in the header, which is the only place a caller reads them.
    let header = header(yaml);
    for kept in CALLER_KEEPS {
        if !header.contains(kept) {
            gaps.push(format!("the header does not say the caller keeps {kept}"));
        }
    }
    for limit in LIMITS {
        if !header.contains(limit) {
            gaps.push(format!("the header does not state {limit:?}"));
        }
    }

    gaps.extend(shape_gaps(yaml));
    gaps
}

#[test]
fn one_reusable_workflow_runs_a_drivers_ci_jobs() {
    let gaps = gaps(&workflow());
    assert!(
        gaps.is_empty(),
        "{WORKFLOW} must be callable only, run one of ten jobs on the \
         runner its caller picked, answer every input it declares, and state \
         what the caller keeps: {gaps:#?}"
    );
}

/// The reader answers for the things it is meant to catch, and not for the
/// ones it is not.
#[test]
fn the_reader_discriminates() {
    let good = workflow();
    assert_eq!(gaps(&good), Vec::<String>::new(), "the workflow itself");

    let expect = |yaml: String, want: &str| {
        let gaps = gaps(&yaml);
        assert!(
            gaps.iter().any(|gap| gap.contains(want)),
            "expected a gap mentioning {want:?}, got {gaps:#?}"
        );
    };

    // Triggered by a push as well.
    expect(
        good.replace("on:\n  workflow_call:", "on:\n  push:\n  workflow_call:"),
        "not by workflow_call alone",
    );
    // A job with no runner of its own, and one that names a label instead.
    expect(
        good.replacen("    runs-on: ${{ inputs.runner }}\n", "", 1),
        "not on the runner this call names",
    );
    expect(
        good.replacen(
            "    runs-on: ${{ inputs.runner }}",
            "    runs-on: ubuntu-latest",
            1,
        ),
        "not on the runner this call names",
    );
    // A job that runs for every call, whatever `job` names.
    expect(
        good.replace("    if: inputs.job == 'unit'\n", ""),
        "runs whatever job this call names",
    );
    // A required input made optional.
    expect(
        good.replacen("        required: true", "        required: false", 1),
        "is not declared required",
    );
    // An input nobody reads, and an expression nobody declared.
    expect(
        good.replace(
            "      chore-version:\n",
            "      extra:\n        description: nobody reads this\n        required: false\n        type: string\n        default: \"\"\n      chore-version:\n",
        ),
        "input extra is declared and never used",
    );
    expect(
        good.replace("inputs.windows", "inputs.window"),
        "inputs.window is used and not declared",
    );
    // A default that makes the common call long, or the switch on the wrong
    // side.
    expect(
        good.replace("        default: latest", "        default: \"0.11.0\""),
        "input chore-version does not default to",
    );
    expect(
        good.replace("        default: true", "        default: false"),
        "input kernel-tier does not default to",
    );
    // A caller's input spliced into a script.
    expect(
        good.replacen(
            "          echo \"chore $have, at least $FLOOR\"",
            "          echo \"${{ inputs.job }}\"",
            1,
        ),
        "expands a caller's input inside a run script",
    );
    // A grant, on the workflow or on a job.
    expect(
        good.replacen("  contents: read", "  contents: write", 1),
        "the workflow asks for grants",
    );
    expect(
        good.replace(
            "    name: unit (no tools, no fixtures)\n",
            "    name: unit (no tools, no fixtures)\n    permissions:\n      id-token: write\n",
        ),
        "holds id-token: write",
    );
    // A name dropped from the ten, and one added that no job answers.
    expect(
        good.replace("\"semver\",\"lint\"", "\"lint\""),
        "not the ten jobs",
    );
    // A platform limit or a caller responsibility left out of the header.
    expect(
        good.replace("FOUR levels", "four levels"),
        "the header does not state",
    );
    expect(
        good.replace("TWENTY unique workflows", "twenty unique workflows"),
        "the header does not state",
    );
    expect(
        good.replace("`ci-ok`", "verdict"),
        "the header does not say the caller keeps ci-ok",
    );

    // THE FOUR SHAPES THE PILOT COULD NOT USE, each broken on its own.
    //
    // A caller with no fixtures job: the download and the unpack would name an
    // artifact nobody made.
    expect(
        good.replacen(
            "      - name: The fixtures the fixtures job made\n        if: inputs.fixtures\n",
            "      - name: The fixtures the fixtures job made\n",
            1,
        ),
        "downloads the fixtures whatever",
    );
    expect(
        good.replacen(
            "      - name: Unpack the sparse fixtures\n        if: inputs.fixtures\n",
            "      - name: Unpack the sparse fixtures\n",
            1,
        ),
        "unpacks the fixtures whatever",
    );
    // ...and the fixtures job that would make a set nothing reads.
    expect(
        good.replacen(
            "    if: inputs.job == 'fixtures' && inputs.fixtures\n",
            "    if: inputs.job == 'fixtures'\n",
            1,
        ),
        "runs `chore fixtures` for a caller that has none",
    );
    // The refusal that keeps such a call from passing empty.
    expect(
        good.replace(
            "    if: inputs.job == 'fixtures' && !inputs.fixtures\n",
            "    if: inputs.job == 'fixtures'\n",
        ),
        "is not `inputs.job == 'fixtures' && !inputs.fixtures`",
    );
    // A caller whose guest smoke is a script: the tier must step aside for it,
    // and the command must not run for a call that named none.
    expect(
        good.replacen("        if: inputs.guest-smoke-command == ''\n", "", 1),
        "runs a chore tier even when this call names a command",
    );
    expect(
        good.replacen("        if: inputs.guest-smoke-command != ''\n", "", 1),
        "runs the command of a call that named none",
    );
    expect(
        good.replacen(
            "        run: bash -c \"$COMMAND\"\n",
            "        run: chore guest-smoke\n",
            1,
        ),
        "runs something other than the command this call names",
    );
    // The command's log is the only record of a failure, and the upload
    // condition has to know about its step.
    expect(
        good.replacen("steps.smoke.outcome != 'skipped'", "false", 1),
        "drops the command's log",
    );
    // A caller whose CLI suite tests the tools it staged: the handoff, and the
    // tier that tests them after it.
    expect(
        good.replacen("          COMMAND: ${{ inputs.cli-path-command }}\n", "", 1),
        "does not take its handoff from",
    );
    expect(
        good.replacen(
            "          bash -c \"$COMMAND\" >> \"$GITHUB_PATH\"\n",
            "",
            1,
        ),
        "never puts the staged tools' directory on PATH",
    );
    // A caller that packages the build its tiers tested: the step after the
    // tiers, gated on the input, running the command and not before them.
    expect(
        good.replacen("        if: inputs.cli-post-command != ''\n", "", 1),
        "runs a post-tier command of a call that named none",
    );
    expect(
        good.replacen("          COMMAND: ${{ inputs.cli-post-command }}\n", "", 1),
        "does not take its post-tier command from",
    );
    // ...and it is a step after the tier that tests, not one before it.
    expect(
        good
            .replacen(
                "      # last, which is the one that tests the tools as installed.\n      - name: The tiers this call names",
                "      # last, which is the one that tests the tools as installed.\n      - name: The post-tier command this call names",
                1,
            )
            .replacen(
                "      - name: The post-tier command this call names\n        if: inputs.cli-post-command != ''\n",
                "      - name: The tiers this call names\n        if: inputs.cli-post-command != ''\n",
                1,
            ),
        "packages before the tiers",
    );
    // A pin fetched by name lives in FETCH_HEAD: without the fallback, a
    // checkout exactly at the pin reads as one with no pin at all.
    expect(
        good.replacen(
            " ||\n              fetch_head \"$ref\" \"$name\")",
            "\")",
            1,
        ),
        "refuses a pin that was fetched into FETCH_HEAD",
    );
    // The semver shape, by name, by tier and by the tail its failure prints.
    expect(
        good.replace(
            "    if: inputs.job == 'semver'\n",
            "    if: inputs.job == 'lint'\n",
        ),
        "is not selected by `job: semver` alone",
    );
    expect(
        good.replace("${TIERS:-check:semver}", "${TIERS:-test:unit}"),
        "does not run the `check:semver` tier",
    );
    expect(
        good.replace(
            "OUTPUT_BUDGET_FAIL_TAIL: \"200\"",
            "OUTPUT_BUDGET_FAIL_TAIL: \"0\"",
        ),
        "hides which items broke",
    );
}
