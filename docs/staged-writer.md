# Staged streaming writes for large files

Status: **core half implemented, driver routing open** (issue #550, owner
approved 2026-12-31). `fs_core::cli::transfer` now has `StagedSource`,
`SpoolLimits`, `FileSink::preflight` and `import_stream_known`, with focused
tests in `tests/transfer_import.rs`. Driver write CLIs still call their
slice-based methods; the per-driver work in "Order of work" remains. `RangeSink`
and the three open decisions below are still design. Where this says "today",
it describes the drivers' behavior when the design was written (2026-12-04).

## The problem

The ext4, Btrfs, XFS, NTFS and bcachefs drivers each have a single-file write
command (`fs.<fmt> IMAGE write PATH < input`, some with `--at OFFSET` or
`--from FILE`). Four of them read the whole input into a `Vec<u8>` before they
open the image, then make one slice-based library call:

| Driver | Command today | Input held | Library call |
|---|---|---|---|
| ext4 | `write`, `write --at` (`src/cli/ext4/fs.rs`) | whole stdin in memory | `apply_replace_file_content(&[u8])`, `apply_pwrite_ino(&[u8])` |
| Btrfs | `write` (`src/cli/btrfs/fs.rs`) | whole stdin in memory | slice write |
| NTFS | `write`, ranged write (`src/cli/ntfs/fs.rs`) | whole stdin in memory | `write_file_contents(&[u8])` |
| bcachefs | `write` (`src/cli/fs_write.rs`) | whole stdin, or `std::fs::read(--from)` | `write_file` / `create_file(&[u8])` |
| XFS | `write`, `write --at` (`src/cli/xfs/fs.rs`) | spooled to a synced host temp file | one-extent create, or same-length overwrite |

A 1 TB input needs about 1 TB of memory, plus `Vec` growth. Reading everything
first is how they get their guarantees. A producer that fails, or an input
that does not fit, is found out before the image is opened, so the image stays
byte-identical. Writing in increments instead would lose that, and change
free-space preflight and failure recovery too. That's why the fix needs a design,
not just a loop.

Core already contains most of the answer. `transfer import`
(`src/cli/transfer_import.rs`) streams a reader into a driver's
**`FileSink`**, a per-file staging transaction: `stage` makes a private name
beside the destination, `write_at` takes contiguous chunks of at most `CHUNK`
(1 MiB), `persist` makes the staged file durable, the optional `read_at`
verifies it, and `publish` renames it over the final name. Any failure calls
`abort`, which removes the staging and leaves the final name as it was. Memory
is one `CHUNK`. All five drivers above implement `FileSink`. The write
commands just don't use it.

So this design does three things:

1. It adds a **known-length staged source** in core, which turns any reader into
   bytes of a known length using bounded memory, before the image is touched.
2. It routes the drivers' **replace** writes through `import_stream` and their
   existing `FileSink`.
3. It sets out the **ranged write** (`--at`) semantics explicitly, per driver
   capability.

The existing slice methods stay. Everything here is additive.

## Terms

- **Unchanged image**: the image is byte-identical to its state before the
  command, as `sha256sum` would show. This guarantee is stronger than
  "unchanged namespace".
- **Unchanged namespace**: every name, its content and its metadata read back
  as they were. Free-space maps, the journal and allocation hints may differ.
  This is what `FileSink::abort` gives once staging has begun.
- **Publish**: the single step after which the new content is visible under
  the final name. It is atomic at the format level (a journalled or
  copy-on-write rename) and leaves either the old file or the new file.

## 1. The known-length staged source (core)

```rust
// fs_core::cli::transfer (feature `cli`), beside import_file.

/// Input of known length, held in bounded memory, read before the image opens.
pub enum StagedSource {
    /// A regular host file: its length and identity come from the open handle.
    File { file: File, len: u64, identity: SourceIdentity },
    /// A nonseekable reader (a pipe, a socket, a terminal), copied into an
    /// unnamed, synced host spool file in CHUNK reads.
    Spool { file: File, len: u64 },
}

impl StagedSource {
    /// Stdin, or a named file. A regular-file stdin (`< big.bin`) is used in
    /// place, with no spool. Anything else is spooled.
    pub fn from_stdin(limits: SpoolLimits) -> Result<Self, CliError>;
    pub fn from_path(path: &Path) -> Result<Self, CliError>;
    /// Any reader. Tests use this with a counting reader.
    pub fn spool(reader: impl Read, limits: SpoolLimits) -> Result<Self, CliError>;
    pub fn len(&self) -> u64;
    /// A reader from offset zero, checking the source has not changed.
    pub fn reader(&mut self) -> Result<impl Read + '_, CliError>;
}

pub struct SpoolLimits {
    /// Refuse before the image opens once the spool passes this many bytes.
    /// Defaults to the image's own size. Input bigger than the image cannot
    /// fit, so a runaway producer never fills the host disk.
    pub max_len: Option<u64>,
    /// Spool directory. Default: `$TMPDIR`. `--spool-dir` overrides it.
    pub dir: Option<PathBuf>,
}
```

