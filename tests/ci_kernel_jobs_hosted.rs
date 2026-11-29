//! The jobs that load kernel modules never run on a self-hosted runner.
//!
//! `test / ubuntu-latest` and `coverage` install ZFS and run
//! `sudo modprobe zfs`. The self-hosted VPS runners have no `modprobe`
//! (kmod), and a container-based runner cannot load modules on the host
//! anyway. Run 44712622276 failed with `sudo: modprobe: command not found`
//! and dropped a stack out of the merge queue (#471).
//!
//! The runner gate hands a job a runner by its `runner-gate pick` label.
//! A KVM label is a request for a module-capable runner, and no such
//! runner exists yet, so the gate must not be asked for one. Each module
//! job therefore has a literal `runs-on: ubuntu-24.04` and depends on no
//! gate job.
//!
//! This parses the workflow rather than scanning its text, as
//! `tests/ci_acknowledges_the_privilege_gap.rs` does: a line scan cannot
//! tell which job a `runs-on:` belongs to.

use saphyr::{LoadableYamlNode, Yaml};
use std::path::PathBuf;

/// Jobs whose steps load kernel modules.
const MODULE_JOBS: &[&str] = &["test-linux", "coverage"];

fn ci_yml_text() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(".github")
        .join("workflows")
        .join("ci.yml");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

fn parse(text: &str) -> Yaml<'_> {
    Yaml::load_from_str(text)
        .unwrap_or_else(|e| panic!("ci.yml is not valid YAML: {e}"))
        .into_iter()
        .next()
        .expect("ci.yml must contain a document")
}

/// The value of `name` in a YAML mapping, or `None`.
fn field<'a, 'b>(node: &'a Yaml<'b>, name: &str) -> Option<&'a Yaml<'b>> {
    node.as_mapping()?
        .iter()
        .find(|(key, _)| key.as_str() == Some(name))
        .map(|(_, value)| value)
}

/// Every job name in the workflow, with its mapping.
fn jobs<'a, 'b>(doc: &'a Yaml<'b>) -> Vec<(String, Yaml<'b>)> {
    let jobs = field(doc, "jobs")
        .and_then(|j| j.as_mapping())
        .expect("ci.yml must declare jobs");
    jobs.iter()
        .map(|(name, job)| {
            (
                name.as_str().unwrap_or("<unnamed>").to_string(),
                job.clone(),
            )
        })
        .collect()
}

/// The job-level `needs:` of a job, as names.
fn needs_of(job: &Yaml<'_>) -> Vec<String> {
    match field(job, "needs") {
        Some(n) => match n.as_sequence() {
            Some(seq) => seq
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            None => n.as_str().map(|s| vec![s.to_string()]).unwrap_or_default(),
        },
        None => Vec::new(),
    }
}

#[test]
fn module_jobs_run_on_the_hosted_runner_literally() {
    let text = ci_yml_text();
    let doc = parse(&text);
    let all = jobs(&doc);
    for name in MODULE_JOBS {
        let (_, job) = all
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("ci.yml has no job `{name}`"));
        let runs_on = field(job, "runs-on").and_then(|r| r.as_str());
        assert_eq!(
            runs_on,
            Some("ubuntu-24.04"),
            "job `{name}` loads kernel modules, so its runs-on must be the literal \
             `ubuntu-24.04`, not a runner from the gate (#471)"
        );
    }
}

#[test]
fn module_jobs_depend_on_no_runner_gate() {
    let text = ci_yml_text();
    let doc = parse(&text);
    let all = jobs(&doc);
    for name in MODULE_JOBS {
        let (_, job) = all
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("ci.yml has no job `{name}`"));
        for dep in needs_of(job) {
            assert!(
                !dep.ends_with("-gate"),
                "job `{name}` needs gate job `{dep}`; a module-loading job must not \
                 take a runner from the runner gate (#471)"
            );
        }
    }
}

#[test]
fn no_gate_asks_for_a_kvm_runner() {
    // A KVM pick is a request for a module-capable runner. None is
    // registered, so a gate that asks for one can only reach the VPS.
    let text = ci_yml_text();
    assert!(
        !text.contains("linux-x64-kvm"),
        "ci.yml asks the runner gate for `linux-x64-kvm`; no module-capable \
         runner exists, so module jobs must run on `ubuntu-24.04` (#471)"
    );
}
