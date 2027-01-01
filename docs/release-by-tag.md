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
| `features-publish.sh [COMMIT]` | the features page: COMMIT's `features.d/` fragments applied to the frozen `docs/features.md`, each `Unreleased (#N)` mapped to the tag on pull request N's commit |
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
with that token does.

### The token that pushes the tag needs the `workflows` permission

GitHub refuses a ref update from a token without the `workflows` permission when
the commit the ref reaches has changed any file under `.github/workflows/`
relative to the remote. The job's own `GITHUB_TOKEN` is the GitHub Actions app's
installation token and has no `workflows` permission -- a workflow's
`permissions:` map has no `workflows` key -- so in a repository that has ever
changed a workflow the tag push is rejected with:

```
refusing to allow a GitHub App to create or update workflow `.github/workflows/...` without `workflows` permission
```

This is the owner/environment half of the flow, not a script setting: the
token that pushes the tags must be a GitHub App installation token whose app
has **Workflows: Read and write** (mint it with `actions/create-github-app-token`
and give it `permission-workflows: write`, plus `contents: write` and
`actions: write` for the tag push and `gh workflow run`), or a classic personal
access token with the `workflow` scope. Pass it to `release-tag.sh` as both
`GH_TOKEN` and the git `http.https://github.com/.extraheader` credential.
`release-tag.sh` names the missing permission when GitHub returns that refusal.

## Changes in an adopting repository

1. `release.yml`: add `workflow_dispatch` to its triggers, and refuse a run
   whose ref is not a `vX.Y.Z` tag.
2. `release.yml`: replace the step that compares the tag with `Cargo.toml` with
   `release-set-version.sh "$GITHUB_REF_NAME"`, in every job that builds,
   packages or publishes, **before** that job reads the version. Pass
   `--allow-dirty` to `cargo package` and `cargo publish`.
3. `release.yml` or the workflow that owns the pages: take the release body
   from `release-notes.sh` instead of the `CHANGELOG.md` section, and publish
   `changelog-publish.sh`'s output and `features-publish.sh`'s output as the
   generated changelog and features page, linking them from the README. Both
   write to standard output and change nothing, so the committed `CHANGELOG.md`
   and `docs/features.md` stay frozen; `changelog.d/` and `features.d/`
   fragments are never gathered or deleted.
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

## The features page

`features-publish.sh [COMMIT]` prints `docs/features.md` as of COMMIT. It
applies every fragment in COMMIT's `features.d/` to COMMIT's frozen page in
file-name order, using the same parser and rules as `features-gather.sh`, and
replaces each `Unreleased (#N)` in a Since cell with the version of the
`vX.Y.Z` tag on pull request N's first-parent commit. A pull request whose
commit carries no version tag (a `ci:`, `docs:` or `test:` title) stays
`Unreleased (#N)`; an `Unreleased` without a pull request number, or naming a
pull request whose commit is not in COMMIT's history, is refused. It writes to
standard output and never edits the committed page or deletes a fragment.

`features-check.sh` still keeps the fragments applicable and the frozen page
free of its own `Unreleased` rows. `features-gather.sh` remains the release
step for a repository that has not adopted tag-versioned releases.

## Not built yet

- The shared block of `AGENTS.md` still describes gathered releases.
- A sibling that depends on a repository with a placeholder version has to run
  `release-set-version.sh` on its checkout of it.
- A pull request titled neither `feat:` nor `fix:` that carries a fragment
  appears in no release's notes.
