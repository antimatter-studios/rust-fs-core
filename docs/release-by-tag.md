# Releases versioned by tags

The design is [#452](https://github.com/antimatter-studios/rust-fs-core/issues/452):
every merged `feat:` or `fix:` pull request is a release, the version is a
`vX.Y.Z` tag on that pull request's own squash commit, and `main` takes no
release commit. The owner decided on family-wide adoption. **No repository has
adopted it yet, and no run has proven it.** Until a repository adopts it, its
release flow does not change.

## The scripts

All run in place from the rust-fs-core checkout, against the repository they are
run from, with the full history and the tags fetched (`fetch-depth: 0`).

| Script | What it does |
|---|---|
| `release-version.sh next TITLE` | the version a title releases (`feat` minor, `fix` patch), or `none` |
| `release-tag.sh [COMMIT]` | tags every unreleased `feat:`/`fix:` commit and starts `release.yml` for each tag; reports the others in the job summary |
| `release-set-version.sh VERSION` | writes the version into `Cargo.toml` and `Cargo.lock` of the CI checkout |
| `release-notes.sh TAG` | the changelog fragment of the pull request the tag is on |
| `changelog-publish.sh [COMMIT]` | the full changelog: generated sections, then the frozen `CHANGELOG.md` |
| `semver-check.sh` with `SEMVER_CHECK_PR_TITLE` | checks the bump the title releases, not `Cargo.toml`'s version |

## The workflow after a merge

```yaml
name: release-on-merge
on:
  push:
    branches: [main]
permissions:
  contents: read
concurrency:
  group: release-on-merge
  cancel-in-progress: false
jobs:
  tag:
    runs-on: ubuntu-24.04
    permissions:
      contents: write # push the tag
      actions: write # start release.yml
    steps:
      - uses: actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09 # v5.1.0
        with:
          fetch-depth: 0
      # Check out rust-fs-core beside the repository, as ci.yml does.
      - env:
          GH_TOKEN: ${{ github.token }}
        run: bash ../rust-fs-core/scripts/release-tag.sh "$GITHUB_SHA"
```

A tag pushed with `GITHUB_TOKEN` starts no workflow; a `workflow_dispatch` made
with that token does. No other credential is needed.

## Changes in an adopting repository

1. `release.yml`: add `workflow_dispatch` to its triggers, and refuse a run
   whose ref is not a `vX.Y.Z` tag.
2. `release.yml`: replace the step that compares the tag with `Cargo.toml` with
   `release-set-version.sh "$GITHUB_REF_NAME"`, in every job that builds,
   packages or publishes, **before** that job reads the version. Pass
   `--allow-dirty` to `cargo package` and `cargo publish`.
3. `release.yml`: take the release body from `release-notes.sh` instead of the
   `CHANGELOG.md` section, and publish `changelog-publish.sh`'s output.
   The `cli` job that calls `release-cli.yml` passes `version-from-tag: true`
   (with a `core-ref` that carries it): each packaging leg then writes the
   tag's version into its checkout before the build, and the release body is
   `release-notes.sh`'s fragment, not a `CHANGELOG.md` section.
4. `ci.yml`: fetch the tags in the semver job and set `SEMVER_CHECK_PR_TITLE`.
   A merge-queue run has no pull request in its event, so take the title from
   the head commit's subject there.
5. Put a pointer to the published changelog at the top of `CHANGELOG.md`, and
   set `Cargo.toml`'s version to the placeholder.
6. Check the `release` environment's rules, and that crates.io trusted
   publishing accepts a dispatched run.

## Not built yet

- The features page: `features-check.sh` and `features-gather.sh` still assume
  that a release gathers `features.d/`, and refuse two fragments that write one
  row.
- The shared block of `AGENTS.md` still describes gathered releases.
- A sibling that depends on a repository with a placeholder version has to run
  `release-set-version.sh` on its checkout of it.
- A pull request titled neither `feat:` nor `fix:` that carries a fragment
  appears in no release's notes.
