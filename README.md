# rust-fs-core

Published on crates.io as **`rust-fs-core`** (the repository's name) and
imported as `fs_core`. Up to 0.2.24 it was published as `am-fs-core`.

Pure-Rust block-device framework. The shared substrate every filesystem
driver and disk-image reader plugs into.

## What it gives you

- `BlockRead` — read-only random-access block device (`read_at` + `size_bytes`)
- `BlockDevice: BlockRead` — adds optional `write_at` / `flush` /
  `is_writable`, and `set_len` / `can_grow` for the devices that can change
  their own length
- `FileDevice` — backed by a regular file, optional read-only; the one device
  here that can grow, when it is open read-write on a regular file
- `CallbackDevice` — backed by host-process-owned callbacks (FFI from
  Swift / Go / C++)
- `CachingDevice` — LRU read-cache decorator over a `BlockRead`, and over a
  `BlockDevice` when the caller has one to give (`new` vs `read_only`)
- `CountingDevice` — counts the reads and the bytes a driver asks its device
  for, so drivers can be compared against each other and against themselves
  later by one instrument rather than several look-alike ones
- `ReadOnlyDevice` — rejects writes whatever the inner type allows
- `SliceReader` / `OwnedSlice` / `OwnedRwSlice` — a sub-range of a device
  presented as a device, for partition walkers and container readers
- `BlockReadStreamer` — `std::io::Read + Seek` over any `BlockRead`
- `test_support::saves` — behind the `test-support` cargo feature:
  `count_saves!()` in a test program and `Saves` in a test record forced saves
  in that test's own folder on Linux. All other saves run as usual.
- A unified `Error` type with a `Custom(String)` escape hatch so each
  driver can lift its own internal errors to the trait boundary
- `layers` — behind the `layers` cargo feature: the three API layers every
  driver implements, so a consumer opens, inspects, salvages and browses any
  format through one set of traits. `VolumeAPI` (open, bytes, geometry,
  superblock, health), `PrimitiveAPI` (read-only, damage-tolerant on-disk
  structures and the `SalvageAdapter` verbs: find candidates, walk extents,
  rebuild the tree, report damage, read by extent, materialize a plan) and
  `FileAPI` (browse, read and copy on a healthy volume), with serializable
  evidence types and a `conformance` module each driver runs against its own
  images. A volume on several devices reads them as one `JoinedSource`, with a
  `DeviceMap` saying which device holds each byte. [docs/three-layers.md](docs/three-layers.md) is the contract and
  the rule for pinning this crate.
- `cli` — behind the `cli` cargo feature: the command-line plumbing every
  tool in the family shares. One multi-call binary dispatching on `argv[0]`,
  the `<tool> (<crate>) <version>` line, `<repo> doctor`, JSON results with
  `--text` as the opt-out, the `{"error": ..., "code": N}` failure on
  stderr and its exit statuses, and `generate names|man|completions` for
  packaging. A crate describes its tools once, as a `cli::Family`, and calls
  `cli::main`. **Use it; do not copy it.** It began as a directory each
  crate carried by hand, and the copies drifted within weeks. Its
  `transfer` module is the `export` verb every tool shares: a file copied
  out of an image in bounded chunks, with its byte count and SHA-256,
  published as a local file only when complete. A driver supplies a
  positioned read (`cli::transfer::FileSource`).

For read-back verification, use `transfer::export_args_with_verify()`, parse
`ExportRequest::from_matches` and `ExportOptions::from_matches`, then pass
both to `transfer::export_with_options`. With `--verify`, the synced staging
file is reopened and read in bounded chunks; publication requires its byte
count and SHA-256 to match the source copy. A mismatch removes staging,
preserves the destination and reports both digests. Stdout with `--verify`
is a usage error (exit 2). File reports carry `verified: true` only after
successful read-back. Existing export entry points keep verification off.

For timestamp preservation in tree exports, use `export_args_with_times()`,
parse `TimeOptions::from_matches` and `LinkOptions::from_matches`, and pass
them with the request and `TreeOptions` to `export_tree_with_times`.
`--preserve=times` sets access and modification times; directories are restored
after their descendants. Host metadata read-back detects rounding or clamping
and fails the affected item while leaving published data intact. Pre-epoch and
unavailable source times are reported. Combine with `--preserve=links,times`
to preserve links too; symbolic link times remain the host's and are reported
without following their targets. Existing entry points leave times to the host.

Drivers should implement `FileSource::image_path` with the local backing
image or device path, before any partition offset. File exports then refuse
that image, its hard links and its symlink aliases before reading or creating
anything, even with `--replace`. Imports and tree transfers should call
`transfer::refuse_image_alias(image, local_path)` for every local file before
moving bytes. Identity lookup failures are errors; a new local path is allowed.
Existing `FileSource` implementations remain compatible through a default
`image_path` returning `None`, which provides no alias protection.

### The `cli` feature

```toml
[features]
cli = ["dep:clap", "rust-fs-core/cli"]

[[bin]]
name = "rust-fs-<fs>"
path = "src/cli/main.rs"
required-features = ["cli"]
```

Turn it on only under the crate's own `cli` feature, beside the
`required-features` on its binary. clap, clap_complete, clap_mangen and sha2
are optional here and reached only through the feature, so the default build —
and every static library built from it — gains no dependency. The crate's
own `clap` requirement stays, for its tools' commands; `fs_core::cli::clap`
re-exports the one this module is built against.

## Intended consumers

Filesystem drivers — `rust-fs-ext4`, `rust-fs-ntfs`, `rust-fs-xfs`,
`rust-fs-btrfs`, `rust-fs-erofs`, `rust-fs-squashfs`, `rust-fs-bcachefs`;
future exFAT, HFS+, APFS, FAT and ISO 9660 drivers. Each only writes
format-specific code; the block plumbing comes from here.

Disk-image readers — `rust-img-qcow2`, `rust-img-vhd`, `rust-img-vhdx`,
`rust-img-vmdk`; future VDI and raw readers. Same pattern:
format-specific container logic, shared block I/O.

Block-layer utilities — `rust-disk-partitions` (GPT/MBR probe); future
LUKS, LVM and MD-RAID layers. Same trait, opposite direction: consumes a
`BlockRead` to expose slices of it.

## Disk images in driver tests

Enable Core's `test-support` feature in the driver's dev-dependencies. Pass an
existing disk-backed scratch directory from the test harness, such as a
directory under Cargo's build target. If a Linux overlay hides its upper
directory, the helper checks that the image extends sparsely on the mount.
The image has a fixed length, and its path stays live while a volume clone
or an open device owns it.

```rust
use fs_core::test_support::{digest, first_difference, FileVolume};
use fs_core::BlockDevice;

fn mutation_case(scratch: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let image = FileVolume::new_sparse(scratch, 64 << 20)?;
    let writer = image.open_device()?;
    writer.write_at(4096, b"header")?;
    writer.flush()?;
    assert_eq!(writer.save_requests(), 1);
    drop(writer);

    let clean = image.open_read()?;
    let case = image.fork()?;
    case.write_at(4097, &[0])?;
    assert_eq!(first_difference(&clean, &case)?, Some(4097));
    assert_ne!(digest(&clean)?, digest(&case)?);
    Ok(())
}
```

Use `FileVolume::snapshot_from` with a settled fixture when a native tool
needs a private image path. Cloning a dirty source can force writeback.
Use `fork` for throw-away mutations of a fresh image. Close managed writers
before forking. The image refuses new managed writers until all its forks
close. `ImageFork::open` also accepts an existing on-disk fixture that the
caller keeps immutable for every fork's lifetime. For conformance tests,
pass the read-only device to `SourceDriver` and use Core's `Overlay`
for a few small patches.

Device flushes count requests by default. Keep real saves for power-loss,
writeback and recovery tests whose verdict depends on persistence, and native
tools that require bytes settled before inspecting or detaching an image.
Use `open_durable_device` for those cases. A native child or direct file handle
makes its own saves. Existing Linux `count_saves!()` and `Saves` cover
path-scoped application saves in the same process.

## Layout

```
src/
  lib.rs              public re-exports
  error.rs            Error / Result
  block.rs            BlockRead + BlockDevice traits
  file_device.rs      FileDevice (backed by std::fs::File)
  callback_device.rs  CallbackDevice (FFI-friendly)
  caching_device.rs   CachingDevice (LRU decorator)
  counting_device.rs  CountingDevice (counts reads + bytes asked for)
  slice.rs            SliceReader / OwnedSlice / OwnedRwSlice
  readonly.rs         ReadOnlyDevice (rejects writes whatever the inner type allows)
  stream.rs           BlockReadStreamer (std::io::Read + Seek over a BlockRead)
  ffi.rs              the C ABI — FsCoreDevice, FsCoreCallbackCfg
  layers.rs           the three driver API layers (feature `layers`), and in layers/:
                      volume, primitive, file, devices, salvage (+ plan),
                      conformance (+ salvage)
  cli.rs              the tools' shared plumbing (feature `cli`), and in cli/:
                      dispatch, version, doctor, output, docs, family, transfer
  test_support.rs     driver test helpers (feature `test-support`)
  test_support/       sparse images, snapshots, bounded forks and save counters
tests/
  cache.rs            CachingDevice + interop tests
.github/actions/
  cargo-tool-outage/  builds a cargo tool from crates.io when the release
                      storage is down
  install-chore/      the composite action that installs `chore` in CI
  install-jq/         the composite action that installs a verified `jq` in CI
  upload-artifact/    waits for the artifact service, then uploads once
  wait-for-artifact-service/
                      the wait on its own, as a JavaScript action
```

## The CI gate, and the chore installer

The Linux CI suite runs once in the `coverage` job. It uses the ZFS guest
for privileged tests, checks the executed-test and transfer floors, and
requires 90% line coverage. The `coverage-evidence` artifact contains the
budgeted transcript, tier outcomes, and HTML report. The same job also
runs both Clippy feature sets and builds the documentation with warnings
denied.

**`scripts/nosync-run.sh`** runs a cargo command whose test programs, and what they
start, force nothing to the disk (Linux only). It is only for tests that start
command-line tools and prove nothing about a save; the script says what a repository
must keep.

`.github/actions/cargo-tool-outage` covers an outage of GitHub's release
storage for `taiki-e/install-action`, which only retries the host that is down.
It goes before that action, is given the same tool, and does nothing while the release
storage answers. During an outage it builds the tool from crates.io, which is
another host and whose index holds each crate's SHA-256, and the action is
skipped:

```yaml
- id: outage
  uses: antimatter-studios/rust-fs-core/.github/actions/cargo-tool-outage@latest
  with:
    tool: cargo-semver-checks@0.50.0
- uses: taiki-e/install-action@v2
  if: steps.outage.outputs.installed != 'true'
  with:
    tool: cargo-semver-checks@0.50.0
```

`.github/actions/upload-artifact` covers an outage of GitHub's artifact
service, where `actions/upload-artifact` gives up at once if its connection is
refused. It waits up to `wait-seconds` (120) for the service to answer, prints
each refused attempt with its time, and uploads once. The upload is the only
verdict, and a missing file is an error unless the caller says otherwise:

```yaml
- uses: antimatter-studios/rust-fs-core/.github/actions/upload-artifact@latest
  if: always()
  with:
    name: tier-logs
    path: tmp/logs
```

The one required check is `ci-ok`, and it stands for every job — see
`.github-guard`, which argues why at length. What holds that true is
**`scripts/core.sh ci-gate`**, run by the `fmt` job: the gate workflow must run on
`pull_request`, `ci-ok` must `needs:` every gating job and nothing that does
not exist, it must carry `if: always()` rather than a narrowing of it (or,
exactly, the one condition that cancels it only in a superseded ordinary pull
request run; `scripts/ci-gate.sh` says why), and `.github-guard` must require
`ci-ok` alone.

Those rules were `tests/ci_aggregate_gate.rs` here, and in ten sibling
repositories as ten variants of the same 161–173 lines; then briefly a
`crates/am-ci-guard` dev-dependency (#156, #157). Both were the wrong
container. The rules test nothing this crate ships — they parse a YAML file
and compare strings — and the `test` job enforces an executed-test floor, so
a meta-test inflates the very count used to satisfy the gate. A `ci:gate`
subcommand inside `chore` was wrong too: it made a release of a shared tool a
prerequisite for a change here. They are `scripts/ci-gate.sh` now, one of this
crate's family scripts: every repository in the family runs this copy as
`bash scripts/core.sh ci-gate` against its own `ci.yml` and `.github-guard`,
and `scripts/core.sh family-check` refuses a repository that commits its own.

The gate requires git and **Python 3 with PyYAML**, imported by the `python3`
on `PATH`. Use the calling repository's host-tools setup when it provides
one (`chore tools` in the drivers). Core has no host-tools installer. For an
isolated environment, set it up explicitly:

```sh
python3 -m venv tmp/ci-gate-venv
tmp/ci-gate-venv/bin/python3 -m pip install PyYAML
PATH="$PWD/tmp/ci-gate-venv/bin:$PATH" bash scripts/core.sh ci-gate
```

The check never installs dependencies. A missing module exits 2 and names the
interpreter that needs it.

`CI_GATE_NON_GATING` may be declared as a literal, space-separated string in
the workflow's top-level `env`. The gate reads that declaration locally too,
so lint sees the same conditional jobs as CI. A process environment override
takes precedence, including an empty string that clears the declaration.
Expressions such as `${{ vars.CONDITIONAL_JOBS }}` need a resolved process
override; the local checker cannot evaluate GitHub Actions expressions.

This declaration permits a job's scheduling condition; it does not change
the aggregate's verdict. Full-profile jobs still belong in `ci-ok`'s needs,
and its profile verdict must reject failures, cancellations and unexpected
skips. Undeclared conditional jobs and stale exemption names still fail.

`.github/actions/install-chore` is the composite action that installs the
binary (antimatter-studios/chore#52), for the other thing every repository
was writing out by hand:

```yaml
- uses: antimatter-studios/rust-fs-core/.github/actions/install-chore@<ref>
```

Three repositories each carried a copy of `scripts/ci-install-chore.sh`, one
inlined the asset mapping four times, and a fifth hand-written copy asked for
a tarball name that did not exist and 404'd on every scheduled run. The
convention belongs to whoever publishes the releases, so it is spelled once,
checksum-verified. Pin the `@ref`.

There is no version input. It was a number each consumer wrote down and
then forgot: the default and the documented snippet both said `0.11.0` and
the newest release is `0.24.0`, and nothing in a consumer's diff showed
that the installer had fallen a year behind — the same drift that left the
per-repository copies of it on `0.11.0`. The action reads the newest
release from `releases/latest`, downloads that tag's tarball, and checks it
against the same tag's `checksums.txt`, so what runs is the release that
published the asset names this action spells, and a download served by
something other than that release fails the check. A repository that needs a
particular `chore` pins it where its own `chores.yml` already says which
version the tests ran against.

An outage of the release storage installs the last verified copy instead.
The release download and the REST API's asset endpoint end at the same host,
and on 2026-11-09 it answered HTTP 504 for minutes, so two CI jobs failed
before anything they were testing ran (`fs-linux-test-harness#212`). A
tarball that passed its `checksums.txt` is therefore kept in `actions/cache`
with its version and SHA-256. The newest release is still tried first; when it
cannot be named or downloaded, the most recent copy kept for the runner's os
and arch is checked against that SHA-256 and installed, with a warning naming
its version and the reason. With no usable copy, both ways are tried again
after 60, 120 and 180 seconds, and then the job fails. A release that does not
publish the runner's platform still fails at once.

Only a copy saved by a run on the default branch serves every branch, and
GitHub drops one unused for seven days. A repository whose `main` runs are
rarer calls `.github/workflows/keep-chore.yml` on a schedule; that file shows
the caller.

`.github/actions/install-jq` installs the newest jq release the same way, for
the Windows CLI jobs whose runners need it downloaded:

```yaml
- uses: antimatter-studios/rust-fs-core/.github/actions/install-jq@<ref>
```

The download is checked against its release's `sha256sum.txt` and kept in
`actions/cache`. When the release storage is down, the kept copy is checked
against the digest the releases API publishes and installed with a warning. If
the API is down as well, nothing outside the cache vouches for the copy, so it
is refused and the download is retried until it recovers or the job fails. A
repository whose runs on `main` do not
install jq calls `.github/workflows/keep-jq.yml` on a schedule, because a copy
saved on another branch is readable from that branch alone.

## Roadmap

Planned additions (not yet implemented):

- `Logger` hook — pluggable `set_logger(callback)` so consuming crates
  can route diagnostics to a host-provided sink without each crate
  hard-coding a logging dependency.
- `IoStats` hook — the **write** side of the counters, and a hit rate
  generalised beyond `CachingDevice::stats`. The read side has shipped:
  `CountingDevice` counts reads and bytes-read for any `BlockRead`, and
  `CachingDevice::stats` reports its own hits and misses. What is left is
  writes/bytes-written, and one accessor that reads the same way across
  every adapter rather than per type.

## Git hooks

The guards are [github-guard](https://github.com/antimatter-studios/agent-skills)'s,
installed once per clone into `.git/hooks`:

```sh
~/.claude/skills/github-guard/install.sh .
```

Nothing is committed for them: a hook inside the working tree is a hook a
branch checkout can replace, which is what moving them out of it prevented.
The one tracked file is `.github-guard`, which declares the checks `main`
requires.

### Why the dependency-pinning guard looks half-idle here

`pre-commit.d/rust-deps-pinned.sh` is the same file every sibling
project runs, and part of it has nothing to do in this one. That is expected
rather than a misconfiguration, and it is recorded here so nobody has to work
it out twice.

The guard does two jobs. It refuses a workflow that clones a **sibling
project** at a floating ref instead of a tag — and this crate sits at the
bottom of the dependency graph, with no dependency at all in its default build
and only the optional clap crates and sha2 behind `cli`, so there is no sibling to pin
and that half never fires. It also refuses a missing or drifted
`Cargo.lock` and runs `cargo metadata --locked` as a stale-lock check, and
that half applies in full, because this crate does track its lockfile.

The guard is the same in every repository deliberately. The value of a
shared guard is that one audit covers every repository, so a local edit to
trim the idle half would cost more than the idle half does. It is updated by
re-running github-guard's installer, never by editing the copy in `.git/hooks`.

## Verifying a release

From the next release onward, every version published to crates.io is
also attached to the GitHub release for its tag, with a build-provenance
attestation signed by this repository's release workflow. It proves the
crate was built by `.github/workflows/release.yml` from a commit in this
repository, not uploaded from someone's machine. To check the crates.io
download of version `X.Y.Z`:

```sh
curl -sSfLo rust-fs-core-X.Y.Z.crate https://static.crates.io/crates/rust-fs-core/rust-fs-core-X.Y.Z.crate
gh attestation verify rust-fs-core-X.Y.Z.crate \
  --repo antimatter-studios/rust-fs-core \
  --signer-workflow antimatter-studios/rust-fs-core/.github/workflows/release.yml
```

The workflow refuses to attest a `.crate` whose sha256 differs from the
checksum crates.io records for that version, so the file on the release
page and the crates.io download are the same bytes.

## License

MIT.

### Non-filesystem targets

The block traits, callback devices and cache also build for `wasm32-unknown-unknown`.
`FileDevice` and the `fs_core_file_open` C convenience function are available only
on Unix and Windows, where the native positioned-file implementation exists.
Browser embedders supply a callback device; native behavior is unchanged.