The spool is the one XFS already uses (`open_spool` / `spool_input`), moved into
core: it is created `O_EXCL` with mode 0600, unlinked straight away (the code
checks the name is really gone), filled in `CHUNK` reads, then `sync_data`'d. Memory
is one `CHUNK`. A stdin read error, a spool write or sync error, cancellation, or
going over `max_len` is reported **before the image is opened**, so the image
stays unchanged. A host without room for the spool fails the same way.

`--no-spool` is the opt-out for when a host copy is unwanted, for example when the
input is larger than the host's free space. It streams straight into the staging
sink with an unknown length. The guarantee then drops to an unchanged namespace,
and space is checked chunk by chunk (`check_space` with `size: None`), as
`transfer import` from stdin does today. The command's help says so.

## 2. Replace writes: create a file or replace a whole file

```text
StagedSource ──(len known)──▶ preflight ──▶ stage ──▶ write_at × ⌈len/CHUNK⌉ ──▶ persist ──▶ [verify] ──▶ publish
                                  │            │                 │                    │                        │
                             refuse: image   abort: namespace unchanged (staging removed)            old or new, never both
                             not opened for
                             writing
```

The driver's `write` command becomes:

```rust
let mut source = StagedSource::from_stdin(limits)?;          // image not open yet
let len = source.len();
import_stream_known(&mut source, Some(&mut sink), path, /*replace*/ true, len)?;
```

`import_stream_known` is `import_stream` with `size: Some(len)` and a
**preflight hook** that runs before `stage`:

```rust
pub trait FileSink {
    // ... existing methods unchanged ...

    /// Decide, on a read-only view, whether a file of `len` bytes could be
    /// staged and published at `path`: the parent exists, the name is legal,
    /// an existing target is a regular file, the format can hold `len`, and
    /// `space(len)` fits. Called before `stage`, so a refusal never opens the
    /// image for writing. The default accepts, which keeps today's behaviour.
    fn preflight(&mut self, path: &Path, len: u64, replace: bool) -> Result<(), CliError> {
        Ok(())
    }
}
```

`preflight` is the only new trait method, and it has a default, so the sinks in
the five drivers keep compiling unchanged. The drivers do need to implement
`space`. None of the five does today, so an oversized input is found only by
`ENOSPC` partway through, *after* staging has begun. Under this design, a
driver whose `write` is routed through the sink must implement `space`, so
oversized input is refused with the image unchanged.

### What a crash leaves, at each step

| Point of failure | Image | Final name |
|---|---|---|
| While reading the input or spooling it, or on going over `max_len` | unchanged (never opened) | old |
| `preflight` refuses (no space, bad name, not a regular file) | unchanged (opened read-only) | old |
| After `stage`, during `write_at`, before `persist` | staged file may exist under its private name; `abort` removes it. After a power cut, it is left for the driver's recovery or `fsck` to collect | old |
| Error, cancellation or crash after `persist`, before `publish` | staged file persisted under its private name; `abort` removes it | old |
| During `publish` | the journal or CoW commit decides | old **or** new, never a mixture |
| After `publish` | new file durable | new |

