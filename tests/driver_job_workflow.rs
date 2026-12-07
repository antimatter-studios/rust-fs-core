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

use saphyr::{LoadableYamlNode, Yaml};
use std::collections::BTreeSet;
use std::path::Path;

const WORKFLOW: &str = ".github/workflows/driver-job.yml";

/// The runner every job must name: the caller's gate picked it, and a job that
/// names a label of its own is the caller's decision taken back.
const RUNNER: &str = "${{ inputs.runner }}";

/// The nine jobs a call may name, which is exactly what `refuse` refuses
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
    "lint",
];

/// The jobs that decide whether a call is allowed and run no tier: they are
/// not selected by a name of their own.
const REFUSALS: &[&str] = &["refuse", "refuse-kernel"];

/// The four things the caller keeps, because GitHub requires them there and
/// this file cannot do them for it.
const CALLER_KEEPS: &[&str] = &["concurrency", "permissions", "changes", "ci-ok"];

/// The two platform limits the header must state: how deep calls nest, and how
/// many unique workflows one run may hold.
const LIMITS: &[&str] = &["FOUR levels", "TWENTY unique workflows"];

/// The inputs a caller must name, because nothing here can answer them.
const REQUIRED: &[&str] = &["job", "runner", "core-ref"];

/// The inputs whose default makes the common call short: the newest chore, no
/// guest package of its own, the job's own tiers, no third implementation,
/// and no harness.
const SHORT: &[(&str, &str)] = &[
    ("chore-version", "latest"),
    ("guest-packages", ""),
    ("tiers", ""),
    ("third-implementation-command", ""),
    ("harness-ref", ""),
];

/// The two switches, and the state the common call leaves them in.
const SWITCHES: &[(&str, bool)] = &[("kernel-tier", true), ("windows", false)];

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

    // The nine job names a call may use, and nothing else: `refuse` fails a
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
            "refuse names {listed:?}, not the nine jobs {want_jobs:?}"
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

    gaps
}

#[test]
fn one_reusable_workflow_runs_a_drivers_ci_jobs() {
    let gaps = gaps(&workflow());
    assert!(
        gaps.is_empty(),
        "{WORKFLOW} must be callable only, run one of nine jobs on the \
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
    // A name dropped from the nine, and one added that no job answers.
    expect(
        good.replace("\"test-arm64\",\"lint\"", "\"lint\""),
        "not the nine jobs",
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
}
