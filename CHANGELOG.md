# Changelog

Notable changes to `rust-fs-core` (published as `am-fs-core` up to 0.2.24), newest first. This is a `0.x` crate, so the
**minor** is the compatibility boundary: a minor bump may break API, a patch
never does.

Every other driver in this family depends on this crate, so a change here
reaches all of them.

Changes not yet released are fragments in [`changelog.d/`](changelog.d/), one per
pull request; a release gathers them into a section here.

## [Unreleased]

## [0.8.1] — 2026-12-31

### Added

- **A check that no action targets a deprecated Node.js.** `scripts/check-actions-node24.sh`, run in place, reads a repository's `.github` and names each action older than its first Node.js 24 release (#672).

### Changed

- **Every action under `.github` runs on Node.js 24.** `checkout` moves to v7.0.1, `cache` to v6.1.0, `upload-artifact` to v7.0.2 and `download-artifact` to v8.0.2, which need runner 2.327.1 or newer; the shared workflows and composite actions pin exact commits with their release beside them, and the repository's own workflows use the current major tags (#672).
- **A downloaded artifact whose hash does not match now fails the job instead of warning** (#672).

- The shared workflows and core's own workflows upload artifacts through `.github/actions/upload-artifact`, so an upload waits for the artifact service before its one attempt (#680).

### Fixed

- **An unrelated Windows volume that answers gone no longer stops a transfer.** The mount check asks the read-only flag only of volumes that can change the target's decision; a volume outside the target or its attached drives that answers 433 while still listed is no longer asked, while a relevant volume that stays listed and gone still fails closed with its query, code, count and timing.

- **`install-jq` refuses a kept copy when every host is down.** With neither the releases API nor the release storage answering, nothing outside the cache could tell a verified copy from a replaced one with a rewritten SHA-256; the copy is now refused and the job fails unless a later download recovers.

- Local exports stage privately with unpredictable names, preserve a replaced destination's mode, ownership where permitted and access ACL, and verify and publish from the open file instead of reopening a staging path.
- The C ABI rejects read and write requests whose length exceeds `isize::MAX` or whose offset plus length overflows `u64` as `OutOfBounds` before constructing a slice.
- The Linux mount-state probe resolves `zpool` only from fixed absolute locations instead of `PATH`.

## [0.8.0] — 2026-12-27

### Added

- **`scripts/io-mark.sh` says what a CI step cost the disks.** Called between steps, it prints what the step wrote, how long it took, its write requests per second, and the share of that time the whole machine stalled on I/O. It says so when a figure cannot be measured, never fails, and can be called for a step its time limit stopped.

- **`release-cli.yml` takes a `crate` input, off by default.** With `crate: true` it refuses to publish a release that has no `.crate` attached.

- **The `upload-artifact` action waits for the artifact service before it
  uploads.** `actions/upload-artifact` gives up at once when its connection is
  refused, so a moment's outage failed a job whose tests had passed. The action
  waits up to 120 seconds, prints each refused attempt with its time, and then
  uploads once. A missing file is an error unless the caller says otherwise.

### Changed

- **The Windows mount check says how often and for how long it asked a volume.** When a volume answers that it is gone but stays listed, the check still stops the transfer, and its error now gives the number of times the volume was asked, the milliseconds that took, and how long the volume had stayed listed.

### Fixed

- **`install-jq` refuses a kept copy its release does not vouch for.** The copy
  was checked against a SHA-256 from the same cache entry, so replacing both
  went unnoticed. It must now match the digest the releases API publishes, or
  the release's `sha256sum.txt`. When neither host answers, the copy is still
  installed, with a warning that nothing outside the cache vouches for it.

- **A driver's release becomes public only when its tools are attached.** `release-cli.yml` creates the release as a draft, or completes the draft its caller made, and publishes it after every asset is stored. It becomes latest only when no published release has a higher version. A caller that creates the release itself must create it with `--draft`, in the same change that moves its pin to this version.

- **A package leg that gets no runner stops `release-cli.yml` at once.** The attach job no longer starts after a cancelled leg, so the run completes and `gh run rerun --failed` can run the lost leg again. Before, the attach job waited for a runner although it could only fail.

- **A Windows volume that has no file system yet no longer fails an unrelated transfer.** The mount check asks every mounted volume, and one that answered 1005, as a volume does before it is formatted, stopped the transfer at once. It is now asked again like a volume that is going away, and one that is still listed and still answers 1005 after the tries stops the transfer as before.

## [0.7.2] — 2026-12-23

### Added

- **The `install-jq` action installs the newest jq, verified.** It checks the
  download against its release's own checksums, keeps the copy in
  `actions/cache`, and installs that copy, checked again, when the release
  storage is down, with a warning naming its version and the reason.
- **`keep-jq.yml` keeps a copy of jq on the default branch.** A repository
  whose runs on `main` do not install jq calls it on a schedule, so its pull
  requests have a copy to fall back on.

- **`cargo-tool-outage` builds a cargo tool from crates.io when GitHub's
  release storage is down.** It goes before `taiki-e/install-action`, which
  only retries the host that is down, and does nothing while that host answers.

- **`keep-chore.yml` keeps a copy of chore on the default branch.** A
  repository whose runs on `main` are rare calls it on a schedule, so its pull
  requests have a copy to fall back on.

### Changed

- **The C ABI symbol check lives in rust-fs-core.** Drivers run `../rust-fs-core/scripts/check-c-abi-symbols.sh` in place, and `family-check.sh` refuses a committed copy (#651).

### Fixed

- **release-cli uploads the release notes after the tag-version fragment writes them.** A caller passing `version-from-tag: true` no longer stops on a missing `notes/release-notes.md` before the step that writes it, so `attach` runs and the linux-arm64 tarball is published with the other legs.

- **`--expect` leaves an existing harness sibling at the named commit.** An existing sibling on `main` behind the named commit fast-forwards to that commit rather than to `origin/main`'s newer tip, and a detached sibling is moved to it, so the checkout is the commit verified against `refs/tags/latest`.

- A Windows mount check treats a volume that answers `ERROR_INVALID_PARAMETER` (87) as gone only when a fresh listing no longer names it, so a virtual disk being attached or detached no longer fails an unrelated transfer.

- **`driver-job.yml`'s semver job survives an outage of the release storage.**
  It builds `cargo-semver-checks` from crates.io instead of failing.

- On Windows, `import --recursive --preserve=links` imports the names of one hard-linked file as links to a single copy, instead of a separate copy for each name reported as completed.

- **`install-chore` survives an outage of the release storage.** A verified
  tarball is kept in `actions/cache`, and when the newest release cannot be
  named or downloaded the most recent kept copy is checked against its SHA-256
  and installed, with a warning naming its version and the reason.

## [0.7.1] — 2026-12-16

### Fixed

- The shared semver check can build a published baseline with its shipped Cargo.lock when fresh dependency resolution breaks the historical crate's build.

## [0.7.0] — 2026-12-15

### Added

- **`release-cli.yml` releases a repository whose tags are the version.** A
  caller passing `version-from-tag: true` has each packaging leg write the
  tag's version into its checkout before the build, so the tools answer
  `--version` with the tag, and takes the release notes from the tagged pull
  request's `changelog.d/` fragment instead of a `CHANGELOG.md` section. Off by
  default, so every current caller is unchanged. `release-set-version.sh` also
  finds Python 3 named `python`, as a Windows runner's Git Bash may have it.

### Changed

- **The C ABI is behind an `ffi` feature a consumer asks for.** `fs_core::ffi`
  used to be compiled into every build, so a Rust application that linked two
  rust-fs-core versions — what happens while the drivers move from one line to
  the next at different times — defined every `fs_core_*` symbol twice, which
  the macOS linker accepted and GNU ld and lld on Linux refused. The
  static-library and C-header builds turn the feature on, so `include/fs_core.h`
  still names every function; no Rust consumer inherits it.

### Fixed

- `release-cli.yml` installs the C toolchain with `ci-ensure-packages.sh --via sudo` on each package leg, so a caller pinning a core that no longer elevates on its own (0.6.0 and later) no longer fails `apt-get update` as the runner's user.

## [0.6.0] — 2026-12-12

### Added

- `release-cli.yml` packages a `linux-arm64` tarball on every release, built and checked on a native arm64 runner, so the attach job expects three assets, or five with Windows.

### Fixed

- **The macOS image teardown waits for Spotlight before giving up.** A
  freshly mounted HFS+ image is busy while `mds` indexes it, and that holds
  `hdiutil detach` for seconds. The test helper retried for about 1.2 s before
  `-force`, so a test that had passed every assertion could still fail in its
  own cleanup with `hdiutil: couldn't eject "disk5" - Resource busy`, and the
  image stayed attached. Twelve attempts with the same growing backoff are
  about 15 s, and `-force` still starts at the fourth.

- The job memory sampler's `start` removes the previous sampler's pid file
  before it starts its own. The wait for the file to appear therefore waits
  for the sampler it had just made; before, a second start returned at once on
  the old file, and `report` then stopped the pid written there — a dead
  process, or, once the kernel reused the number, one that was not the sampler
  — while the sampler this run had started kept running. A CI job starts it
  once, so nothing here saw it; two runs on one host do, because the state
  file defaults to a file under `TMPDIR`, and the drivers' tests (which start
  it several times in one sandbox) met it as "the sampler N outlived the
  report" in the family's `rust-fs-xfs` run 48951861375.

- The job memory report stops its sampler on a runner where the sampler is still
  in its `sleep`. The sampler is started under `setsid`, so its pid is also its
  process group's, and a `SIGTERM` sent to the shell alone is handled only when
  that `sleep` returns: the report sometimes left the sampler alive, and `chore
  test:scripts` failed with "the sampler N outlived the report" on a pull request
  that changed nothing in the sampler. The report now terms the process group,
  and falls back to the process on its own where `setsid` made no new group.

## [0.5.2] — 2026-12-06

### Added

- The debug and release tiers report their full selected test count before the first test starts.

- `scripts/tier.sh progress [LOG-NAME]` prints how far each tier has got, as `scripts/tier-progress.sh` does.
- A tier that passes records its duration and each test binary's duration in `tmp/logs/<log>.history`, and the next run's ETA is worked out from it.

- Ask a shared Linux guest for the test tier progress of each ready suite run.

- **Shared scripts for releases versioned by tags.** `release-version.sh`,
  `release-tag.sh`, `release-set-version.sh`, `release-notes.sh` and
  `changelog-publish.sh` tag each merged `feat:` or `fix:` pull request, start
  its release, write the version into the CI checkout and generate the notes and
  the changelog, with no release commit. No repository uses them until it
  adopts them (`docs/release-by-tag.md`).
- **The semver check can take its bump from the pull request title.** Set
  `SEMVER_CHECK_PR_TITLE`; without it the check reads `Cargo.toml` as before.

- `PrimitiveAPI::alternate_copies` lets drivers list a structure's journal,
  log or mirror copies with their locations and recorded sequence or time.
  The primitive conformance suite checks that each listed copy reads through
  `read_extent`.

- **A volume's extents can be on more than one device.** `layers::JoinedSource`
  reads several devices as one source, a missing or short one included, and
  `layers::DeviceMap`, returned by the new defaulted `PrimitiveAPI::devices`,
  says which device holds each byte. Conformance checks that the map covers the
  source (`primitive.devices-cover-source`).

- **The salvage conformance set runs over sources, holding no image in
  memory.** A driver implements `layers::conformance::salvage::SourceDriver` and
  calls `run_sources`: it gives a healthy source to read, describes each damaged
  case as a source of its own (`DamagedSource`, usually an `Overlay` of the
  damage on the healthy one), and its strict API is handed an owned source it can
  mount. `Driver` and `run` are unchanged (#493).

- **A driver can list a directory in pages of bounded size.** A driver that can page in bounded memory answers true from `FileAPI::pages_directories` and implements `read_dir_page`, which returns at most the entries asked for and a `DirCursor` to resume from, and `node_identity`. The conformance checks compare its pages, order and objects with its listings. Other drivers need no change, and their `read_dir_page` is `ApiError::Unsupported`.
- `FileAPI::visit_dir` calls a visitor with each entry of a directory, page by page where the driver pages and from one `read_dir` otherwise. Path lookup uses it.

- **A tree export lists a wide folder in pages of bounded size.** A source that can page in bounded memory answers true from `TreeSource::pages_directories` and implements `read_dir_page`, which returns a `TreePage` of at most the children asked for and a `TreeCursor` to resume from. The export and its progress totals then hold one page per folder level instead of whole folders, plus 16 bytes per 256 children to compare the two readings a wide folder gets. A folder whose second reading fails or differs is reported as failed, and nothing of the page that differs is copied. Other sources need no change.
- `TreeSource::visit_dir` calls a visitor with each child of a folder, page by page where the source pages and from one `read_dir` otherwise.

- Salvage walks and materialization plans can describe one encoded unit stored in several physical ranges. The decoder reads them as one byte stream in list order.

- **A release thanks its outside contributors.** `changelog-gather.sh` ends the release's section with `### Thanks to outside contributors`, naming each person outside the organisation who authored, co-authored or started a pull request in the release, with those pull requests; a pull request that continues another credits the original author. `scripts/changelog-contributors.sh` works the list out from GitHub; `CHANGELOG_CONTRIBUTORS=skip` leaves it out.

- Build named test disk images from TOML recipes on demand, with checksum-verified stored seeds and a cache shared by parallel tests.

- Driver tests can use sparse disk images, private snapshots, bounded copy-on-write cases, streaming byte comparisons and SHA-256, with counted device saves by default.

- **`test_support::saves` checks which files a test asks to be saved, and does not save them** (feature `test-support`). A test turns it on for a folder of its own with `Saves::in_folder`, and `expect` names the files. Every other save in the program is made. It counts on Linux; elsewhere all saves are made.

- **`scripts/nosync-run.sh` runs a cargo command whose test programs force nothing to the disk**, Linux only. It is only for tests that start command-line tools, in files a repository has read and found to prove nothing about a save. The library it loads is built from source for the run and is never part of the crate. `scripts/nosync-check.sh` holds a repository's lists of the files that run so and of the files that prove saves.

### Changed

- **`scripts/prove.sh` names a log for every task.** Each task's output is kept in `tmp/logs/prove-TASK.log`, a tier log is named only when the run wrote it, `--not-covered JOB` lists the CI jobs an arm64 Mac does not cover, and `--version` states the contract.

- `scripts/tier-progress.sh` reports a cargo tier's phase: crates compiled against `Cargo.lock` while it builds, and tests done against the total known so far while it tests. An ETA with no earlier run to use says it comes from the rate alone.

### Fixed

- `scripts/tier-progress.sh` counts the failed tests in a log from `cargo test -- --quiet`, and no longer counts a test binary's `test result: FAILED.` line as a failed test.

- Shared guest Rust suites resolve staged Cargo siblings from their own run and keep build artifacts separate across worktrees.

- **A recursive export or import on Windows names files inside the image with
  `/`.** The shared traversal joined image paths with the host's separator, so a
  driver found no nested entry, and the reports held backslashes (#489).

- Tree export progress retains a bounded cache of directory listings and rereads uncached listings during the transfer.

- **A Windows volume that disappears while the mounts are checked no longer fails a transfer.** Listing the volumes and asking each one is not atomic, and a virtual disk detached in between made the question fail with "A device which does not exist was specified" (os error 433), stopping the transfer. A volume that says it is gone (433, or 1167 "device not connected") is looked for again in a fresh listing: if it is no longer named it holds no image and is left out; if it is still named it is asked again, up to three times, and then the error stands. Every other error still stops the check.

- **A Windows volume that disappears is also recognised when it answers "no longer available" (os error 55) or "not ready" (21).** Only 433 and 1167 were. As with those, it is left out only if a fresh listing no longer names it. If it is still listed and still fails, the check stops with the error, as before.
- **A Windows volume that was left out and comes back is asked again.** It was never asked a second time, so a volume in use could be ignored. A volume is now left out only after two listings in a row without it.

- Windows mount checks give recently detached volumes time to disappear from the system volume list before returning an error.

## [0.5.1] — 2026-11-20

### Fixed

- **Candidates packed into one record are told apart.** The provided method
  `SalvageAdapter::candidate_id` names a candidate in trees and parent
  claims. It defaults to `location.offset`, so existing drivers are
  unchanged. A driver whose records share source bytes overrides it: SquashFS
  inodes in one compressed metadata block use their inode reference. The
  conformance checks key candidates on it. A rescan finds a packed candidate
  among its record's candidates, and a scan stopped among them may resume at
  the record and deliver them again, but loses none (#467).

- **A compressed unit stored larger than it decodes to passes the walk
  checks.** `conformance::check_primitive` and the salvage set compare a
  walk's file bytes with its claim, and its stored bytes only with the
  source. A short file whose compressed unit carries overhead, such as a
  49-byte Btrfs LZO file stored in 54 bytes, no longer fails, and neither
  does a file whose tail is a window of a shared fragment block, such as a
  6-byte EROFS tail in a 4 KiB fragment pcluster (#462).
- **Encoded runs back to back on the source are not reported as unmerged.**
  The salvage set's walk-shape check skips encoded runs, as the
  `ExtentWalk` contract says they are never merged, so a Btrfs file in
  several compressed units placed back to back conforms (#463).

## [0.5.0] — 2026-11-20

### Added

- **The three driver API layers are shared traits, behind the `layers`
  feature.** `fs_core::layers` defines `VolumeAPI` and `OpenVolume` (probe,
  open, open for salvage, volume bytes, geometry, the superblock and its
  copies, health, and what the driver supports on the volume),
  `PrimitiveAPI` (the on-disk structures, read-only and damage-tolerant, the
  salvage verbs bound to the volume's source, and geometry hypotheses for a
  source whose superblock is gone) and `FileAPI` (directory listing,
  metadata, positioned reads, path lookup by text or by bytes, and copying
  on a healthy volume). Every rust-fs driver implements them, so a consumer
  reaches any format through one set of traits. `docs/three-layers.md` is
  the contract and says how drivers pin this crate: by version or git tag,
  with a local `[patch]` kept out of the published manifest.
- **The salvage adapter, its evidence types and plans moved here from
  rust-fs-exfat, extended where ext4 and EROFS did not fit.** An
  `ExtentWalk` holds file-ordered `WalkExtent`s with file offsets, an
  `uninitialized` flag and an `Encoding` for compressed runs, so holes,
  unwritten extents and compressed data keep their place;
  `ExtentWalk::plan()` rebuilds a file from its walk, and
  `SalvageAdapter::read_encoded` decodes a compressed run through
  `PlanStep::Encoded`. A tree node's parents are `ParentClaim`s carrying the
  claiming entry's name and state, so hard links and deleted entries are
  told apart. A plan without encoded steps keeps the digest rust-fs-exfat
  computed. `Feature`, `DamageKind`, `PlanStep` and `SalvageError` are
  `#[non_exhaustive]`.
- **A conformance helper any driver runs over its own images.**
  `layers::conformance` checks each layer's contract -- bounded reads,
  health against its findings, capability flags against refusals, scan
  counts and resumes, walks in file order and decodable, the layers agreeing
  about the same bytes, every file reading back its size by its byte path --
  and `layers::conformance::salvage` is the deeper salvage set from
  rust-fs-exfat.

## [0.4.6] — 2026-11-14

### Changed

- **ci-gate accepts one condition besides `if: always()` for `ci-ok`.**
  `!(cancelled() && github.event_name == 'pull_request' &&
  !startsWith(github.event.pull_request.title, 'red:'))`, written exactly, is
  false only in a cancelled ordinary pull request run, so a run that a newer
  head superseded completes without waiting for a runner and no longer holds
  the pull request's concurrency group. Its `ci-ok` concludes `cancelled`,
  never `skipped`; a cancelled `red:`, push, merge-queue or dispatch run still
  runs `ci-ok`, and it fails. Every other condition is still refused.

## [0.4.5] — 2026-11-13

### Added

- **`scripts/tier-progress.sh` says how far a running tier has got.** One line per tier in the caller's `tmp/logs`: lines against the budget, failed tests, elapsed time, an ETA, and whether its process is running. `tier.sh` leaves a `tmp/logs/<log>.meta` beside the log for it, and prints and logs what it did before. The percentage reads low, because a budget has margin.

### Changed

- agent-core v10: checks that guard data are never weakened. The shared block now says that no test, gate, checker, floor, budget or pass/fail rule may be skipped, relaxed, quieted or retargeted to make a run go green, that a baseline or expected-failure line needs an issue and evidence of which side is correct, that a driver and an independent oracle that disagree are settled by working out which side is right (fix the driver with the failing test first, or report the item as blocked), and that changing what a gate accepts is the owner's decision. Every repository that carries the block moves to v10 with the new digest.

### Fixed

- `FileDevice::flush` on macOS falls back to `fsync` when `F_FULLFSYNC` returns `ENOTTY`, allowing raw character devices to flush while preserving all other synchronization errors.

## [0.4.4] — 2026-11-05

### Changed

- **agent-core v9: a bug fix may prove its red and green in the test harness.** The red-first rule stays, and a test still comes first. The red and the green can be proved in CI, or in the test harness on a local machine when an agent's instructions allow it; without such an instruction, CI is the place. Each route says what the pull request must carry as evidence. `agents-core-check` expects v9, so every repository carrying the block moves to v9 with its rust-fs-core pin.

### Fixed

- Tree imports with `--preserve=xattrs` offer every listed host attribute even when a sink refuses an earlier one, and name every attribute write error in the item's existing reason. Accepted attributes and published contents remain intact; the first error's classification, report schema, and partial-transfer exit status are unchanged.
- macOS `com.apple.provenance` remains an opaque attribute offered to the sink, not silently filtered as host bookkeeping. The existing `com.apple.ResourceFork` named-stream handling is unchanged.

- Linux transfer mount checks no longer abort when an unrelated loop device's backing attribute disappears during the sysfs walk. Checks for the image's backing metadata, devices, partitions and holders still fail closed.

- **`stack-base.sh` leaves a fork's pull request out of its answer.** A fork's head branch exists only on the fork, so naming it gave an answer no pull request could be based on and `git rebase` could not resolve. The script now answers with the newest older same-repository pull request, or `main`.

- With no stack, `scripts/stack-base.sh` excludes drafts and pull requests titled `red:` when selecting the newest older same-repository base, while preserving existing stack ordering and legacy input support.

- Linux transfers no longer refuse every image when the ZFS module is loaded and `zpool status -P` fails, provided the kernel lists no imported pool. With a pool imported the refusal stays, and it now says why root is needed: an imported pool writes to its vdevs with no dataset mounted.

## [0.4.3] — 2026-11-02

### Added

- **The recursive listing's bounds are shared (#406).** `cli::listing` holds
  `recursive_args`, the `MAX_DEPTH` and `LIMIT` defaults, `ListBounds` and
  `bound_reached`, so every driver's `ls --recursive` can show the same
  arguments and defaults.

- **A tree import can keep holes and attributes together (#404).**
  `import_tree_with_preserve` takes both `SparseOptions` and `XattrOptions`, so
  a driver can offer `import --recursive --preserve=sparse,xattrs`.

### Changed

- **A partial tree transfer exits 5 (#361).** A recursive export or import that
  ran to its end, published what it could and reported the rest as refused or
  failed now exits with `EXIT_PARTIAL` instead of 1. A run that published
  nothing still exits 1. A script that checks for exactly 1 needs updating.

### Fixed

- **`doctor` waits longer for a slow program (#405).** A program of ours that
  took more than five seconds to answer `--version` on a loaded host was
  reported as `foreign` with no version. It now has twenty seconds.

- **Windows release binaries start without the Visual C++ runtime (#411).**
  `release-cli.yml` links the C runtime statically on its Windows legs, and
  `package-cli.sh` refuses a Windows binary that imports `VCRUNTIME140.dll`. A
  caller that builds for `package-cli.sh` itself needs
  `RUSTFLAGS='-C target-feature=+crt-static'` on Windows.

## [0.4.2] — 2026-10-24

### Fixed

- **The crate builds on Rust 1.89, its declared minimum, again (#401).** From 0.4.0, two transfer-manifest modules imported `self` through a path ending in `super`, which 1.89 refuses (E0432), so every crate on 0.4.x failed its own MSRV check. They import by the module's own path. CI's msrv job checks with `cargo +1.89.0` now: the repository's `rust-toolchain.toml` had been overriding the 1.89 it installed with 1.95.

## [0.4.1] — 2026-10-23

### Fixed

- **0.4.1 is the 0.4.0 release, published.** The `v0.4.0` tag's release run stopped before crates.io: its test job lacked the Linux mount oracles the transfer tests need (`zpool`). The release workflow now installs them, as CI does, and 0.4.1 carries everything 0.4.0 lists.

## [0.4.0] — 2026-10-23

### Added

- `cli::output::CliError::not_found` reports a path that does not exist: exit 1, and `"kind": "not_found"` beside `error` and `code` in the JSON error, which a script matches across drivers whatever each one's message says. `CliError::kind()` reads it; every other error has none.

- Command and recursive transfer entry points accept sparse preservation alongside link and time policies, with logical progress and format-specific per-file refusal before staging on unsupported tree sinks.

- Opt-in file and tree export adapters record driver-supplied image identities and published host metadata only after read-back verification and publication, sync each entry before continuing, and report torn-tail recovery.

- `Manifest::open_for_export` rejects backing-image aliases, destination aliases and paths inside export trees before creating or recovering a ledger, including host hard links and symbolic links.

- Recursive export resume skips regular files only when locked manifest evidence, fresh source digests and revalidated endpoint identities still agree, retaining the original verification times in text and JSON reports.

- Opt-in export manifest and resume argument builders preserve tree metadata options, require a manifest for resume, and reject stdout destinations; transfer execution remains the responsibility of the driver's manifest adapter.

- Single-file exports with `--manifest FILE --resume` skip a file only when fresh source and destination identities, a complete source digest and a post-digest revalidation all match the latest record, reporting `skipped: verified earlier` with the original completion time; any other evidence restarts the copy at byte zero.

- An opt-in single-file import adapter records the opened local source identity, the driver-supplied destination identity captured under the image lock and the verified SHA-256 only after read-back verification and publication, syncs the entry before returning, and reports torn-tail recovery.

- Import adapters can open manifests with image and local source alias checks before creation or recovery, reusing the export safety checks for single files and source trees.

- Recursive imports with `--manifest FILE --resume` apply the single-file resume decision to each file under the one image lock: unchanged verified files are reported `skipped: verified earlier` with their original completion time and do not fail the run, and every other file is staged again from byte zero.

- Opt-in import manifest and resume argument builders keep the tree and verify options, require a manifest for resume, and refuse a stdin source; transfer execution remains the responsibility of the driver's manifest adapter.

- Single-file imports with `--manifest FILE --resume` skip a file only when fresh source and driver destination identities, a complete source digest and a post-digest revalidation all match the latest record, reporting `skipped: verified earlier` with the original completion time; any other evidence stages the file again from byte zero.

- **Imports of a known size refuse a staged copy that cannot fit.** The additive `FileSink::space` reports free space and the staged file's data-plus-metadata need; before the first write, an import refuses with exit 1, leaving the old file intact and no staged name, when a replacement cannot fit beside the file it replaces. The message states the needed and free bytes. Sinks keep the default, which skips the check.

- **Imports of an unknown size check free space as the staged copy grows.** A stdin import asks `FileSink::space` before each written chunk at the staged copy's new length, and refuses with exit 1, leaving the old file intact and no staged name, once the copy would not fit beside the file it replaces. The message states the needed and free bytes. Running out of space between checks still aborts cleanly through ENOSPC.

- An opt-in recursive import adapter records, for each verified and published file, the opened local source identity, the driver-supplied destination identity and the verified SHA-256, syncing each entry before traversal continues; unverified tree imports record nothing, and a manifest capture or append error stops the traversal.

- macOS transfers inspect host mount state for image files and disk devices, using attached disk images, their slices and synthesized APFS containers. Imports refuse mounted targets before taking the lock or consuming input; exports warn on read-write mounts. Failed hdiutil, diskutil or mount probes fail closed.

- `--preserve=xattrs` tree imports carry host named streams to an optional `TreeSink::named_stream_sink` capability, which reuses the existing `NamedStreamSink` trait. On macOS a regular file's resource fork is read through its `..namedfork/rsrc` path and passed as the stream `rsrc`, no longer also as the `com.apple.ResourceFork` attribute. A sink without the capability reports the item as `refused`, naming the stream, after its contents are published. Hosts without named streams pass none, and ordinary files named like stream side files stay ordinary files.

- **Imports can verify the persisted staged file before publication.** The
  additive `ImportOptions`, `import_args_with_verify` and
  `import_with_options` APIs enable `--verify`: after persistence the staged
  file is read back through the sink in bounded chunks and must match the
  sent byte count and SHA-256 before it is published. A mismatch aborts the
  staged file, preserves an existing destination and reports both digests.
  Import reports now carry `verified`, true only after a successful
  read-back. Existing import APIs and request fields remain compatible.

- Tree imports preserve host extended attributes through an optional `TreeSink::set_extended_attribute` capability. `import_args_with_xattrs` accepts `--preserve=xattrs` alongside the existing import policies, and `import_tree_with_xattrs` reads each item's attributes without following symbolic links and passes opaque names and values to the sink. A sink without the capability reports each attributed item as `refused`, naming the attribute, after its contents are published; siblings and a refused directory's children continue.

- Optional named-stream source and sink capabilities under `--preserve=xattrs`, with explicit named refusals when the destination cannot represent streams.

- Windows transfers inspect host mount state for image files, physical drives and volumes, using each mounted volume's disk extents, read-only flag and the virtual disks it depends on, matched to the image by file identity. Imports refuse mounted targets before taking the lock or consuming input; exports warn on read-write mounts. Any failed volume or virtual-disk query fails closed with exit code 1, naming the query.

### Changed

- **agent-core v8: a red run stays on its own pull request.** A pull request
  opens with only its failing test and a title that starts `red:`, and its
  own CI run of that commit is the red evidence. The fix goes onto the same
  branch, squashed to one commit, and `red:` comes off the title. No `red/*`
  branch is pushed and nothing is dispatched. `agents-core-check` expects v8.

- **Breaking:** `CliError` has a private field, so it is built with its constructors (`failed`, `usage`, `not_implemented`, `refused`, `refused_by_state`, `not_found`), not as a struct literal. `message` and `code` stay public. The crate is 0.4.0.

- Linux transfers resolve Btrfs multi-device membership from sysfs, so imports into any member are refused and unrelated block targets stay usable while Btrfs is mounted. ZFS mounts still fail closed (#375).

- Linux transfers resolve ZFS pool membership from `zpool status -P`, so imports into any vdev of an imported pool are refused and unrelated block targets stay usable while ZFS datasets are mounted. A missing or failing `zpool` fails closed (#376).

- Tree exports refuse named streams without creating side files; host stream import remains separate work under #354.

### Fixed

- An unrelated loop device with an inaccessible backing file no longer blocks image transfer mount checks.

- Stack base selection accepts connected native stack segments only after verifying one unambiguous branch dependency chain, and continues to reject unsafe layouts.

- **Writable Windows mounts are reported before image export.** Exports now check the host mount state before opening a mounted image, warning for writable mounts and proceeding without a cooperative image lock.

## [0.3.17] — 2026-10-19

### Added

- Linux transfers inspect host mount state for image files and block devices, including mounted partitions and device-mapper holders. Imports refuse mounted targets before consuming input; exports warn on read-write mounts. Unreadable mount or loop backing state fails closed. Block targets and associated images also fail closed when Btrfs or ZFS multi-device mounts prevent reliable membership resolution. (#320)

## [0.3.16] — 2026-10-19

### Added

- **A partial result has its own exit status.** `cli::output::EXIT_PARTIAL`
  is 5: the operation completed and its output is usable, but some data
  could not be recovered, and the report says which. A rescue or salvage
  verb exits with it instead of 0, which says every byte was recovered, or
  1, which says there is nothing to use. (#362)

- `cli::output::EXIT_REFUSED = 4` and `CliError::refused_by_state` identify operations refused because of the volume's current state, separately from unsupported operations (exit 3). (#363)

- **Tree imports preserve times, hard links and symbolic links through optional sink capabilities.** `--preserve` on import accepts `times`, `links` or `times,links`. Sinks gain `set_times`, `create_hard_link` and a `format_name`; repeated names of one source file become hard links to the first published name, and directory times are applied after their children. A sink lacking a capability reports each affected item as `refused: <capability> not supported by <format>` and the run exits nonzero, instead of dropping the metadata. (#299)

- **Recursive imports validate names through the destination format.** The additive `TreeSink` and tree import arguments create directories, stream checked file transactions, refuse reserved names and case collisions without changing their spelling, and report partial trees while continuing siblings. Symbolic links require explicit preservation and sink support; a single exclusive image lock covers the traversal. (#287)

- **Single-file imports stream through driver-owned staging.** The additive `FileSink` and shared import arguments accept local files or stdin with bounded memory, refuse unsupported sinks and atomic replacement before consuming input, persist before publication, abort failed or cancelled copies, and report bytes, SHA-256 and creation or replacement. (#284)

- **Verified transfer evidence has durable storage.** The optional CLI manifest API writes typed local and image identities, byte counts, SHA-256 and completion timestamps as synced JSON lines. It excludes unverified attempts, refuses concurrent writers, and reports and removes a torn final line before appending again. Export and import command integration follows separately. (#294)

- Manifest locks are explicitly released on drop even while a forked child retains an inherited descriptor. (#294)

- **Bounded file copies gain sparse preservation through additive APIs.** `SparseOptions` parses `sparse` alongside `times` and `links` in the existing repeatable, comma-delimited preservation argument. `export_file_with_sparse` seeks over zero chunks and sets the final logical length before sync and optional read-back verification; streaming writers still receive every byte. `import_file_with_sparse` omits zero writes only when the staged sink declares sparse support and can set its final length; missing support refuses before consuming input, and length failures abort before publication. Existing option literals and dense entry points stay compatible. Logical counts, progress and SHA-256 include holes as zeros. Command-level and recursive-tree policy wiring follows separately. (#302)

- **Tree exports preserve extended attributes through an optional source capability.** `export_args_with_xattrs` accepts `--preserve=xattrs` alongside the existing preservation policies. The new export entry points write opaque names and values through host calls that never follow symbolic links, verify the host read-back, and report unsupported sources, attributes and namespaces per item as `refused`. Siblings continue, published contents remain, and no metadata side files are created. Host attribute support is optional under `cli`; host imports and named streams remain separate follow-up work. (#307)

- **Manifest evidence can authorize an earlier-verification skip.** The shared CLI ledger API requires current endpoint identities and a bounded fresh SHA-256 read of the source, consults only the latest destination record, and returns the original completion time. Missing, changed, partial or superseded evidence requires copying from byte zero. Access-time changes alone do not invalidate evidence. Export and import `--resume` command integration follows separately. (#298)

- **Local imports reject sources that change during copying.** The additive `LocalSource` and `import_local_file` API record an open file's identity, length and modification time, plus Unix change time, then recheck the handle and optional source name after copying and persistence. Changes abort staging and preserve the destination; successful reports retain the read-byte SHA-256 and name the restored-mtime detection limitation on hosts without change-time support. (#286)

### Changed

- **The crate declares `rust-version = "1.89"`.** The `cli` feature's transfer locks use `File::try_lock` and `TryLockError`, stable since Rust 1.89.0, so a consumer on an older toolchain now gets cargo's "requires rustc 1.89" instead of `E0658: use of unstable library feature file_lock`. Without `cli` the crate still builds on 1.88. (#379)

## [0.3.15] — 2026-10-18

### Added

- **Transfers stop cleanly on SIGINT and SIGTERM on Unix.** Chunk and publication checks remove the current staging file, retain completed destinations, and report completed, interrupted and pending items with status 130 or 143. Repeated signals preserve the first cancellation and cannot bypass cleanup; stdout content keeps its report on stderr. (#283)

- **Transfers coordinate access to their backing image.** `ImageLock` gives
  import callers an exclusive, non-blocking guard before they open a writable
  driver or consume input. Exports with an image path hold a shared guard;
  when another writer holds the image, they continue with a stderr warning
  that exported bytes may be changing. Dropping the guard explicitly releases
  the lock, including while a forked child retains an inherited descriptor. (#277)

- **Exports can verify the synced staging file before publication.** The
  additive `ExportOptions`, `export_args_with_verify`, `export_with_options`
  and `export_file_with_options` APIs enable `--verify`: bounded read-back
  must match the copied byte count and SHA-256 before the destination is
  published. A mismatch reports both digests, removes staging and preserves
  an existing destination. Verification of stdout is a usage error (exit 2),
  and file reports claim `verified: true` only after successful read-back.
  Existing export APIs and public struct fields remain compatible. (#273)

- Transfers can refuse local paths that identify their backing image before
  reading bytes or creating staging files. Drivers opt in through the
  additive, defaulted `FileSource::image_path`; `refuse_image_alias` provides
  the same preflight for import sources and every local path in a tree.
  Hard links, symlink chains and Unix device numbers are checked regardless
  of partition offset or `--replace`. Refusals name both paths with exit 1. (#274)

- **Tree exports can preserve links.** The additive link-aware export API and
  `--preserve=links` arguments copy each regular inode once and recreate symbolic
  targets unchanged without following them. Targets escaping DEST are reported;
  the default refuses symbolic links and reports separately copied hard links.
  Repeated directory identities are refused as loops under either policy. (#280)

- **Tree exports can preserve access and modification times.** Additive time
  options and `--preserve=times` restore directories after their descendants
  and verify results through host metadata. Rounded, clamped or rejected times
  fail the affected item while preserving its published data; pre-epoch and
  unavailable source times are reported. Times can be combined with link
  preservation; symbolic link times are left unchanged and reported without
  following targets. Existing entry points retain host timestamps. (#281)

- **Transfers report progress only on stderr.** Existing export entry points
  automatically rewrite one terminal line and remain silent when stderr is
  piped. Additive progress arguments and entry points enable JSON completion
  lines per regular file, with intermediate updates limited to one per second.
  File and overall logical byte counts include known totals before copying;
  tree totals come from metadata listings, and unavailable totals stay unknown.
  Content on stdout and final reports remain unchanged. Link and timestamp
  preservation retain their existing opt-in behavior. (#282)

- **Directory trees can be exported through `TreeSource`.** The additive recursive export API copies each file through the existing staged transfer, refuses unsafe child names and destination symlinks, bounds depth to 64 by default, merges existing directories and reports every visited item with a nonzero status for any incomplete item. Existing files require `--replace`; verification and backing-image locks remain available. (#278)

### Fixed

- **Tree exports refuse destination name collisions.** Source names are probed on each destination directory's filesystem before its children are copied. The first listed name is kept; later case variants or other equivalent names are reported as `refused: collides with <name>`, even with `--replace`. Case-sensitive destinations retain distinct names, and refused directories are never traversed. (#279)

- **Per-target floors read a CRLF floors file.** `test-floor.sh --targets`
  strips the carriage return a Windows checkout leaves on each line, which it
  had refused as a non-numeric floor. (#274)

## [0.3.14] — 2026-10-17

### Added

- **`fs_core::cli::transfer` copies a file out of an image, bounded and
  digested.** A driver implements `FileSource` (a length and a positioned
  read) and wires `export_args()` and `export()` into its `export` verb. The
  copy moves 1 MiB at a time through one buffer, reports its byte count and
  SHA-256, writes a local file under a hidden staging name and publishes it
  only when complete: by hard link, refusing an existing name, or by rename
  with `--replace`. A failed read or write leaves any existing destination as
  it was, and a failed writer reports how many bytes of the total it took.
  The `cli` feature now also turns on `sha2` (MIT/Apache-2.0). (#270)

### Fixed

- The CI gate reads literal workflow-level `CI_GATE_NON_GATING` declarations outside GitHub Actions, with process environment overrides preserved. (#271)
- A missing PyYAML dependency names the Python interpreter and the host-tools setup that should provide it. (#271)

## [0.3.13] — 2026-10-16

### Added

- **Features-page rows are fragments, like changelog entries.** A pull
  request adds a `features.d/` fragment of `docs/features.md` rows, keyed by
  their first cell, with `remove:` and `rename:` lines, instead of editing the
  page, so pull requests that change different rows no longer conflict in the
  merge queue. `scripts/features-check.sh` (for `chore lint`) refuses a
  fragment that does not apply and an `Unreleased` row on the page;
  `scripts/features-gather.sh VERSION` (for the release commit) applies every
  fragment, turns `Unreleased` into the version and deletes the fragments, or
  changes nothing. Both are family scripts, and `docs/features-fragments.md`
  holds the adoption steps.

## [0.3.12] — 2026-10-16

### Changed

- **Every repository lands its pull requests as one stack (agent-core v7).**
  A new pull request goes on the top of the stack, whether or not it touches
  the same files as the layers below, with its conflicts resolved locally
  before it is pushed; each layer is one squashed commit; the stack is queued
  with `gh stack merge`; and a red layer is fixed in place, with the layers
  above replayed by `git rebase --update-refs`. The block's digest changes,
  so each repository moves to this release's pin together with its
  `AGENTS.md`.
- **`scripts/stack-base.sh` prints the top of the repository's stack.** It
  reads GitHub's stack from the open pull requests: a pull request not yet in
  the stack is based on its top, one already in it on the nearest open layer
  below, and `main` when nothing is open. Open pull requests in more than one
  stack are refused, naming them. It no longer decides by trial merge.

### Fixed

- **semver-check tells a crates.io refusal from a crate with no release.**
  Any answer but 200 meant "unpublished", so a transient 403 sent a renamed
  crate down the former-name path to die in a JSON parse. A 404 alone now
  means no release; anything else is asked again, and reported if it keeps
  coming.

## [0.3.11] — 2026-10-12

### Added

- **`scripts/stack-base.sh` says which branch a pull request is based on.**
  It prints `main`, or the branch of the newest older open pull request the
  current branch would conflict with or is already built on. Overlap is a
  conflict found by a trial merge (`git merge-tree`), not a shared file, so
  pull requests that change one file in different places are not serialised.
  Every agent asking about the same branches gets the same answer.
- **Changelog fragments: `scripts/changelog-check.sh` and
  `scripts/changelog-gather.sh`.** A pull request adds `changelog.d/<branch>.md`
  instead of editing `CHANGELOG.md`, so open pull requests never conflict
  there. `changelog-check.sh` (lint and CI) refuses a malformed fragment and
  an unreleased entry written into `CHANGELOG.md`. `changelog-gather.sh
  VERSION` is the release step: it writes every fragment into a dated
  section, Keep a Changelog's headings first, and deletes the fragments in
  the same commit. rust-fs-core keeps its own changelog this way from now on.

### Changed

- **The shared agent-core block is v6.** It adds three rules: a pull request
  that would conflict with an older open one is stacked on it, as
  `stack-base.sh` decides; changelog entries are fragments; and each finding
  becomes its own issue before a tracking issue closes. Every repository
  carrying the block moves to v6 with its rust-fs-core pin, and adopts
  `changelog.d/` with `changelog-check.sh` in its lint.
- **`family-check.sh` refuses a copy of the three new scripts**, as it does
  the other family scripts: they run in place from rust-fs-core.

## [0.3.10] — 2026-10-11

### Added

- **`branch-reap.yml` deletes a merged pull request's branch when it
  merges, unless something still needs it.** A repository calls it on
  `pull_request: closed`. `scripts/branch-reap.sh` keeps the branch when it
  is the default or protected, a merge-queue or `wip/` branch, the base or
  head of an open pull request, or no longer at the commit that merged. The
  delete is a `--force-with-lease` push, so a commit pushed meanwhile is
  never deleted with it. Only a merged pull request from the calling
  repository is considered. GitHub's own delete-on-merge stays off: it
  deletes a branch a stacked pull request is still based on.

## [0.3.9] — 2026-10-11

### Added

- **`release-cli.yml` packages Windows for a caller that asks.** An optional
  `windows` input, off by default, adds `windows-x86_64` and `windows-arm64`
  legs, so no repository's release changes until it sets it. A `windows-`
  label makes `scripts/package-cli.sh` write `<crate>-<version>-<label>.zip`,
  with `bin/<repo>.exe` and each dotted name a byte-identical copy,
  `bin/<name>.exe`, since a symlink needs Developer Mode or an administrator
  there. The man pages, completions, CAVEATS and licences are the same as on
  every other leg, and the zip is checked as a tarball is. `attach` expects
  one asset per leg that ran, and attests and attaches everything in
  `dist/`. `doctor` looks each name up as `<name>.exe` on Windows, the way a
  shell there finds it, where it reported every installed name missing.

## [0.3.8] — 2026-10-09

### Added

- **A pull request that changes only documentation skips the heavy jobs,
  family-wide.** `scripts/code-changed.sh` reads a change's paths and says
  whether any is not documentation (`*.md`, `LICENSE*`, `.claude/**`); an
  empty or unknown list means the full pipeline. `ci-gate` accepts a job
  gated on exactly `needs.changes.outputs.code == 'true'`, provided `ci-ok`
  needs `changes` and reads its output. Each repository adopts it with its
  rust-fs-core pin: a `changes` job, the condition on its VM and fixture
  jobs, and `ci-ok` accepting their skip when `code` is `false`.

### Changed

- **The shared agent-core block says a branch is brought up to date before
  every push, and that `main` merges through a merge queue (v5).** `git fetch
  origin`, and rebase onto `origin/main` when `main` has moved past the
  branch, so conflicts stay small. A green pull request goes into `main`'s
  merge queue, which tests each group of queued pull requests on top of
  `main` once and squash-merges each, replacing "branches must be up to
  date" and the CI run every merge used to cost every other open pull
  request. Every workflow that gates `main` triggers on `merge_group`. Every
  repository carrying the block moves to v5 with its rust-fs-core pin, past
  v3, which is not yet released, and v4, which never was.
- **The shared agent-core block says red and green happen in one pull
  request, on one branch (v3).** The failing test is pushed alone and CI shows
  it red; the fix is pushed to the same branch until the same pull request is
  green. A fix in a second, stacked pull request is forbidden: a pull request
  holding only a red commit can never merge, and it blocks everything built on
  it. Every repository carrying the block moves to v3 with its rust-fs-core
  pin, because `scripts/agents-core-check.sh` now expects the v3 digest.

### Removed

- **`scripts/changelog-draft.sh`.** The commit skill writes a change's
  CHANGELOG entry, and the README's, as part of the commit; a second drafter
  in this crate did the same job differently, and no repository ran it.
- **`scripts/release-notes.sh` and its tests.** Every release workflow in the
  family takes its notes from agent-skills' `changelog-notes` action, the code
  github-guard's pre-push guard checks a tag with, and the action has now
  written the notes of rust-fs-core 0.3.7, rust-fs-btrfs 0.10.2 and
  rust-fs-xfs 0.12.1. No repository runs the script, so it is gone rather than
  left to drift from the code that replaced it.

## [0.3.7] — 2026-10-07

### Fixed

- **`release-cli.yml` packages the tools again.** It ran
  `scripts/core.sh package-cli` in the caller's checkout, and no caller has
  carried that shim since the family scripts started running in place
  (#212), so both packaging legs failed with `No such file or directory` and
  a release published its crate without tarballs. It now runs
  `../rust-fs-core/scripts/package-cli.sh`, from the sibling it clones.

## [0.3.6] — 2026-10-06

### Changed

- **A release's notes come from github-guard's changelog extraction.**
  `release.yml` and the shared `release-cli.yml` call agent-skills'
  `changelog-notes` action, the same code github-guard's pre-push guard checks
  a tag with, instead of this crate's `release-notes.sh`, a second
  implementation that should not have been written. A tag the CHANGELOG does
  not describe still stops before anything is published.

## [0.3.5] — 2026-10-06

### Fixed

- **The release notes' diff link compares with the previous release.** It
  took the next heading starting with a digit, so a CHANGELOG keeping history
  under `## 0.2.0-dev` linked to a tag that does not exist. The previous
  version is now the next plain `X.Y.Z`.

## [0.3.4] — 2026-10-06

### Changed

- **`release-notes` reads a section headed `## vX.Y.Z` or `## X.Y.Z`** as
  well as `## [X.Y.Z]`, and finds the previous version for the diff link the
  same way. Several repositories in the family use the `v` form, and one
  has a pre-push hook that requires it for a tag.

### Added

- **`release-notes --unattested`** ends the notes with a provenance line that
  does not claim an attestation, for a repository whose release workflow
  attaches files it does not attest.

## [0.3.3] — 2026-10-06

### Added

- **`tier.sh --refuse-ignored`** fails a passing tier whose libtest summaries
  report ignored tests (exit 66), the gate rust-fs-squashfs kept in its own
  copy. It combines with `--refuse-skips`.
- **`tier.sh TIER -- COMMAND`** takes the tier's budget from the caller's own
  `scripts/tier-budgets.txt` (`TIER LINES BYTES`, `#` comments), so a
  repository that kept one measured table inside its copy of the runner keeps
  the table as data and runs this file in place. A tier with no row is refused
  (exit 2).

### Changed

- **A failing tier keeps its own status.** `--refuse-skips` overwrote it with
  66; both gates now refuse only a run that otherwise passed.

## [0.3.2] — 2026-10-06

### Changed

- **The family's scripts run in place; no repository keeps a copy** (#212).
  Every script works on the repository it is run from (`FS_CORE_CALLER`,
  else the git top-level of the current directory), so a repository runs
  `bash ../rust-fs-core/scripts/NAME.sh` from the checkout beside it, at the
  version it pins, and a bump upgrades the scripts with nothing to recopy.
  `family-check` now refuses a committed `scripts/core.sh` or
  `scripts/tier.sh`, the two wrappers that existed only to find this crate,
  and any call through them. `scripts/core.sh` stays here for repositories
  still on an older version.
- **One tier runner for the family.** `scripts/tier.sh` logs in the caller's
  `tmp/logs/` and takes `--refuse-skips`, the check three repositories had in
  their own copies, failing a run that printed `SKIP:` lines (exit 66).

### Fixed

- **`agents-core-check` checks the caller's AGENTS.md.** It found the guide
  beside itself, so run in place from another repository it checked this
  crate's guide and passed whatever the caller's said.

## [0.3.1] — 2026-10-06

### Added

- **`scripts/core.sh release-notes VERSION`: a release's notes are its
  CHANGELOG section** (#209). It prints the `## [VERSION]` section, a link
  to the diff from the previous version and the provenance line, and refuses
  a version the CHANGELOG does not describe. `release.yml` runs it before
  `cargo publish`, so such a tag stops before anything is uploaded, and uses
  it as the GitHub release's body; the shared `release-cli.yml` does the same
  before building a tarball. Releases used to say only "See CHANGELOG.md".
- **`scripts/core.sh changelog-draft [--write]`: a draft entry from the
  commits since the newest tag.** Squash subjects become Added (`feat:`),
  Fixed (`fix:`) and Changed bullets, each linking its pull request, release
  commits skipped; `--write` puts them under `## [Unreleased]`. A starting
  point: the explanation of a breaking or visible change is still written by
  hand.

## [0.3.0] — 2026-10-06

### Changed

- **Published as `rust-fs-core`, the repository's name.** The crate was
  `am-fs-core` up to 0.2.24, which stays on crates.io pointing here. A
  dependent changes one line, `am-fs-core = "0.2"` to `rust-fs-core = "0.3"`;
  the import (`fs_core`) and the C symbols are unchanged. The version moves
  to 0.3.0 so the new name starts on a version the old one never had.
- **`scripts/core.sh` finds core under either name** while the family moves,
  so a consumer still on `am-fs-core` and one already on `rust-fs-core` both
  resolve it.

## [0.2.24] — 2026-10-06

### Changed

- **The last version published as `am-fs-core`.** The crate is renamed to
  `rust-fs-core`, the repository's name; every later version is published
  under that name only. The code is 0.2.23's; only the description and the
  README change, to say where the crate went. The import (`fs_core`) and the
  C symbols are unchanged.

## [0.2.23] — 2026-10-03

### Added

- **`.github/workflows/release-cli.yml`: the one copy of the release
  tarball's package, attest and attach jobs** (#193, #202). Each repository
  that ships command-line tools carried its own `package-cli` matrix and
  attest-and-attach job in `release.yml`, and the copies drifted. This is a
  `workflow_call` workflow taking the caller's `core-ref` and `toolchain`: it
  builds on darwin-arm64 and linux-x86_64 with a read-only token, runs
  `scripts/core.sh package-cli` after a locked release build, and one job
  holding the write grants refuses anything but the two tarballs, attests
  them and attaches them to the caller's tag. A caller pins it by commit SHA
  and passes this release's tag as `core-ref`.
- `tests/release_cli_workflow.rs` reads the workflow as YAML and fails on
  each property a caller relies on, with one mutation per property.

## [0.2.22] — 2026-10-03

### Fixed

- **`family-check` refuses a `scripts/core.sh` that is not executable**
  (#200). It compared the caller's copy with `cmp`, which reads bytes and not
  the mode, so a copy that lost its executable bit in a conflict resolution
  passed and then failed with `Permission denied` where a guest suite ran it
  directly. Where git tracks the file, the mode git records decides, because
  the mode on disk depends on `core.fileMode`; otherwise the disk's does.

## [0.2.21] — 2026-10-03

### Fixed

- **`ci-gate` fails an aggregate whose steps never read a result it needs**
  (#198). It held `ci-ok`'s `needs:` to every job, but not what the step did
  with them, and three repositories had a step that judged a hand-kept list
  leaving out `semver`: a failing semver job left `ci-ok` green and the gate
  passed. The steps must now read `toJSON(needs)` or `needs.*.result` as a
  whole, or each need's own `needs.<job>.result`; a need none of them reads
  is named. A script handed `toJSON(needs)` is trusted with it -- the gate
  cannot see inside the script.

## [0.2.20] — 2026-10-03

### Added

- **`scripts/core.sh stage-siblings` and `scripts/core.sh guest-rust-run`:
  the one copy of the rest of a driver's test-VM Rust layer** (#195). Five
  Linux drivers carried the same staging in their `test:vm` task and the same
  head of `scripts/guest-suite.sh`, differing only in the filesystem's name.
  `stage-siblings SHARE SIBLING... [-- COMMAND...]` runs on the host: it
  stages each path sibling's HEAD on the VM share, replacing what was staged
  before, refuses a sibling that is not checked out or has no commit and a
  share that is not a directory, and then runs the guest command with
  chore's `CLI_ARGS` less `--verbose`/`-v`, unglobbed. `guest-rust-run NAME
  SHARE SIBLING... -- COMMAND...` runs in the guest: it refuses outside the
  VM, links each staged sibling beside the caller (pointing a stale link
  back, refusing a real directory in its place), exports the toolchain and
  build directories under `/var/lib/NAME-rust` and `/var/cache/NAME-target`,
  installs the pinned toolchain through `guest-rust-toolchain`, and runs the
  suite with its status. They answer `--version` with
  `rust-fs-core-stage-siblings 1` and `rust-fs-core-guest-rust-run 1`.
- `family-check` refuses a committed `scripts/stage-siblings.sh` or
  `scripts/guest-rust-run.sh`, and a workflow, `chores.yml` or script that
  runs one directly.

## [0.2.19] — 2026-10-02

### Added

- **`scripts/core.sh package-cli VERSION LABEL [TARGET-DIR]`: the one copy of
  the release tarball's packaging** (#193). Ten repositories each carried a
  `scripts/package-cli.sh` and a test of it, ten different files holding
  three policies for which names go in the tarball; one never moved to the
  multi-call layout and shipped a single tool for a whole release. The family
  script is the union of what the copies did -- the install-prefix layout,
  every dotted name a relative symlink to `bin/<repo>`, a page per name in its
  manual section and one per subcommand beside it, the zsh, bash and fish
  completions, `share/<repo>/CAVEATS` of at most four lines, the licences, and
  every name answering `--help` and `--version` as `<name> (<crate>)
  <version>` -- checked from the unpacked tarball, with no tarball left behind
  on any failure, not even a previous run's. What differs between
  repositories is read from the caller's `Cargo.toml` under
  `[package.metadata.package-cli]`: `names` (each dotted name and its man
  section), `licenses`, and optionally `caveats`. The names written there and
  the ones the binary lists must agree as sets, in any order, and every list
  is compared in the C locale -- a bare `sort` failed correct tarballs in
  eight repositories' tests this week. A page in a section no name has, a
  completion for a name not shipped, or any other file outside the layout is
  refused. It answers `--version` with `rust-fs-core-package-cli 1`.
- `family-check` refuses a committed `scripts/package-cli.sh`, and a
  workflow, `chores.yml` or script that runs one directly.
- `tests/package_cli.rs` runs it from caller trees against a stand-in binary
  that behaves, and one for each way a build can be wrong.

## [0.2.18] — 2026-10-02

### Added

- **`ci-gate` is a family script, served by `scripts/core.sh`.** Eleven
  repositories each committed a byte-identical `scripts/ci-gate.sh`, and the
  three that had none had nothing holding their required checks to `ci-ok`.
  It now runs against the CALLER's `ci.yml` and `.github-guard`
  (`FS_CORE_CALLER`), answers `--version` with `rust-fs-core-ci-gate 1`, and
  every repository runs it as `bash scripts/core.sh ci-gate`. The
  `CI_GATE_*` overrides are unchanged, and their paths are relative to the
  caller.
- `scripts/core.sh family-check` refuses a committed `scripts/ci-gate.sh` and
  a workflow, `chores.yml` or script that runs one, as it already did for
  `test-floor` and `semver-check`.

### Fixed

- **`.github-guard` is read as github-guard reads it**, with `git config
  --get-all checks.required`: one check per `required =` line, kept whole. The
  gate split each value on whitespace, so `full test suite (fixtures +
  integration)` was reported as six checks that do not exist, a trailing
  `; comment` git ignores was read as more checks, and a `required =` under
  some other section counted. A guard git cannot parse now fails, by name.

## [0.2.17] — 2026-10-02

### Added

- **`scripts/core.sh guest-rust-toolchain`: the one copy of the toolchain
  install a driver's test VM runs** (#190). Five Linux drivers each installed
  the guest's Rust toolchain in their own `scripts/vm-setup.sh`, and only one
  of the five recovered from an install a reaper or deadline interrupted; on
  the other four that wreckage, on a disk that outlives `vm:down`, broke every
  later `chore test:vm` until the VM was destroyed. The family script installs
  the channel the caller's `rust-toolchain.toml` pins, with rustfmt and clippy
  on the minimal profile, into a `RUSTUP_HOME`/`CARGO_HOME` the caller must
  name; clears rustup's download and tmp caches first; removes a toolchain
  that failed to install and tries once more, printing the first failure;
  fetches rustup again when the one on disk cannot answer `--version`; and
  holds a lock, because every worktree of a project shares one guest. It
  answers `--version` with `rust-fs-core-guest-rust-toolchain 1`.
- `family-check` refuses a committed `scripts/guest-rust-toolchain.sh`, and a
  workflow, `chores.yml` or script that runs one directly.
- `tests/scripts/test-guest-rust-toolchain.sh` drives the install through
  each kind of wreckage against a stub rustup that refuses the way the real
  one was measured refusing.

## [0.2.16] — 2026-10-02

### Added

- **The family scripts are this crate's, and every repository runs them from
  here.** `scripts/test-floor.sh` and `scripts/semver-check.sh` now run
  against the CALLING repository -- its `tmp/logs/`, its `Cargo.toml` -- and
  answer `--version` (`rust-fs-core-test-floor 1`,
  `rust-fs-core-semver-check 1`). `scripts/core.sh` is the one file a
  consumer carries: it finds this crate and runs the script named. The floor
  is the union of what the consumers' copies did: it survives a log with no
  result line, counts cargo-semver-checks' lints with colour stripped, and
  with `--refuse-ignored` fails a tier that ignored a test. `--targets FILE
  TIER` checks a floor per integration target, so a suite that empties from
  the inside cannot hide inside a healthy total (rust-fs-btrfs's per-target
  floors, now everyone's).
- **`scripts/core.sh family-check`** fails a repository that commits a copy of
  a family script, carries a `scripts/core.sh` that differs from this one, or
  runs a local `scripts/test-floor.sh` / `scripts/semver-check.sh` from a
  workflow, `chores.yml` or script. Every repository runs it in CI, so a copy
  cannot come back unnoticed.
- `tests/family_scripts.rs` runs every one from a caller tree, the way
  consumers do, and proves the bootstrap refuses a missing core and a script
  with the wrong `--version`.

## [0.2.15] — 2026-09-30

### Fixed

- **`generate man|completions` takes its SHARE directory as a path.** A
  directory whose name is not UTF-8 now reaches the filesystem instead of
  being refused by clap as a usage error with status 2. One driver's copy of
  the plumbing had gained this fix after the copies were reconciled into
  `fs_core::cli`, so it is carried here before that copy is deleted.

- **`doctor` asks a busy program again instead of calling it foreign.**
  Linux refuses to run a file something still holds open for writing
  (ETXTBSY) — an install still copying it into place, or any process that
  forked while it had the file open — and `doctor` took that refusal for a
  program that is not ours. It now retries for up to five seconds. The
  release run of v0.2.14 failed on exactly this in its own test suite.

## [0.2.14] — 2026-09-30

### Added

- **`fs_core::cli`, behind a new `cli` feature: the command-line plumbing the
  family's tools share** (#177). Dispatch on `argv[0]`, the `<tool> (<crate>)
  <version>` line, `<repo> doctor`, JSON results with `--text` as the opt-out,
  the structured error on stderr and its exit statuses, and `generate
  names|man|completions`. It was a directory every tool carried by hand
  (`src/cli/common/`), and the copies had drifted; this is their superset,
  with each drift settled once:
  - `doctor` reads a program's `--version` answer while the program runs.
    Most copies read it only after the program exited, so a program printing
    more than a pipe holds blocked, ran out the probe's five seconds and was
    reported as somebody else's.
  - The entry point's `--help` examples are aligned on the longest command.
    Most copies used fixed spacing, which misaligned as soon as a verb was
    longer than `mkfs`.
  - `--json`/`--text`: the one given last on the command line wins, as the
    contract always said. With the switches global, clap copies each level's
    switch into the other, so every copy answered text for `--text … --json`
    across a subcommand. A `--text` after `--` is data, not a switch.
  - `generate man|completions` is part of every tool, not only some.
  - A new `cli::respond` returns what would be printed and the status
    without printing it, so the contract is tested in-process.

  clap, clap_complete and clap_mangen are optional and reached only through
  the feature: the default build, and the static library, gain nothing
  (`tests/cli_feature_is_opt_in.rs` refuses otherwise).

- Releases carry a build-provenance attestation: the published `.crate` is
  attached to the GitHub release for its tag, checked first against the
  crates.io checksum, and verifiable with `gh attestation verify` (see the
  README, "Verifying a release").

### Changed

- **An over-budget verdict says where the rule is.** Exit 65 is a status a
  reader meets having read nothing else, and "raise the measured budget
  deliberately" does not say what a deliberate raise has to carry. The verdict
  now names `docs/output-budget.md`, which gained the section that answers it:
  a budget is a measurement, so a raise carries the measurement that justifies
  it, and neither silencing the run nor bypassing the wrapper is a way to meet
  one. The two older copies of this script ended the same verdict with a
  pointer of their own; core dropped it when it became the canonical copy
  (#153).

### Fixed

- **A verdict that could not be written is no longer reported as a failing
  tier.** `scripts/output-budget.sh` ended with the verdict `printf`, so that
  `printf`'s status became the script's: with stdout closed or full, a passing,
  in-budget run exited 1 with nothing in the log to explain it —
  `printf: write error: Bad file descriptor`, measured. This script's status is
  a claim about the command it wrapped, so it now exits 0 explicitly. The write
  error still reaches stderr; it has stopped being attributed to the tests
  (#153).

- **`docs/output-budget.md` describes the family as it is.** It still named the
  vendored copies #153 has since deleted, a `chore ci:gate` task that was
  reverted in favour of this repository's own `scripts/ci-gate.sh`, a
  `rust-fs-ntfs/scripts/resolve-output-budget.sh` that no longer exists, and
  the guest-transfer blocker that #153 itself retracted. Measured from every
  repository's default branch: this is now the only one that commits the
  script.

## [0.2.13] — 2026-09-26

### Changed

- **A failing tier says where its log is instead of reading it aloud.** The
  wrapper printed forty lines of tail on every failure. That is right for a
  person at a terminal and wrong for the reader who pays most: an agent
  re-reads its whole transcript on every later step, so those lines are paid
  for many times over — and they are rarely the forty that matter, because the
  assertion is usually further up the log than its last page.

  A failure now prints the verdict, the exit status, the log's path and its
  line count. `--tail N`, or `OUTPUT_BUDGET_FAIL_TAIL=N`, brings the old
  behaviour back for whoever is watching. A verbose run prints no tail at all,
  because it already streamed the run. This matches `fs-linux-test-harness`
  4b8e91b, which made the same change to the copy this script came from.

- **A superseded `FLTH_*` variable is reported rather than ignored.** The
  wrapper's variables became `OUTPUT_BUDGET_VERBOSE` and
  `OUTPUT_BUDGET_FAIL_TAIL` when it moved here from the harness. That rename
  fails silently — the old name is simply not read, and the run stays quiet —
  so setting `FLTH_VERBOSE` or `FLTH_FAIL_TAIL` now prints which name replaced
  it. It is not honoured: a fallback would keep the old name alive in habits
  and documentation indefinitely.

  Consumers pinning this script by SHA-256 (`rust-fs-ntfs`'s
  `scripts/resolve-output-budget.sh`) must move their digest with this change.
  `--version` is unchanged at `rust-fs-core-output-budget 1`: the flags, the
  exit statuses and the verdict on a passing run are all the same.

## [0.2.12] — 2026-09-22

`v0.2.11` has a section of its own again, below. It was tagged without one,
and the entries were folded in here; which side of the tag each fell on is not
a guess, because `git log v0.2.10..v0.2.11` says exactly — so they have been
moved rather than left (#162).

### Added

- **`BlockDevice::set_len` and `BlockDevice::can_grow`: a device can be asked
  to change its own length.** #75 refused a write past the end of a
  `FileDevice`, and it was right to — `write_all` at a seeked offset extends a
  file, so the backing store grew while `size_bytes` went on reporting its
  construction-time length, and a caller bounding its reads by `size_bytes`
  (which is what `CachingDevice` does, clamping every block it fetches) could
  never reach the bytes it had just written (#70).

  What it did not do is leave anything in its place. Appending a block,
  cluster or grain and recording where it went is how all four image formats
  in this family allocate, and a write past the end was the only tool any of
  them had for the first half. Measured on this machine, each crate on its own
  unmodified `main`, `../rust-fs-core` swapped between the two refs:

  | crate | against core `main` | against `v0.2.10` |
  |---|---|---|
  | `rust-img-vhd` | 253 passed, **8 failed** | 261 passed, 0 failed |
  | `rust-img-qcow2` | 252 passed, **3 failed** | 255 passed, 0 failed |
  | `rust-img-vhdx` | 264 passed, **8 failed** | 272 passed, 0 failed |
  | `rust-img-vmdk` | 245 passed, **12 failed** | 257 passed, 0 failed |

  Every failure is one write landing exactly at the device's current end, e.g.
  `OutOfBounds { offset: 20480, len: 4096, size: 20480 }`. (#147 counted 7/3/1/1
  against an older `main`; the crates have moved since.) See #147 and #129.

  **NOT A BREAKING CHANGE.** Both methods are defaulted — `set_len` to
  `Err(Error::ReadOnly)` and `can_grow` to `false` — so every existing
  implementor in every sibling crate keeps compiling and keeps behaving
  exactly as it did. A device that cannot change its length does nothing at
  all to adopt this.

  **On `BlockDevice` rather than a separate `GrowableDevice` trait**, because
  of what the consumers hold: `Arc<dyn BlockDevice>`, at 15 sites in vhdx, 7
  in qcow2, 6 in vhd and 5 in vmdk. A `dyn` type cannot be bounded onto a
  second trait without downcasting through `Any`, which turns "this device
  cannot grow" into a failed downcast at all 33 of them. It is also the idiom
  this trait already uses for an optional capability: `write_at` defaults to
  `Err(ReadOnly)` and `is_writable` to `false`.

  **The contract is the atomicity, not the signature.** An implementation must
  leave the backing store, the number `size_bytes` reports and any cached view
  of the device agreeing when it returns. One that extends the file and leaves
  `size_bytes` stale is #70 under a new name, and it passes a naive test —
  the write succeeds and only a later cached read finds the hole. Measured
  with `CachingDevice::set_len` forwarding to the device and sweeping nothing:
  a 6000-byte file behind a 4096-byte cache, the short last block warmed,
  `set_len(8192)`, then one read across the old end returns
  `ShortRead { offset: 5000, want: 3000, got: 1000 }`.

  Implemented on:

  - **`FileDevice`**, for a handle opened read-write on a regular file.
    `can_grow` is false for a read-only handle and false for a **block device
    node**, whose length belongs to the kernel — `ftruncate` there is not a
    resize, and promising an image writer room it can never get would be
    worse than refusing. `size` is an `AtomicU64` now; `size_bytes` still
    takes no lock, and `set_len` publishes the NARROWER of the two lengths
    first so the declared size never exceeds the file's real length at any
    instant.
  - **`CachingDevice`**, which sweeps the entries its new length makes short,
    once either side of the device call, for the same reason and in the same
    shape as `write_at`. `size_bytes` already forwarded, so the number
    follows for free; the entries do not.
  - **The `Arc<T>` and `Box<T>` forwarding impls**, without which
    `Arc<dyn BlockDevice>` would answer the refusing default over a device
    that can grow — method resolution finds those impls before it derefs —
    and the whole change would have done nothing for the four crates it
    exists for.

  Everything else keeps the refusing default, deliberately and not as an
  oversight: `ReadOnlyDevice`, `CallbackDevice`, `OwnedSlice` and
  `OwnedRwSlice`. A slice's length is the window it was cut to.

  `BlockRead::size_bytes`'s contract is amended to match: the number still
  never follows its backing store, and `set_len` is now the one door through
  which a caller can move it. (#147, #129)

- **One check gates a merge, and it stands for every job.** `ci.yml` grows an
  always-run `ci-ok` job that `needs:` every other job in the workflow and
  fails when any of them failed, was cancelled or was *skipped*, and
  `.github-guard` now requires that one name instead of the five real check
  names it used to list. A renamed job, an added matrix leg or a job split in
  two no longer changes what gates a merge without anyone deciding to, and a
  required check that no job produces — which GitHub reads as permanently
  pending, with nothing to point at — can no longer be left behind by a
  rename. Every driver in this family depends on this crate, so a job that
  quietly stopped gating here reaches all of them. `scripts/ci-gate.sh` holds
  both halves to it, run by `chore check:ci-gate` and by CI directly.

### Changed

- **The CI gate is a `chore` task, not a crate, and not a test.** #157 put the
  aggregate-gate rules in `crates/am-ci-guard`, taken here as a
  `[dev-dependencies]` entry and called from `tests/ci_aggregate_gate.rs`. It
  worked and it was well tested, and it was still the wrong container twice
  over: the rules exercise nothing this crate ships — they parse a YAML file
  and compare strings, sitting beside tests that read superblocks and walk
  extent trees — and the `test` job enforces an executed-test floor, so a
  meta-test inflates the very count this repository uses to satisfy its own
  gate. Being a crate also dragged a pure CI concern into the cargo dependency
  graph: crates.io publishing, version pins, and entanglement with #147, none
  of which has anything to do with checking that a YAML file agrees with a
  config file.

  So #157 is reverted. This is a single-package repository again —
  `am-fs-core`'s name, version, `fs_core` lib, `staticlib`/`rlib`,
  `path = "../rust-fs-core"`, dependency list and 65-file `cargo package
  --list` are all exactly what they were before the workspace conversion.

  The rules briefly moved into `antimatter-studios/chore` as a `ci:gate`
  subcommand, and that was wrong for a third reason: `chore` is a
  general-purpose task runner this project merely consumes, and putting them
  there made cutting a `chore` release a prerequisite for a change here. That
  was reverted too, and `chore`'s history is as it was.

  They are now `scripts/ci-gate.sh`, run by a `chore check:ci-gate` task that
  names the script and nothing else — so the script is what can be tested,
  reviewed and run without `chore` at all — and by CI directly, since CI here
  does not install `chore`. Same four checks and the same two-way non-gating
  rule. It reads the workflow as YAML rather than scanning lines: a quoted
  key, a flow mapping and a `run: |` block whose contents look like a job key
  are all ordinary YAML a line scan reads wrongly.

  **`.github/actions/install-chore` stays.** It is
  antimatter-studios/chore#52 and it was never part of what was wrong here.

- `SliceGeometry::rebase`'s doc comment no longer claims a check against
  the parent that it never performed. It said it returned `None` "when
  the rebased offset would not fit on the parent at all"; there was no
  parent in scope, and the only thing tested was that the address fit in
  a `u64`. The C header made the matching promise, that the slice's
  addressable range "is `length` bytes", and now states the clamp.

## [0.2.11] — 2026-09-21

Reconstructed after the fact: the tag was cut without a section, and #162
tracked putting one back. The entries below are the ones `v0.2.10..v0.2.11`
carries — 52 commits — separated from `0.2.12`'s seven by the tag itself
rather than by recollection.

### Added

- **The test-output budget is now a packaged, canonical family asset.**
  `scripts/output-budget.sh` keeps passing test runs quiet while retaining
  complete logs, and `scripts/test-floor.sh` rejects a green run that did not
  execute the expected suite. The behavior is covered by tests, CI retains
  the logs and coverage report, and consumers can resolve the script from the
  published crate without cloning this repository.

- **The geometry arithmetic is fuzzed, on two tiers.** Nothing here
  parses a filesystem, so there is no structure to mutate: what this
  crate does is arithmetic on offsets and lengths that ultimately came
  from an image, in a release profile with `overflow-checks` off. So the
  input is read as *geometry* and each target asserts a **property**
  rather than merely surviving — a slice answers a read inside it with
  the parent's bytes from `start + offset`, `SliceReader` and
  `OwnedSlice` agree, and a cache answers exactly what the device under
  it would, including on the second read of the same range.

  That distinction is the point. "Arithmetic that wrapped in the release
  profile and answered a read inside a slice's own declared length with
  somebody else's bytes" is on the list of things the 2026-09-06 wave
  fixed by hand, and a target that only checked for panics would sail
  straight past it. Verified by injecting an off-by-one into `rebase`
  and a widened bound: both are caught as *wrong answers*, not crashes.

  The parent device is filled with a position hash rather than zeros,
  because a slice reading from the wrong offset returns bytes that are
  perfectly valid and belong somewhere else — only content that differs
  per position can tell the two apart, and
  `the_parent_pattern_distinguishes_every_offset` checks it actually
  does (#146).

### Fixed


- The release workflow now runs the suite under `--release` as well as
  debug, so the profile that gets published is tested (#111). It also
  sets `AM_FS_CORE_ALLOW_UNPRIVILEGED_SKIP`, as `ci.yml` does. Without it
  the next tag's test job would have failed in
  `tests/device_node_size.rs`, which was added after v0.2.10.
- `CachingDevice::stats()` and the constructors' `capacity` are
  documented. `stats()` is `(hits, misses)` over block lookups inside the
  cache: a read the cache bypasses (past the end, or spanning more than
  half the cache) moves neither, so `misses` is a lower bound on device
  reads (#123). `capacity` counts blocks, and `0` still caches one block
  rather than disabling the cache; doctests pin both (#124).
- A slice can no longer report more device than its parent holds. All
  three constructors — `SliceReader::new`, `OwnedSlice::new`,
  `OwnedRwSlice::new` — now ask the parent its size and clamp `length`
  to what is actually there, so `size_bytes()` is a fact rather than the
  caller's claim. It was stored verbatim and reported straight back, so
  `OwnedSlice::new(hundred_byte_device, 0, 1_000_000)` was a device that
  told every consumer it held a megabyte — and `size_bytes()` is the
  number the bounds checks in this crate, and the structures of every
  driver stacked on a slice, are sized from.

  Two things went wrong downstream of that lie, both now pinned by
  tests. A read inside the declared length but past the parent's real
  end was forwarded, so the caller got the parent's `ShortRead` with the
  parent's absolute offset and a non-zero `got`, with the readable
  prefix already copied into its buffer — the opposite of the "refuses
  before it touches the parent, `got: 0`, buffer untouched" contract the
  module documents. And a write past that end was forwarded too:
  `FileDevice::write_at` seeks and writes with no bounds check of its
  own, so an over-long RW slice over an image file returned `Ok` and
  EXTENDED THE FILE, 64 bytes becoming 72 in the test that now catches
  it.

  The length is clamped rather than the slice refused, because a
  partition table is bytes off the disk: a `dd` of the first part of a
  disk, or a table left stale after a shrink, both produce a last
  partition that runs off the end, and refusing it takes away the one
  thing someone with a truncated image wants. The rule is
  `slice::window_on_parent`, and `am-partitions` — which had to write
  this rule for itself, at the call site, because the constructor would
  not enforce it — can now use it instead of its own copy.

  A window whose `start` is at or past the parent's end has nothing
  behind it. The Rust constructors are infallible and make it a
  zero-byte slice; `fs_core_device_slice_ro` / `_rw` return NULL with a
  message saying which start and which parent size, because a zero-byte
  handle is honest and useless to debug — the mount that follows fails
  on its superblock read with no hint that the window was the problem.

  This closes the `start + offset + len` overflow in
  `SliceGeometry::rebase` at the root rather than with another
  `checked_add`: that sum can only leave a `u64` if `start + length`
  does, and `length` is now at most `parent_size - start`.

## [0.2.10] — 2026-09-06

### Changed

- `FileDevice` reads are positioned, and no longer take a lock. A read
  was `seek` then `read` under one mutex, so the file's cursor was
  shared state and two threads reading different offsets took turns —
  not because the device could not serve them at once, but because one
  would have moved the other's cursor. Unix uses `pread`, which takes
  the offset as an argument, so readers genuinely overlap. Windows keeps
  the lock, because its `seek_read` does move the file pointer. Writes
  keep it on both, since a write is still seek-then-write and a partial
  one must not have another writer's seek land inside it.

## [0.2.9] — 2026-09-06

### Fixed

- `CachingDevice` reads the last block of a device without running off
  the end. It always fetched a whole block, so a device whose length is
  not a multiple of the block size failed on its final block — and a
  device shorter than one block failed on the very first read. That is
  not a corner case: `am-fs-squashfs` takes its block size from the
  archive superblock, usually 128 KiB, and a small image is a few
  kilobytes whole, so caching one failed immediately. Short blocks are
  now fetched at their real length and cached that way. A read running
  past the end of the device is still an error, handed to the device to
  refuse, rather than being served short with no error.

## [0.2.8] — 2026-09-06

### Changed

- `CachingDevice` serves a read from the blocks it falls in, whatever
  its size or alignment. It cached only a read that was exactly one
  aligned block and passed everything else straight through, which is
  almost every metadata read a driver makes: measured against an XFS
  image, the average read was 1040 bytes against a 4096-byte block, so
  the cache was bypassed by the traffic it exists for. A read spanning
  more than half the cache still passes through, because caching it
  would evict everything to hold bytes the caller already has.
- A cache of one block no longer declines every read. The pass-through
  rule was "spans more than half the capacity", which one block against
  a one-block cache always does, so the smallest cache anybody could
  ask for silently did nothing.

## [0.2.7] — 2026-09-06

### Added

- `CountingDevice` — one instrument for measuring what a driver asks of
  its device. Wraps a `BlockRead`, counts calls and the bytes they
  asked for, and can be reset so a mount's own reads are not charged to
  the operation being measured. Both counters matter: a change that
  halves reads and doubles bytes is a readahead that guessed wrong, and
  one number alone would call it a win.
- `CachingDevice::read_only` — the cache can wrap a device that is only
  read. It required an `Arc<dyn BlockDevice>`, and every driver in this
  family mounts through an `Arc<dyn BlockRead>`, so a read-only mount
  could not use it at all: four of the six drivers cached nothing, not
  by choice but because it was not expressible. A write to such a cache
  is `Error::ReadOnly`; a flush succeeds, because nothing was written.

## [0.2.6] — 2026-09-06

### Added

- `ffi::panic_message` is public. Every other crate in the family guards
  its C entry points with its own `catch_unwind` and, having no way to
  reach this, reported a panic as `"panic in <function>"` — the name of
  the function that was running, which the caller already knew, in place
  of the message, which is the only part it did not. The guards
  themselves stay private to each crate: each records into its own
  thread-local, which is what its own C callers read.

## [0.2.5] — 2026-09-06

### Fixed

- A slice no longer rebases a read off the end of its parent. Turning an
  offset inside a slice into an offset on the parent was deliberately
  unchecked, on the argument that a slice built with a nonsense start
  would overflow there rather than quietly read elsewhere — but
  overflow-checks is off in the release profile these crates ship, so
  the addition wrapped and did exactly what the argument said it
  avoided. A slice starting at 2^63 and declared 2^63 + 51200 bytes
  long, which is what a GPT entry of `starting_lba` 2^54 and
  `ending_lba` 2^55 + 99 produces, answered a read inside its own
  declared length with `Ok` and the parent's bytes from offset 5000. A
  slice's geometry comes off the disk, so a start and a length that add
  past 2^64 are an ordinary thing to be handed.

## [0.2.4] — 2026-09-04

### Changed

- **One callback convention, and one test device.** The C callback surface had
  drifted into more than one convention for the same idea; it is now stated
  once. Four separate in-test block devices — which had quietly diverged on
  what a short read means — collapse into one, so a driver's tests and this
  crate's tests now agree about the device they are testing against.
- **Bounds errors say which bound was crossed.** A caller who overran a device
  got an error that did not distinguish "past the end" from "not aligned",
  which is the difference between a bug in the caller and a corrupt image.

### Fixed

- **An FFI guard that keeps the panic message.** The `catch_unwind` boundary
  turned every panic into a bare error code, discarding the message. A panic
  crossing an FFI boundary is already the worst case to debug; losing what it
  said made it worse.

## [0.2.3] — 2026-08-29

### Added

- Push/PR CI with a coverage gate, and the lint gate can now be run locally —
  the same one CI runs, so a green local run means something.
- `Cargo.lock` is committed and the gate commands pass `--locked`, with a
  pre-commit hook that refuses unpinned or stale dependencies. A release built
  from a floating dependency is not reproducible.

## [0.2.2] — 2026-06-09

### Changed

- Pinned toolchain moves from 1.94.1 to 1.95.0. Every crate in this family
  moves its `rust-toolchain.toml` in lockstep; a straggler links two copies of
  `_rust_eh_personality` into any consumer that binds both.

### Added

- Coverage for the pure functions that had none.

## [0.2.1] — 2026-05-12

### Changed

- CI actions bumped to node24-capable versions.

## [0.2.0] — 2026-05-12

### Added

- **`BlockReadStreamer`**, plus a `Read`/`Seek` adapter over `BlockRead`, so a
  consumer that wants a stream no longer has to write its own cursor over the
  block interface.
- Integration coverage across the public API.
- Release-on-tag pipeline using trusted publishing.

## [0.1.0] — 2026-05-10

### Added

- Initial release: the block-device abstraction the filesystem drivers share.
- `fs_core_device_from_callbacks`, so a host that owns the I/O (an FSKit
  extension, a WinFSP driver) can hand this crate a device without this crate
  knowing how the bytes are fetched.
- `OwnedRwSlice` and the `fs_core_device_slice_ro` / `_rw` C ABI, for
  addressing a partition inside a whole-disk device.

[Unreleased]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.8.1...HEAD
[0.8.1]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.7.2...v0.8.0
[0.7.2]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.7.1...v0.7.2
[0.7.1]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.7.0...v0.7.1
[0.7.0]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.5.2...v0.6.0
[0.5.2]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.4.6...v0.5.0
[0.4.6]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.4.5...v0.4.6
[0.4.5]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.4.4...v0.4.5
[0.4.4]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.4.3...v0.4.4
[0.4.3]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.4.2...v0.4.3
[0.4.2]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.17...v0.4.0
[0.3.17]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.16...v0.3.17
[0.3.16]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.15...v0.3.16
[0.3.15]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.14...v0.3.15
[0.3.14]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.13...v0.3.14
[0.3.13]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.12...v0.3.13
[0.3.12]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.11...v0.3.12
[0.3.11]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.10...v0.3.11
[0.3.10]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.9...v0.3.10
[0.3.9]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.8...v0.3.9
[0.3.8]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.7...v0.3.8
[0.3.7]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.6...v0.3.7
[0.3.6]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.5...v0.3.6
[0.3.5]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.4...v0.3.5
[0.3.4]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.3...v0.3.4
[0.3.3]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.2...v0.3.3
[0.3.2]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.24...v0.3.0
[0.2.24]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.23...v0.2.24
[0.2.23]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.22...v0.2.23
[0.2.22]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.21...v0.2.22
[0.2.21]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.20...v0.2.21
[0.2.20]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.19...v0.2.20
[0.2.19]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.18...v0.2.19
[0.2.18]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.17...v0.2.18
[0.2.17]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.16...v0.2.17
[0.2.16]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.15...v0.2.16
[0.2.13]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.12...v0.2.13
[0.2.12]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.11...v0.2.12
[0.2.10]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.9...v0.2.10
[0.2.9]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.8...v0.2.9
[0.2.8]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.7...v0.2.8
[0.2.7]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.6...v0.2.7
[0.2.6]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.5...v0.2.6
[0.2.5]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.4...v0.2.5
[0.2.15]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.14...v0.2.15
[0.2.14]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.13...v0.2.14
[0.2.11]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.10...v0.2.11
[0.2.4]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.3...v0.2.4
[0.2.3]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/antimatter-studios/rust-fs-core/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/antimatter-studios/rust-fs-core/releases/tag/v0.1.0