A staged file that a crash left behind has a recognisable private name (the
drivers' sinks already use one). Removing it is a separate, later item:
`fsck` or the next `stage` in that directory collects it. It is never treated
as user data.

## 3. Ranged writes (`write --at OFFSET`)

A ranged write changes part of an existing file. On a format that overwrites
data in place, "the old bytes or the new bytes, never a mixture" costs a copy
of the whole file, so the design makes the choice explicit rather than
implied. Every ranged write first gets a `StagedSource`, so its length is known,
and is preflighted read-only: the target exists, is regular and not
encrypted, `OFFSET + len` fits the format, and the growth fits in free space.
Every refusal leaves the image unchanged, as ext4's `write_at` already ensures.
After that, the driver reports one of three capabilities:

```rust
pub enum RangeAtomicity {
    /// Chunks are written in place, each through its own metadata
    /// transaction. A crash can leave a prefix of the new bytes. These are
    /// POSIX `pwrite` semantics, and they are documented in the command's help.
    Torn,
    /// The whole range is written to new blocks, and one commit switches the
    /// file to them. A crash leaves either the old or the new content.
    Transactional,
    /// Not supported for this file (for example XFS asked to append).
    Refused(&'static str),
}

pub trait RangeSink {
    fn atomicity(&self, path: &Path, at: u64, len: u64) -> RangeAtomicity;
    fn preflight(&mut self, path: &Path, at: u64, len: u64) -> Result<(), CliError>;
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<(), CliError>; // ≤ CHUNK
    fn commit(&mut self) -> Result<(), CliError>;
    fn abort(&mut self) -> Result<(), CliError>;
}
```

`--atomic` asks for old-or-new. A `Transactional` driver gives it at no extra
cost. A `Torn` driver gives it by **copy-on-stage**: it stages a copy of the
whole file through the existing `FileSink` (reading the old file in `CHUNK`
pieces, splicing in the new range from the `StagedSource`), then publishes it
with the atomic replace. That costs the file's size in time and free space
(`space` is checked for the whole copy), and the help says so. Without
`--atomic`, a `Torn` driver keeps today's in-place behaviour, but streamed:
memory is one `CHUNK`, and the help already documents that an interrupted
write can leave a mixture.

## How each driver maps to it

| Driver | Replace (`write`) | Atomic replace | Ranged (`--at`) | Notes |
|---|---|---|---|---|
| ext4 | `FileSink` (`TreeImport`): private name, contiguous writes, jbd2 commit, journalled same-directory rename | yes | `Torn` in place (`apply_pwrite_ino`, streamed); `--atomic` by copy-on-stage | needs `space` and `preflight` |
| Btrfs | `FileSink`: CoW extents, one transaction commit, rename | yes | `Transactional`: new extents, one tree commit | needs `space` (estimating metadata) |
| bcachefs | `FileSink`: btree update, rename | yes | `Transactional`: new extents, one journal flush | `--from FILE` becomes `StagedSource::File` with no spool |
| XFS | `FileSink`; `write` already spools | yes | `Torn` (same-length overwrite only); append and shorten stay `Refused` | the one-extent limit still applies; streaming removes the memory cost, not the limit |
| NTFS | `FileSink`: `rename_io` for a new name | **no** | `Torn` in place | replacing an existing name refuses until an atomic replace exists (rename over a name means rewriting `$FILE_NAME` and the index entry in one `$LogFile` transaction); new files stream at once |
| FAT, exFAT | not covered by #550 | no | `Torn` | no journal. Without a sink, these keep their slice API |

Where a driver lacks atomic replace, `write` on an existing name stays a
refusal (exit 3). It never falls back to unlink-and-create.

## Tests that would prove it

Core, without any driver:

- **Bounded memory**: a `CountingReader` yields 1 TiB of a repeating pattern
  without allocating it. Spooling it into a sparse spool file, or streaming it with
  `--no-spool` into a `MemorySink` test double that records only lengths and
  hashes, keeps the reader's largest single read at most `CHUNK`. A tracking
  allocator in the test measures peak heap below a fixed budget (for example 4 MiB).
- **Read failure leaves the image unchanged**: a reader that fails at byte N
  (N = 0, `CHUNK`-1, `CHUNK`, `CHUNK`+1, end) produces an error, the sink
  records **no** `stage` call, and the image file's hash is identical.
- **Oversized input**: `max_len` of 10 MiB with an 11 MiB reader, and a sink
  whose `space` reports too little. Both refuse with no `stage` call and the
  image hash identical.
- **Ordering**: the sink records a call sequence that is always
  `preflight, stage, write_at*, persist, [read_at*], publish`, with `abort` after any
  failure. Cancellation at each step makes `abort` the last call and never `publish`.
- **Spool hygiene**: the spool has no directory entry while it is in use, is
  mode 0600, and is gone after success, failure and cancellation (the XFS tests
  move with it).

Per driver, on sparse fixtures (a 1 TiB sparse image, created with `set_len`):

- `write` of a `CountingReader` larger than free space refuses before staging
  and leaves the image hash unchanged.
- `write` of 4 GiB (streamed, sparse-friendly pattern) reads back with a
  matching SHA-256, and the oracle (`fsck.<fmt>` in the Linux test VM) is clean.
- **Flush and resume**: a `FailingDevice` that fails `write_at` or `flush` at
  the k-th call, swept over every k across a staged write, reopened each time:
  the final name reads as the old content or the new content, never a mixture,
  never truncated, and `fsck` reports at most an orphaned staged file. This is
  the "device fails mid-write" case the issue asks to choose semantics for.
- Ranged `--atomic` under the same sweep: the file reads old or new. Ranged
  without `--atomic` on a `Torn` driver: every byte outside the range is
  unchanged, and the range holds a prefix of new bytes followed by old bytes.

## Order of work

1. Core: `StagedSource` and `SpoolLimits`, moved from XFS's spool, plus
   `FileSink::preflight` with its default, and `import_stream_known`. Core tests
   as above. (`feat:`) — **done in the core PR for #550**: bounded spooling and
   a counting reader, oversized/read-failure image-hash checks on a sparse
   fixture, and write/flush/resume through the sink.
2. Per driver, one pull request each: implement `space` and `preflight`, route
   `write` through the sink, and keep the slice methods. ext4 first: it has the
   most complete sink.
3. `RangeSink` and `--atomic`, once the replace path has shipped in two drivers.

## Decisions for the maintainer

- The host spool is the default for nonseekable input, because it is the only
  way to keep "an unchanged image on read failure" with bounded memory.
  `--no-spool` trades that for no host disk use. Is that the right default?
- `max_len` defaults to the image size. Should it be a fixed cap instead?
- Should ranged writes stay `Torn` by default, with `--atomic` opt-in? The
  alternative is atomic by default, which costs a whole-file copy on ext4,
  XFS and NTFS.
