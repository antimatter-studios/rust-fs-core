//! The family's release-tarball workflow is one reusable workflow, here.
//!
//! Every repository with command-line tools once carried its own
//! `package-cli` matrix and its own attest-and-attach job in `release.yml`,
//! and the copies drifted: one repository never got the jobs at all and
//! released without a tarball (#193). `.github/workflows/release-cli.yml`
//! is the one copy. A repository calls it from its `release.yml` with
//!
//! ```yaml
//! cli:
//!   needs: [test, publish]
//!   permissions:
//!     contents: write
//!     id-token: write
//!     attestations: write
//!   uses: antimatter-studios/rust-fs-core/.github/workflows/release-cli.yml@<sha> # vX.Y.Z
//!   with:
//!     core-ref: vX.Y.Z
//!     toolchain: 1.95.0
//! ```
//!
//! It runs only on a version tag, in another repository, so nothing here
//! would notice it losing a property until a release went out without it.
//! This file is that notice. The workflow is PARSED rather than scanned, so
//! a comment or a quoted string cannot satisfy a check meant for a real key
//! or step. `tests/scripts/test-write-jobs-pinned.sh` covers it too, as it
//! covers every workflow here.

use saphyr::{LoadableYamlNode, Yaml};
use std::collections::BTreeSet;
use std::path::Path;

const WORKFLOW: &str = ".github/workflows/release-cli.yml";

/// The action that signs the attestation, up to its `@`.
const ATTEST: &str = "actions/attest-build-provenance@";

/// The shared upload action, up to its `@`: it waits for the artifact service
/// before uploading once (#680).
const UPLOAD: &str = "antimatter-studios/rust-fs-core/.github/actions/upload-artifact@";

/// How the packaging step runs core's script: in place, from the sibling
/// checkout the workflow clones beside the caller. No caller keeps a copy,
/// and none keeps the scripts/core.sh shim either (#212).
const PACKAGE: &str = "bash ../rust-fs-core/scripts/package-cli.sh";

/// How a job installs its C toolchain: core's script in place, given the
/// privilege prefix. Since #597 the script never elevates on its own, so a
/// bare call runs `apt-get update` as the runner's user and fails (#598).
const ENSURE: &str = "bash ../rust-fs-core/scripts/ci-ensure-packages.sh";
const ENSURE_VIA: &str = "bash ../rust-fs-core/scripts/ci-ensure-packages.sh --via sudo ";

/// The grants the attaching job needs, each at `write`: an OIDC token to
/// sign with, the attestation store, and the release to attach to.
const GRANTS: &[&str] = &["id-token", "attestations", "contents"];

/// The inputs a caller must pass: the rust-fs-core tag its `Cargo.toml`
/// pins (the path sibling the build needs), and its pinned toolchain.
const INPUTS: &[&str] = &["core-ref", "toolchain"];

/// The platforms every repository ships, one native runner each.
const LABELS: &[&str] = &["darwin-arm64", "linux-x86_64", "linux-arm64"];

/// The input a caller sets to ship Windows too. Off unless asked for: a
/// repository whose tools have never been built for Windows must not find
/// its next release failing on a leg it did not ask for (#232).
const OPT_IN: &str = "windows";

/// The Windows legs, label and the runner-gate class that picks their native
/// runner, packaged only when a caller opts in.
const WINDOWS: &[(&str, &str)] = &[
    ("windows-x86_64", "windows-x64"),
    ("windows-arm64", "windows-arm64"),
];

/// The runner-gate class that picks each always-on leg's native runner.
const CLASSES: &[(&str, &str)] = &[
    ("darwin-arm64", "macos-arm64"),
    ("linux-x86_64", "linux-x64"),
    ("linux-arm64", "linux-arm64"),
    ("windows-x86_64", "windows-x64"),
    ("windows-arm64", "windows-arm64"),
];

fn load(yaml: &str) -> Yaml<'static> {
    let mut docs = Yaml::load_from_str(yaml).expect("the workflow parses as YAML");
    assert_eq!(docs.len(), 1, "one YAML document");
    docs.remove(0)
}

/// The workflow's text, with the checkout's line endings read as `\n`.
///
/// The `*_discriminates` tests break the workflow by splicing literals that
/// end in `\n`, and a Windows checkout has CRLF, so those splices would match
/// nothing and report no gap. Normalised here, once, as `driver_job_workflow.rs`
/// does for the same reason.
fn workflow() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(WORKFLOW);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {WORKFLOW}: {e}"));
    text.replace("\r\n", "\n")
}

