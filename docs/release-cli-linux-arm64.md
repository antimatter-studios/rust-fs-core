# The linux-arm64 release-cli leg

`release-cli.yml` ships every driver's command-line tools for Linux on ARM64
alongside its darwin-arm64 and linux-x86_64 tarballs. The owner decision is
recorded in [#621](https://github.com/antimatter-studios/rust-fs-core/issues/621)
under the release contract in
[#618](https://github.com/antimatter-studios/rust-fs-core/issues/618). Nothing
about the leg is optional: it runs on every caller release with no input set.

## What the workflow does

- `package-linux-arm64-gate` asks the runner gate for the `linux-arm64` class,
  and `package-linux-arm64` runs on the native arm64 runner it picks, beside
  the linux-x86_64 pair.
- The leg builds the multi-call binary as a release, then runs
  `scripts/package-cli.sh <version> linux-arm64` from the sibling
  rust-fs-core checkout. The script unpacks the tarball it just wrote and runs
  every packaged name's `--help` and `--version` on that arm64 runner before
  the tarball is accepted. A binary that was never executed is not kept.
- The asset is `<repo>-<version>-linux-arm64.tar.gz`, checksummed in the job
  summary and uploaded as the `cli-linux-arm64` artifact.
- `attach-gate` and `attach` require the linux-arm64 package job. `attach`
  holds every leg's tarball to one release, produces the same build-provenance
  attestation for each platform, and expects three assets (or five with the
  opt-in `windows` input).

The red-first guard is in `tests/release_cli_workflow.rs`; it parses the
workflow and expects the linux-arm64 label, runner class, package job, and
attach dependency.

## Verifying a release at runtime

Resolve the newest versions and assets when verifying rather than pinning an
external version in a script or a document:

```sh
# The newest core release and whether its tag carries the leg.
tag="$(gh release view -R antimatter-studios/rust-fs-core --json tagName --jq .tagName)"
git fetch --quiet origin "refs/tags/$tag:refs/tags/$tag"
git show "$tag:.github/workflows/release-cli.yml" | grep -n 'package-linux-arm64'

# A caller's newest release and its linux-arm64 tarball.
gh release view -R antimatter-studios/rust-fs-ext4 --json tagName,assets \
  --jq '.tagName, (.assets[] | select(.name | endswith("-linux-arm64.tar.gz")) | .name)'
```

Download the linux-arm64 asset from the resolved release, verify it with the
signer workflow `antimatter-studios/rust-fs-core/.github/workflows/release-cli.yml`
through `gh attestation verify`, and check the unpacked binary reports an
aarch64 ELF. The workflow test is narrow enough to run on its own:

```sh
cargo test -j2 --locked --features cli --test main release_cli_workflow::
```

The shell guard `tests/scripts/test-release-cli-publishes-last.sh` covers the
attach ordering that keeps an unattested or missing leg from publishing.