/// The `scripts/...` paths a command reaches in the current directory,
/// which in a called workflow is the caller's checkout, not core's.
fn caller_scripts(command: &str) -> Vec<String> {
    command
        .split(|c: char| c.is_whitespace() || c == '"' || c == '\'')
        .filter(|w| w.starts_with("scripts/") || w.starts_with("./scripts/"))
        .map(|w| w.trim_start_matches("./").to_owned())
        .collect()
}

/// The lines of a `run:` script that are commands, not comments.
fn commands(step: &Yaml) -> Vec<String> {
    let Some(run) = step.as_mapping_get("run").and_then(Yaml::as_str) else {
        return Vec::new();
    };
    run.replace("\\\n", " ")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// Whether any command in `step` starts with `program`.
fn runs(step: &Yaml, program: &str) -> bool {
    commands(step).iter().any(|c| c.starts_with(program))
}

fn uses<'a>(step: &'a Yaml<'a>) -> &'a str {
    step.as_mapping_get("uses")
        .and_then(Yaml::as_str)
        .unwrap_or("")
}

/// Every grant in `permissions` that is `write`, by name. `write-all`
/// grants every one.
fn write_grants(permissions: Option<&Yaml>) -> Vec<String> {
    let Some(permissions) = permissions else {
        return Vec::new();
    };
    if permissions.as_str() == Some("write-all") {
        return GRANTS.iter().map(|g| (*g).to_owned()).collect();
    }
    let Some(map) = permissions.as_mapping() else {
        return Vec::new();
    };
    map.iter()
        .filter(|(_, v)| v.as_str() == Some("write"))
        .filter_map(|(k, _)| k.as_str().map(str::to_owned))
        .collect()
}

fn is_full_sha(pin: &str) -> bool {
    pin.len() == 40
        && pin
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn steps<'a>(job: &'a Yaml<'a>) -> Vec<&'a Yaml<'a>> {
    job.as_mapping_get("steps")
        .and_then(Yaml::as_sequence)
        .map(|s| s.iter().collect())
        .unwrap_or_default()
}

/// The job names in `needs`, whether it is one string or a list.
fn needs(job: &Yaml) -> Vec<String> {
    let Some(n) = job.as_mapping_get("needs") else {
        return Vec::new();
    };
    match n.as_str() {
        Some(one) => vec![one.to_owned()],
        None => n
            .as_sequence()
            .map(|s| {
                s.iter()
                    .filter_map(Yaml::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// The label a packaging job builds for: the `LABEL` its packaging step
/// passes to core's script. Each platform is its own job, with its own gate,
/// so a platform's runner is picked for that platform alone.
fn leg_label(job: &Yaml) -> Option<String> {
    steps(job)
        .into_iter()
        .find(|s| runs(s, PACKAGE))
        .and_then(|s| s.as_mapping_get("env"))
        .and_then(|e| e.as_mapping_get("LABEL"))
        .and_then(Yaml::as_str)
        .map(str::to_owned)
}

/// Whether a job runs only for a caller that sets the opt-in.
fn only_when_opted_in(job: &Yaml) -> bool {
    let cond = job
        .as_mapping_get("if")
        .and_then(Yaml::as_str)
        .unwrap_or("")
        .trim();
    cond == format!("inputs.{OPT_IN}") || cond == format!("${{{{ inputs.{OPT_IN} }}}}")
}

/// The runner-gate class a job's gate job picks, when the job takes its
/// runner from `needs.<job>-gate.outputs.runner`.
fn gate_class(jobs: &Yaml, job_name: &str) -> Option<String> {
    let job = jobs.as_mapping_get(job_name)?;
    let runs_on = job.as_mapping_get("runs-on").and_then(Yaml::as_str)?;
    let gate = format!("{job_name}-gate");
    if runs_on.trim() != format!("${{{{ needs.{gate}.outputs.runner }}}}") {
        return None;
    }
    let gate_job = jobs.as_mapping_get(&gate)?;
    steps(gate_job)
        .into_iter()
        .find_map(|s| s.as_mapping_get("run").and_then(Yaml::as_str))
        .and_then(|r| r.trim().strip_prefix("runner-gate pick "))
        .map(|c| c.trim().to_owned())
}

/// Everything wrong with `yaml` as the family's release-tarball workflow;
/// empty when nothing is.
fn gaps(yaml: &str) -> Vec<String> {
    let doc = load(yaml);
    let mut gaps = Vec::new();

    // Callable, and only callable: a tag push here must not run it against
    // this repository, which has no command-line tool to package.
    let on = doc.as_mapping_get("on").and_then(Yaml::as_mapping);
    let triggers: Vec<&str> = on
        .map(|m| m.keys().filter_map(Yaml::as_str).collect())
        .unwrap_or_default();
    if triggers != ["workflow_call"] {
        gaps.push(format!(
            "the workflow is triggered by {triggers:?}, not by workflow_call alone"
        ));
    }
    let inputs = on
        .and_then(|m| m.get(&Yaml::value_from_str("workflow_call")))
        .and_then(|c| c.as_mapping_get("inputs"));
    for input in INPUTS {
        let required = inputs
            .and_then(|i| i.as_mapping_get(input))
            .and_then(|i| i.as_mapping_get("required"))
            .and_then(Yaml::as_bool);
        if required != Some(true) {
            gaps.push(format!("input {input} is not declared required"));
        }
    }
    let opt_in = inputs.and_then(|i| i.as_mapping_get(OPT_IN));
    let off_by_default = opt_in.is_some_and(|i| {
        i.as_mapping_get("type").and_then(Yaml::as_str) == Some("boolean")
            && i.as_mapping_get("default").and_then(Yaml::as_bool) == Some(false)
            && i.as_mapping_get("required").and_then(Yaml::as_bool) != Some(true)
    });
    if !off_by_default {
        gaps.push(format!(
            "input {OPT_IN} is not an optional boolean that defaults to false"
        ));
    }

    for grant in write_grants(doc.as_mapping_get("permissions")) {
        gaps.push(format!(
            "the workflow-level permissions grant {grant}: write to every job"
        ));
    }

    let jobs_node = doc.as_mapping_get("jobs").expect("the workflow has jobs");
    let jobs = jobs_node
        .as_mapping()
        .expect("the workflow's jobs are a mapping");
    let mut packaging = Vec::new();
    let mut attaching = Vec::new();
    for (name, job) in jobs {
        let name = name.as_str().unwrap_or("?").to_owned();
        let steps = steps(job);
        for step in &steps {
            let u = uses(step);
            if !u.is_empty() && !u.starts_with("./") {
                let pin = u.split_once('@').map(|(_, p)| p).unwrap_or("");
                if !is_full_sha(pin) {
                    gaps.push(format!(
                        "job {name} uses {u}, which a moved tag can redirect; pin a full commit SHA"
                    ));
                }
            }
            // A caller's input is text: spliced into a script it is code.
            if let Some(run) = step.as_mapping_get("run").and_then(Yaml::as_str) {
                if run.contains("inputs.") && run.contains("${{") {
                    gaps.push(format!(
                        "job {name} expands an input inside a run script; pass it through env"
                    ));
                }
            }
            if u.starts_with("actions/upload-artifact@") {
                gaps.push(format!(
                    "job {name} uploads directly through actions/upload-artifact, not core's {UPLOAD}<sha>"
                ));
            }
            if commands(step)
                .iter()
                .any(|c| c.contains("scripts/package-cli.sh") && !c.contains(PACKAGE))
            {
                gaps.push(format!(
                    "job {name} runs a local scripts/package-cli.sh, not {PACKAGE}"
                ));
            }
            if commands(step)
                .iter()
                .any(|c| c.starts_with(ENSURE) && !c.starts_with(ENSURE_VIA))
            {
                gaps.push(format!(
                    "job {name} runs ci-ensure-packages.sh without --via sudo; the script never elevates on its own"
                ));
            }
            // The caller keeps no scripts/core.sh: the family runs core's
            // scripts in place (#212), so a step that reaches for the shim
            // fails on every caller with "No such file or directory".
            if commands(step).iter().any(|c| c.contains("scripts/core.sh")) {
                gaps.push(format!(
                    "job {name} runs scripts/core.sh, which no caller carries; run {PACKAGE}"
                ));
            } else if let Some(script) =
                commands(step).iter().flat_map(|c| caller_scripts(c)).next()
            {
                // Any of core's scripts, not only package-cli.sh: a caller
                // carries none of them, so `bash scripts/x.sh` fails there
                // with "No such file or directory", while this repository,
                // which has every one, never sees it.
                gaps.push(format!(
                    "job {name} runs {script} from the caller's checkout, which carries none of core's scripts; run ../rust-fs-core/{script}"
                ));
            }
        }
        if steps.iter().any(|s| runs(s, PACKAGE)) {
            packaging.push(name.clone());
        }
        if steps.iter().any(|s| uses(s).starts_with(ATTEST)) {
            attaching.push(name);
        }
    }

    let platforms = LABELS.len() + WINDOWS.len();
    if packaging.len() != platforms {
        gaps.push(format!(
            "{} jobs run `{PACKAGE}`, not one per platform ({platforms}): {packaging:?}",
            packaging.len()
        ));
    }
    if attaching.len() != 1 {
        gaps.push(format!(
            "{} jobs use {ATTEST}<sha>, not one: {attaching:?}",
            attaching.len()
        ));
    }

    for (name, job) in jobs {
        let name = name.as_str().unwrap_or("?");
        let granted = write_grants(job.as_mapping_get("permissions"));
        if !attaching.iter().any(|a| a == name) {
            for grant in granted {
                gaps.push(format!(
                    "job {name} attests nothing but holds {grant}: write"
                ));
            }
        }
    }

    let (Some(_), Some(attach)) = (packaging.first(), attaching.first()) else {
        return gaps;
    };
    let attach_job = jobs_node.as_mapping_get(attach).expect("named job");
    if packaging.iter().any(|p| p == attach) {
        gaps.push(format!(
            "job {attach} both builds and attests, so the build holds the release's grants"
        ));
        return gaps;
    }

    let want: BTreeSet<String> = LABELS.iter().map(|l| (*l).to_owned()).collect();
    let mut off = BTreeSet::new();
    let mut on = BTreeSet::new();
    for pack in &packaging {
        let pack_job = jobs_node.as_mapping_get(pack).expect("named job");
        let Some(label) = leg_label(pack_job) else {
            gaps.push(format!("job {pack} passes no LABEL to {PACKAGE}"));
            continue;
        };
        on.insert(label.clone());
        if !only_when_opted_in(pack_job) {
            off.insert(label.clone());
        }
        // Its own gate, picking the class of that platform's native runner.
        let class = CLASSES.iter().find(|(l, _)| *l == label).map(|(_, c)| *c);
        if gate_class(jobs_node, pack).as_deref() != class {
            gaps.push(format!(
                "job {pack} does not take its runner from its own gate job, picking {class:?}"
            ));
        }
        let pack_steps = steps(pack_job);
        let packs_at = pack_steps
            .iter()
            .position(|s| runs(s, PACKAGE))
            .expect("found above");
        if !pack_steps[..packs_at]
            .iter()
            .any(|s| runs(s, "cargo build --release --locked"))
        {
            gaps.push(format!(
                "job {pack} packages before any `cargo build --release --locked`"
            ));
        }
        if !pack_steps[packs_at + 1..]
            .iter()
            .any(|s| uses(s).starts_with(UPLOAD))
        {
            gaps.push(format!(
                "job {pack} does not hand its tarball on as an artifact"
            ));
        }
        if !needs(attach_job).iter().any(|n| n == pack) {
            gaps.push(format!(
                "job {attach} does not need {pack}, so it can attach before every leg passed"
            ));
        }
    }
    if off != want {
        gaps.push(format!(
            "the jobs package for {off:?}, not every platform the family ships {want:?}"
        ));
    }
    // With the opt-in set: the same legs, plus each Windows one, and
    // nothing else.
    let mut want_on = want.clone();
    want_on.extend(WINDOWS.iter().map(|(l, _)| (*l).to_owned()));
    if on != want_on {
        gaps.push(format!(
            "the jobs package for {on:?} when {OPT_IN} is set, not {want_on:?}"
        ));
    }
    let attach_steps = steps(attach_job);
    let at = attach_steps
        .iter()
        .position(|s| uses(s).starts_with(ATTEST))
        .expect("found above");
    if !attach_steps[..at]
        .iter()
        .any(|s| uses(s).starts_with("actions/download-artifact@"))
    {
        gaps.push(format!(
            "job {attach} attests before collecting the legs' tarballs"
        ));
    }
    // One asset per leg that ran: the count follows the opt-in, so a
    // release can never carry the Windows assets without the others, nor
    // the others with a Windows leg missing.
    let count = format!(
        "${{{{ inputs.{OPT_IN} && {} || {} }}}}",
        LABELS.len() + WINDOWS.len(),
        LABELS.len()
    );
    if !attach_steps[..at].iter().any(|s| {
        s.as_mapping_get("env")
            .and_then(|e| e.as_mapping_get("EXPECTED"))
            .and_then(Yaml::as_str)
            == Some(count.as_str())
            && commands(s).iter().any(|c| c.contains("-ne \"$EXPECTED\""))
    }) {
        gaps.push(format!(
            "job {attach} does not refuse a set of assets other than one per leg (EXPECTED: {count})"
        ));
    }
    // dist/ holds the legs' assets and nothing else, a .tar.gz or a .zip
    // each: attesting and uploading all of it attests and uploads them all.
    let subject = attach_steps[at]
        .as_mapping_get("with")
        .and_then(|w| w.as_mapping_get("subject-path"))
        .and_then(Yaml::as_str)
        .unwrap_or("");
    if subject != "dist/*" {
        gaps.push(format!(
            "job {attach} attests {subject:?}, not every asset in dist/*"
        ));
    }
    if !attach_steps[at + 1..].iter().any(|s| {
        commands(s)
            .iter()
            .any(|c| c.starts_with("gh release upload") && c.contains(" dist/* "))
    }) {
        gaps.push(format!(
            "job {attach} does not attach every attested asset in dist/* to the GitHub release"
        ));
    }
    let granted = write_grants(attach_job.as_mapping_get("permissions"));
    for grant in GRANTS {
        if !granted.iter().any(|g| g == grant) {
            gaps.push(format!("job {attach} attests without {grant}: write"));
        }
    }
    gaps
}

#[test]
fn the_release_cli_workflow_packages_attests_and_attaches_from_one_place() {
    let gaps = gaps(&workflow());
    assert!(
        gaps.is_empty(),
        "{WORKFLOW} must be callable only, package every platform through \
         core's package-cli.sh in place, and attest and attach from the one privileged job: {gaps:#?}"
    );
}

/// The reader answers for the inputs it is meant to catch, and not for
/// the ones it is not.
#[test]
fn the_reader_discriminates() {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    // One job per platform, each with its own gate, as the workflow writes
    // them. The Windows ones run only for a caller that sets the opt-in.
    let package = |label: &str, class: &str, windows: bool| {
        let cond = if windows {
            "    if: inputs.windows\n"
        } else {
            ""
        };
        let gate_cond = if windows {
            "    if: inputs.windows\n"
        } else {
            ""
        };
        r#"  package-@L@-gate:
@GC@    runs-on: antimatter-vps-gate
    steps:
      - id: pick
        run: runner-gate pick @C@
  package-@L@:
    needs: [package-@L@-gate]
@JC@    runs-on: ${{ needs.package-@L@-gate.outputs.runner }}
    permissions:
      contents: read
    steps:
      - uses: actions/checkout@SHA # v5
      - run: bash ../rust-fs-core/scripts/ci-ensure-packages.sh --via sudo build-essential
      - env:
          T: ${{ inputs.toolchain }}
        run: echo "$T"
      - run: cargo build --release --locked --features cli --bin x
      - env:
          LABEL: @L@
        run: bash ../rust-fs-core/scripts/package-cli.sh 1 "$LABEL"
      - uses: antimatter-studios/rust-fs-core/.github/actions/upload-artifact@SHA
"#
        .replace("@L@", label)
        .replace("@C@", class)
        .replace("@GC@", gate_cond)
        .replace("@JC@", cond)
    };
    let packages = format!(
        "{}{}{}{}{}",
        package("darwin-arm64", "macos-arm64", false),
        package("linux-x86_64", "linux-x64", false),
        package("linux-arm64", "linux-arm64", false),
        package("windows-x86_64", "windows-x64", true),
        package("windows-arm64", "windows-arm64", true),
    );
    let good = r#"on:
  workflow_call:
    inputs:
      core-ref:
        required: true
        type: string
      toolchain:
        required: true
        type: string
      windows:
        required: false
        type: boolean
        default: false
permissions: {}
jobs:
@PACKAGES@  attach:
    needs: [package-darwin-arm64, package-linux-x86_64, package-linux-arm64, package-windows-x86_64, package-windows-arm64]
    permissions:
      id-token: write
      attestations: write
      contents: write
    steps:
      - uses: actions/download-artifact@SHA # v4
      - env:
          EXPECTED: ${{ inputs.windows && 5 || 3 }}
        run: |
          if [ "${#a[@]}" -ne "$EXPECTED" ]; then exit 1; fi
      - uses: ATTESTSHA # v4.2.2
        with:
          subject-path: dist/*
      - run: gh release upload "$GITHUB_REF_NAME" dist/* --clobber
"#
    .replace("@PACKAGES@", &packages)
    .replace("ATTEST", ATTEST)
    .replace("SHA", sha);
    assert_eq!(gaps(&good), Vec::<String>::new(), "{good}");

    let expect = |yaml: String, want: &str| {
        let gaps = gaps(&yaml);
        assert!(
            gaps.iter().any(|g| g.contains(want)),
            "expected a gap mentioning {want:?}, got {gaps:#?} for\n{yaml}"
        );
    };
    // Triggered by a tag push too.
    expect(
        good.replace("on:\n", "on:\n  push:\n    tags: ['v*']\n"),
        "not by workflow_call alone",
    );
    // An input not required.
    expect(
        good.replace(
            "toolchain:\n        required: true",
            "toolchain:\n        required: false",
        ),
        "input toolchain is not declared required",
    );
    // Pinned to a tag.
    expect(
        good.replacen(
            &format!("upload-artifact@{sha}"),
            "upload-artifact@v0.8.0",
            1,
        ),
        "pin a full commit SHA",
    );
    // Uploaded directly, not through the action that waits for the service.
    expect(
        good.replacen(
            &format!("{UPLOAD}{sha}"),
            &format!("actions/upload-artifact@{sha}"),
            1,
        ),
        "uploads directly through actions/upload-artifact",
    );
    // An input spliced into a script.
    expect(
        good.replace(
            "run: cargo build --release --locked --features cli --bin x",
            "run: cargo build --release --locked --features cli --bin ${{ inputs.toolchain }}",
        ),
        "expands an input inside a run script",
    );
    // A local copy of the script.
    expect(
        good.replace(
            "bash ../rust-fs-core/scripts/package-cli.sh 1 \"$LABEL\"",
            "scripts/package-cli.sh 1 \"$LABEL\"",
        ),
        "jobs run `bash ../rust-fs-core/scripts/package-cli.sh`, not one",
    );
    // The shim no caller carries.
    expect(
        good.replace(
            "bash ../rust-fs-core/scripts/package-cli.sh 1 \"$LABEL\"",
            "bash scripts/core.sh package-cli 1 \"$LABEL\"",
        ),
        "runs scripts/core.sh, which no caller carries",
    );
    expect(
        good.replace(
            "      - uses: antimatter-studios/rust-fs-core/.github/actions/upload-artifact",
            "      - run: scripts/package-cli.sh 1 l\n      - uses: antimatter-studios/rust-fs-core/.github/actions/upload-artifact",
        ),
        "runs a local scripts/package-cli.sh",
    );
    // Any of core's scripts run from the caller's checkout, which has none:
    // the package setup did this, and only a release in another repository
    // would have shown it.
    expect(
        good.replace(
            "bash ../rust-fs-core/scripts/ci-ensure-packages.sh",
            "bash scripts/ci-ensure-packages.sh",
        ),
        "runs scripts/ci-ensure-packages.sh from the caller's checkout",
    );
    expect(
        good.replace(
            "bash ../rust-fs-core/scripts/ci-ensure-packages.sh",
            "bash ./scripts/ci-ensure-packages.sh",
        ),
        "runs scripts/ci-ensure-packages.sh from the caller's checkout",
    );
    // The toolchain installed as the runner's user: the script takes the
    // privilege prefix from its caller and never elevates itself (#598).
    expect(
        good.replace(
            "ci-ensure-packages.sh --via sudo build-essential",
            "ci-ensure-packages.sh build-essential",
        ),
        "runs ci-ensure-packages.sh without --via sudo",
    );
    // A platform dropped.
    expect(
        good.replace("LABEL: darwin-arm64", "LABEL: darwin-x"),
        "not every platform the family ships",
    );
    // Packaged before building, or never handed on.
    expect(
        good.replace(
            "      - run: cargo build --release --locked --features cli --bin x\n",
            "",
        ),
        "packages before any `cargo build --release --locked`",
    );
    expect(
        good.replace(&format!("      - uses: {UPLOAD}{sha}\n"), ""),
        "does not hand its tarball on",
    );
    // Attaching without waiting for the legs.
    expect(
        good.replace(
            "needs: [package-darwin-arm64, package-linux-x86_64,",
            "needs: [package-linux-x86_64,",
        ),
        "does not need package-darwin-arm64",
    );
    // No count of the tarballs, or the wrong one.
    expect(
        good.replace("&& 5 || 3", "&& 3 || 3"),
        "one per leg (EXPECTED: ${{ inputs.windows && 5 || 3 }})",
    );
    expect(good.replace("-ne \"$EXPECTED\"", "-ne 2"), "one per leg");
    // The opt-in missing, required, or on by default.
    expect(
        good.replace("      windows:\n        required: false\n        type: boolean\n        default: false\n", ""),
        "input windows is not an optional boolean that defaults to false",
    );
    expect(
        good.replace("default: false", "default: true"),
        "input windows is not an optional boolean that defaults to false",
    );
    expect(
        good.replace("required: false", "required: true"),
        "input windows is not an optional boolean that defaults to false",
    );
    // A Windows leg dropped, on the wrong runner, or run for a caller that
    // did not ask.
    expect(
        good.replace("LABEL: windows-arm64", "LABEL: windows-arm"),
        "when windows is set",
    );
    expect(
        good.replace(
            "runner-gate pick windows-arm64",
            "runner-gate pick windows-x64",
        ),
        "does not take its runner from its own gate job",
    );
    expect(
        good.replace("    if: inputs.windows\n", ""),
        "not every platform the family ships",
    );
    // Each grant dropped in turn.
    for grant in GRANTS {
        expect(
            good.replace(&format!("      {grant}: write\n"), ""),
            &format!("attests without {grant}: write"),
        );
    }
    // A grant hoisted to the whole workflow, or given to the build.
    expect(
        good.replace("permissions: {}\n", "permissions: write-all\n"),
        "workflow-level permissions grant attestations",
    );
    expect(
        good.replace("      contents: read\n", "      contents: write\n"),
        "attests nothing but holds contents: write",
    );
    // Attesting the wrong thing, or not attaching it.
    expect(
        good.replace("subject-path: dist/*", "subject-path: dist/*.tar.gz"),
        "not every asset in dist/*",
    );
    expect(
        good.replace("gh release upload", "echo gh-release-upload"),
        "does not attach every attested asset",
    );
    // The attest step gone, or only named in a comment.
    expect(
        good.replace(
            &format!("      - uses: {ATTEST}{sha} # v4.2.2\n        with:\n          subject-path: dist/*\n"),
            "      # uses: actions/attest-build-provenance\n",
        ),
        "jobs use actions/attest-build-provenance@<sha>, not one",
    );
}

/// A Windows leg links the C runtime into the binary, or the binary does not
/// start on a Windows install without the Visual C++ runtime (#411).
#[test]
fn a_windows_leg_links_the_c_runtime_statically() {
    let workflow = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/release-cli.yml"),
    )
    .unwrap();
    let build = workflow
        .split("- name: build the multi-call binary")
        .nth(1)
        .expect("the workflow has a build step")
        .split("- name:")
        .next()
        .unwrap();
    assert!(
        build.contains(
            "RUSTFLAGS: ${{ runner.os == 'Windows' && '-C target-feature=+crt-static' || '' }}"
        ),
        "the build step does not link the C runtime statically on Windows:\n{build}"
    );
}

/// What a caller whose tags are the version (docs/release-by-tag.md, #452)
/// needs from every packaging leg, or "" when the leg has it all: the tag's
/// version written into the checkout before the build, so the binary answers
/// `--version` with the tag and not the placeholder, and the release notes
/// taken from the tagged pull request's fragment, not a CHANGELOG section the
/// repository never gathers.
fn tag_version_gaps(yaml: &str) -> Vec<String> {
    let doc = load(yaml);
    let mut gaps = Vec::new();
    let input = doc
        .as_mapping_get("on")
        .and_then(|o| o.as_mapping_get("workflow_call"))
        .and_then(|c| c.as_mapping_get("inputs"))
        .and_then(|i| i.as_mapping_get(TAG_IS_VERSION));
    let off_by_default = input.is_some_and(|i| {
        i.as_mapping_get("type").and_then(Yaml::as_str) == Some("boolean")
            && i.as_mapping_get("default").and_then(Yaml::as_bool) == Some(false)
            && i.as_mapping_get("required").and_then(Yaml::as_bool) != Some(true)
    });
    if !off_by_default {
        gaps.push(format!(
            "input {TAG_IS_VERSION} is not an optional boolean that defaults to false"
        ));
    }
    let opted_in = format!("inputs.{TAG_IS_VERSION}");
    let condition = |step: &Yaml| -> String {
        step.as_mapping_get("if")
            .and_then(Yaml::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let jobs = doc.as_mapping_get("jobs").and_then(Yaml::as_mapping);
    for (name, job) in jobs.into_iter().flatten() {
        let name = name.as_str().unwrap_or("?");
        let steps = steps(job);
        let Some(build) = steps
            .iter()
            .position(|s| runs(s, "cargo build --release --locked"))
        else {
            continue;
        };
        let sets = steps[..build]
            .iter()
            .position(|s| runs(s, SET_VERSION) && condition(s) == opted_in);
        if sets.is_none() {
            gaps.push(format!(
                "job {name} does not run `{SET_VERSION} \"$GITHUB_REF_NAME\"` before its build when {opted_in} is set"
            ));
        }
        // The parent of the tagged commit, which release-notes.sh compares with.
        let depth = steps
            .first()
            .and_then(|s| s.as_mapping_get("with"))
            .and_then(|w| w.as_mapping_get("fetch-depth"))
            .and_then(Yaml::as_str);
        if depth != Some(DEPTH) {
            gaps.push(format!(
                "job {name} checks out fetch-depth {depth:?}, not {DEPTH}: release-notes.sh needs the tag's parent"
            ));
        }
        for step in &steps[..build] {
            let uses_changelog = uses(step).contains("/changelog-notes@");
            if uses_changelog && !condition(step).contains(&format!("!{opted_in}")) {
                gaps.push(format!(
                    "job {name} reads the CHANGELOG section even when {opted_in} is set, so a tag the CHANGELOG never names stops there"
                ));
            }
            let writes_notes = runs(step, NOTES)
                && commands(step)
                    .iter()
                    .any(|c| c.contains("notes/release-notes.md"));
            if writes_notes && !condition(step).contains(&opted_in) {
                gaps.push(format!(
                    "job {name} writes the fragment notes without {opted_in}"
                ));
            }
        }
        let has_changelog = steps[..build]
            .iter()
            .any(|s| uses(s).contains("/changelog-notes@"));
        let has_notes = steps[..build].iter().any(|s| {
            runs(s, NOTES)
                && commands(s)
                    .iter()
                    .any(|c| c.contains("notes/release-notes.md"))
        });
        if has_changelog && !has_notes {
            gaps.push(format!(
                "job {name} writes notes/release-notes.md from the CHANGELOG but never from `{NOTES}` when {opted_in} is set"
            ));
        }
        // The attach job waits for the `release-notes` artifact, so a job
        // that uploads it must write the fragment notes first: an upload
        // before the fragment step fails on a missing file when the tag is
        // the version, and no asset (including linux-arm64) attaches.
        let uploads_notes = |step: &Yaml| {
            uses(step).starts_with(UPLOAD)
                && step
                    .as_mapping_get("with")
                    .and_then(|w| w.as_mapping_get("name"))
                    .and_then(Yaml::as_str)
                    == Some("release-notes")
        };
        for (at, step) in steps[..build].iter().enumerate() {
            if uploads_notes(step) {
                let wrote_before = steps[..at].iter().any(|s| {
                    runs(s, NOTES)
                        && commands(s)
                            .iter()
                            .any(|c| c.contains("notes/release-notes.md"))
                });
                if !wrote_before {
                    gaps.push(format!(
                        "job {name} uploads the release notes before `{NOTES}` writes them when {opted_in} is set"
                    ));
                }
            }
        }
    }
    gaps
}

const TAG_IS_VERSION: &str = "version-from-tag";
const SET_VERSION: &str = "bash ../rust-fs-core/scripts/release-set-version.sh";
const NOTES: &str = "bash ../rust-fs-core/scripts/release-notes.sh";
const DEPTH: &str = "${{ inputs.version-from-tag && 2 || 1 }}";

#[test]
fn a_caller_whose_tags_are_the_version_releases_the_tag_and_its_fragment() {
    let gaps = tag_version_gaps(&workflow());
    assert!(gaps.is_empty(), "release-cli.yml:\n  {}", gaps.join("\n  "));
}

#[test]
fn the_tag_version_reader_discriminates() {
    let good = workflow();
    assert!(tag_version_gaps(&good).is_empty());
    let expect = |yaml: String, gap: &str| {
        let found = tag_version_gaps(&yaml);
        assert!(
            found.iter().any(|g| g.contains(gap)),
            "expected a gap containing {gap:?}, got {found:?}"
        );
    };
    expect(
        good.replace("      version-from-tag:\n", "      version-from-tag-off:\n"),
        "input version-from-tag is not an optional boolean",
    );
    expect(
        good.replacen(
            "bash ../rust-fs-core/scripts/release-set-version.sh",
            "true ../rust-fs-core/scripts/release-set-version.sh",
            1,
        ),
        "before its build when inputs.version-from-tag is set",
    );
    expect(
        good.replacen(DEPTH, "1", 1),
        "release-notes.sh needs the tag's parent",
    );
    expect(
        good.replacen(" && !inputs.version-from-tag", "", 1),
        "reads the CHANGELOG section even when",
    );
    expect(
        good.replacen(
            "bash ../rust-fs-core/scripts/release-notes.sh",
            "true ../rust-fs-core/scripts/release-notes.sh",
            1,
        ),
        "but never from `bash ../rust-fs-core/scripts/release-notes.sh`",
    );
    // The release-notes artifact uploaded before the tag-version fragment
    // step writes it: the upload fails on a missing file, so no release
    // attaches any leg, linux-arm64 included.
    let upload_at = good
        .find("      - name: keep the notes for the attach job\n")
        .expect("the notes upload step");
    let upload_end = upload_at
        + good[upload_at..]
            .find("\n\n")
            .expect("the upload step ends")
        + 1;
    let upload = &good[upload_at..upload_end];
    let notes_at = good
        .find("      - name: the tag is the version, and its fragment the notes\n")
        .expect("the fragment notes step");
    let moved = format!(
        "{}{}{}",
        &good[..notes_at],
        upload,
        &good[notes_at..upload_at]
    );
    expect(moved, "uploads the release notes before");
}
