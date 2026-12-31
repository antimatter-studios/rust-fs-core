//! Copying a file out of an image: the `export` verb every `fs.<fs>`
//! shares, written once so that no driver writes it again over a
//! whole-file buffer.
//!
//! A driver supplies a [`FileSource`] — the file's length and a positioned
//! read over its own API — and this module does the rest:
//!
//! - **Bounded.** The copy moves [`CHUNK`] bytes at a time through one
//!   buffer allocated once, so memory does not grow with the file
//!   (`tests/transfer_bounded.rs` measures it).
//! - **Evidence.** Every copy returns its byte count and the SHA-256 of the
//!   bytes delivered, and a file export reports both.
//! - **Complete or not at all.** A local destination is written under a
//!   hidden staging name in its own directory, synced, and only then
//!   published under its real name. A failed or short read, or a failed
//!   write, removes the staging file and leaves the destination as it was.
//!   A crash leaves at most `.<name>.<pid>-<n>.partial` beside it, never a
//!   half-written destination.
//! - **Never over a file unasked.** Without `--replace` an existing name —
//!   a file, a directory or a symlink, dangling or not — is refused before
//!   the image is read, and publication is a hard link, which fails rather
//!   than overwrite a name that appeared meanwhile. There is no fallback to
//!   check-then-rename: a filesystem without hard links is told to use
//!   `--replace`. With it, publication is a rename, which swaps the new file
//!   in atomically; a directory is still refused.
//! - **Missing data is never success.** A writer that fails (a closed pipe)
//!   fails the copy, saying how many bytes of the total were delivered.
//!
//! Opt-in verification reopens the synced staging file and compares its
//! length and SHA-256 before publication. Drivers supplying
//! [`FileSource::image_path`] also refuse local destinations that identify
//! the backing image, before reading bytes or creating staging files.
//! Trees and imports can call [`refuse_image_alias`] for each local path.
//! Sources supplying an image path also hold a shared [`ImageLock`] while
//! exporting; a competing writer produces a warning before the first read.
//!
//! On Unix, SIGINT and SIGTERM cancel at chunk boundaries and before file
//! publication. Staging is removed by normal code; repeated signals cannot
//! bypass cleanup. Low-level copies return status 130/143 in `CliError`;
//! command exports return a cancellation report (stderr for raw stdout copies).

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use clap::{Arg, ArgAction, ArgMatches};
use sha2::{Digest, Sha256};

use super::output::{CliError, Json, Outcome};

#[path = "transfer_sparse.rs"]
mod sparse;
pub use sparse::SparseOptions;
use sparse::{CopyOptions, SparseFile};

#[path = "transfer_xattr.rs"]
mod xattrs;
pub use xattrs::{
    export_args_with_xattrs, export_tree_with_xattrs, import_args_with_xattrs,
    import_tree_with_xattrs, preserve_named_streams, ExtendedAttribute, NamedStream,
    NamedStreamSink, XattrOptions,
};

#[path = "transfer_manifest.rs"]
pub mod manifest;
pub use manifest::{
    export_args_with_manifest, export_args_with_resume, import_args_with_manifest,
    import_args_with_resume, ExportManifestOptions, ImportManifestOptions,
};
pub use manifest::{
    export_tree_with_manifest, export_with_manifest, import_tree_with_manifest,
    import_with_manifest,
};

#[path = "transfer_lock.rs"]
mod image_lock;
pub use image_lock::ImageLock;

#[path = "transfer_progress.rs"]
mod progress;
pub use progress::{export_args_with_progress, Progress, ProgressOptions};

#[path = "transfer_cancel.rs"]
mod cancel;
use cancel::Cancellation;

#[path = "transfer_import.rs"]
mod import;
pub use import::{
    import, import_args, import_args_with_verify, import_file, import_file_with_sparse,
    import_local_file, import_stream_known, import_with_options, import_with_sparse, FileSink,
    ImportOptions, ImportRequest, Input, LocalSource, Space, SpoolLimits, StagedSource,
};

#[path = "transfer_import_tree.rs"]
mod import_tree;
pub use import_tree::{
    import_args_with_tree, import_tree, import_tree_with_preserve, import_tree_with_sparse,
    ImportTreeOptions, TreeSink,
};

#[path = "transfer_tree.rs"]
mod tree;
pub use tree::{
    export_args_with_items_report, export_args_with_links, export_args_with_times,
    export_args_with_tree, export_tree, export_tree_with_items_report, export_tree_with_links,
    export_tree_with_progress, export_tree_with_sparse, export_tree_with_times,
    export_tree_with_xattrs_and_progress, LinkOptions, SymbolicLink, TimeOptions, TreeCursor,
    TreeEntry, TreeKind, TreeMetadata, TreeOptions, TreePage, TreeReportOptions, TreeSource,
};

#[cfg(test)]
#[path = "transfer_verify_tests.rs"]
mod verify_tests;

/// The bytes a transfer moves at a time. One buffer of this size (or of
/// the file's size, when smaller) is all the file data a copy holds.
pub const CHUNK: usize = 1 << 20;

/// The path of `name` inside the image directory `parent`, joined with `/` on
/// every host. A path inside the image is not a host path: [`Path::join`] puts
/// a backslash in it on Windows, and a driver looks it up as given. Names that
/// reach here hold no separator of their own.
fn image_join(parent: &Path, name: &std::ffi::OsStr) -> std::path::PathBuf {
    let mut joined = parent.as_os_str().to_owned();
    if !joined.is_empty() && !joined.as_encoded_bytes().ends_with(b"/") {
        joined.push("/");
    }
    joined.push(name);
    joined.into()
}

/// A file a driver can read at a position: what `export` copies from.
pub trait FileSource {
    /// Identity captured by the driver from the opened image and filesystem.
    /// Required only by verified exports with a manifest; legacy sources refuse.
    fn manifest_identity(&self) -> Result<manifest::Identity, CliError> {
        Err(CliError::refused("export manifest identity unavailable"))
    }

    /// The backing image or device, before applying any partition offset.
    /// Supply this to protect file exports against image aliases. Existing
    /// sources default to no identity; drivers should override this when
    /// their source has a local backing path.
    fn image_path(&self) -> Option<&Path> {
        None
    }

    /// The file's length in bytes, read once before the copy starts.
    fn size(&self) -> u64;

    /// Read into `buf` from `offset`, returning how many bytes were placed
    /// there. Fewer than asked is allowed; none before [`size`](Self::size)
    /// is a short read, and fails the copy. An error is the driver's own,
    /// and is passed on as it is.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, CliError>;
}

/// Where an export's bytes go.
pub enum Destination<'a> {
    /// A writer, such as stdout: bytes go out as they are read.
    Writer(&'a mut dyn Write),
    /// A local file, published only when complete.
    File {
        /// The name to publish.
        path: &'a Path,
        /// Replace an existing file rather than refuse it.
        replace: bool,
    },
}

/// What a copy delivered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copied {
    /// The bytes delivered.
    pub bytes: u64,
    /// The SHA-256 of those bytes.
    pub sha256: [u8; 32],
    /// Whether an existing local file was replaced.
    pub replaced: bool,
}

impl Copied {
    /// The digest in lowercase hex, as checksum tools print it.
    pub fn sha256_hex(&self) -> String {
        self.sha256.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// Optional export behavior. Existing entry points use the default, which
/// copies without read-back verification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportOptions {
    /// Reopen the synced staging file and verify its length and SHA-256
    /// before publishing. Writers, including stdout, cannot be verified.
    pub verify: bool,
}

impl ExportOptions {
    /// Parse the options from [`export_args_with_verify`]. Matches from
    /// the original [`export_args`] also work, with verification disabled.
    pub fn from_matches(matches: &ArgMatches) -> Result<Self, CliError> {
        let verify = matches
            .try_get_one::<bool>("verify")
            .ok()
            .flatten()
            .copied()
            .unwrap_or(false);
        if verify
            && matches
                .get_one::<OsString>("dest")
                .is_some_and(|d| d == "-")
        {
            return Err(CliError::usage("--verify needs a file DEST, not stdout"));
        }
        Ok(Self { verify })
    }
}

/// Copy `source` to `destination`. See the module documentation for what
/// is promised about memory, publication and failures.
pub fn export_file(
    source: &mut dyn FileSource,
    destination: Destination<'_>,
) -> Result<Copied, CliError> {
    export_file_with_options(source, destination, ExportOptions::default())
}

/// Copy with optional staging-file verification. Verification of a writer
/// is a usage error, returned before reading any source bytes.
pub fn export_file_with_options(
    source: &mut dyn FileSource,
    destination: Destination<'_>,
    options: ExportOptions,
) -> Result<Copied, CliError> {
    export_file_with_sparse(source, destination, options, SparseOptions::default())
}

/// Copy with optional sparse staging. Zero chunks become holes in local files;
/// writers receive dense bytes. Verification hashes the holes as logical zeros.
pub fn export_file_with_sparse(
    source: &mut dyn FileSource,
    destination: Destination<'_>,
    options: ExportOptions,
    sparse: SparseOptions,
) -> Result<Copied, CliError> {
    let mut stderr = io::stderr();
    let terminal = stderr.is_terminal();
    let mut progress = Progress::new(&mut stderr, terminal, ProgressOptions::default());
    progress.set_totals(Some(source.size()), Some(1));
    let name = match &destination {
        Destination::Writer(_) => PathBuf::from("-"),
        Destination::File { path, .. } => path.to_path_buf(),
    };
    let cancellation = Cancellation::install()?;
    export_file_cancellable(
        source,
        destination,
        CopyOptions {
            verify: options.verify,
            sparse,
            ..CopyOptions::default()
        },
        &name,
        &mut progress,
        &cancellation,
    )
}

/// Export with a shared stderr reporter. Set its overall totals before copying;
/// unknown totals stay unknown. Completion is reported only after publication.
pub fn export_file_with_progress(
    source: &mut dyn FileSource,
    destination: Destination<'_>,
    options: ExportOptions,
    name: &Path,
    progress: &mut Progress<'_>,
) -> Result<Copied, CliError> {
    let cancellation = Cancellation::install()?;
    export_file_cancellable(
        source,
        destination,
        options.into(),
        name,
        progress,
        &cancellation,
    )
}

fn export_file_cancellable(
    source: &mut dyn FileSource,
    destination: Destination<'_>,
    options: CopyOptions,
    name: &Path,
    progress: &mut Progress<'_>,
    cancellation: &Cancellation,
) -> Result<Copied, CliError> {
    progress.begin_file(name, Some(source.size()));
    let result = copy_file(source, destination, options, progress, cancellation);
    progress.finish_file(result.is_ok());
    result
}

fn copy_file(
    source: &mut dyn FileSource,
    destination: Destination<'_>,
    options: CopyOptions,
    progress: &mut Progress<'_>,
    cancellation: &Cancellation,
) -> Result<Copied, CliError> {
    cancellation.check(0, source.size())?;
    if matches!(&destination, Destination::Writer(_)) && options.verify {
        return Err(CliError::usage("--verify needs a file DEST, not a writer"));
    }
    let _image_lock = source
        .image_path()
        .map(|image| ImageLock::for_export(image, &mut io::stderr().lock()))
        .transpose()?;
    match destination {
        Destination::Writer(sink) => pump(source, sink, &mut |n| progress.advance(n), cancellation),
        Destination::File { path, replace } => export_to_file_observed(
            source,
            path,
            replace,
            options,
            &mut |n| progress.advance(n),
            cancellation,
            |file, _| file.sync_all(),
        ),
    }
}

/// The copy itself: chunk by chunk from `source` into `sink`, digesting
/// what passes.
fn pump(
    source: &mut dyn FileSource,
    sink: &mut dyn Write,
    update: &mut dyn FnMut(u64),
    cancellation: &Cancellation,
) -> Result<Copied, CliError> {
    let size = source.size();
    let mut buf = vec![0u8; usize::try_from(size).map_or(CHUNK, |s| s.min(CHUNK))];
    let mut digest = Sha256::new();
    let mut offset = 0u64;
    let delivered = |offset: u64, e: io::Error| {
        CliError::failed(format!(
            "output failed with {offset} of {size} bytes delivered: {e}"
        ))
    };
    while offset < size {
        cancellation.check(offset, size)?;
        let want = buf
            .len()
            .min(usize::try_from(size - offset).unwrap_or(usize::MAX));
        let read = source.read_at(offset, &mut buf[..want]);
        cancellation.check(offset, size)?;
        let got = read?;
        if got == 0 {
            return Err(CliError::failed(format!(
                "short read: the source ended at {offset} of {size} bytes"
            )));
        }
        if got > want {
            return Err(CliError::failed(format!(
                "the source answered {got} bytes when {want} were asked for at byte {offset}"
            )));
        }
        digest.update(&buf[..got]);
        let mut remaining = &buf[..got];
        while !remaining.is_empty() {
            let written = match sink.write(remaining) {
                Ok(0) => return Err(delivered(offset, io::ErrorKind::WriteZero.into())),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    cancellation.check(offset, size)?;
                    continue;
                }
                result => result.map_err(|e| delivered(offset, e))?,
            };
            remaining = &remaining[written..];
            offset += written as u64;
            update(offset);
        }
    }
    cancellation.check(offset, size)?;
    let flushed = sink.flush();
    cancellation.check(offset, size)?;
    flushed.map_err(|e| delivered(offset, e))?;
    Ok(Copied {
        bytes: offset,
        sha256: digest.finalize().into(),
        replaced: false,
    })
}

#[cfg(test)]
fn export_to_file(
    source: &mut dyn FileSource,
    path: &Path,
    replace: bool,
    verify: bool,
    sync: impl FnOnce(&mut File, &Path) -> io::Result<()>,
) -> Result<Copied, CliError> {
    export_to_file_observed(
        source,
        path,
        replace,
        CopyOptions {
            verify,
            ..CopyOptions::default()
        },
        &mut |_| {},
        &Cancellation::install()?,
        sync,
    )
}

fn export_to_file_observed(
    source: &mut dyn FileSource,
    path: &Path,
    replace: bool,
    options: CopyOptions,
    update: &mut dyn FnMut(u64),
    cancellation: &Cancellation,
    sync: impl FnOnce(&mut File, &Path) -> io::Result<()>,
) -> Result<Copied, CliError> {
    if let Some(image) = source.image_path() {
        refuse_image_alias(image, path)?;
    }
    let name = path
        .file_name()
        .ok_or_else(|| CliError::usage(format!("{}: not a file name to create", path.display())))?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    // Everything that can be refused is refused before the image is read.
    let existing = fs::symlink_metadata(path).ok();
    if let Some(meta) = &existing {
        if meta.is_dir() {
            return Err(CliError::failed(format!(
                "{}: is a directory",
                path.display()
            )));
        }
        if !replace {
            return Err(exists(path));
        }
    }
    if !fs::metadata(parent).is_ok_and(|m| m.is_dir()) {
        return Err(CliError::failed(format!(
            "{}: no such directory to export into",
            parent.display()
        )));
    }
    #[cfg(target_os = "linux")]
    let existing_acl = if existing.is_some() {
        xattr::get(path, "system.posix_acl_access").ok().flatten()
    } else {
        None
    };

    let (staging, anchor, mut file) = create_staging(parent, name)?;
    let copied = if options.sparse.preserve_sparse {
        pump(source, &mut SparseFile(&mut file), update, cancellation)
    } else {
        pump(source, &mut file, update, cancellation)
    }
    .and_then(|copied| {
        if options.sparse.preserve_sparse {
            file.set_len(copied.bytes)
                .map_err(|e| CliError::failed(format!("set sparse length: {e}")))?;
        }
        apply_destination_metadata(
            &file,
            &staging,
            path,
            existing.as_ref(),
            #[cfg(target_os = "linux")]
            existing_acl.as_deref(),
        )?;
        let synced = sync(&mut file, &staging);
        cancellation.check(copied.bytes, copied.bytes)?;
        synced.map_err(|e| CliError::failed(format!("sync {}: {e}", staging.display())))?;
        Ok(copied)
    });
    let published = copied.and_then(|copied| {
        if options.verify {
            verify_staging(&mut file, &staging, &copied, cancellation)?;
        }
        cancellation.check(copied.bytes, copied.bytes)?;
        publish(&file, &staging, anchor.as_deref(), path, replace)?;
        Ok(copied)
    });
    drop(file);
    let mut copied = match published {
        Ok(copied) => copied,
        Err(e) => {
            let _ = fs::remove_file(&staging);
            if let Some(anchor) = &anchor {
                let _ = fs::remove_file(anchor);
            }
            return Err(e);
        }
    };
    sync_dir(parent).map_err(|e| {
        CliError::failed(format!(
            "{} is complete, but its directory could not be synced: {e}",
            path.display()
        ))
    })?;
    copied.replaced = existing.is_some();
    Ok(copied)
}

/// Refuse a local transfer source or destination that identifies `image`.
/// Call this for each local path in an import or directory-tree transfer,
/// before creating anything or moving bytes. Symlinks are followed; hard
/// links compare by file identity, and Unix device nodes by device number.
/// Partition offsets do not change the backing path's identity.
///
/// A missing local path is allowed, including a dangling destination
/// symlink. Other identity errors fail closed. Errors name both paths and
/// have exit code 1. This is a preflight check, not protection against a
/// concurrent process changing paths after the check.
pub fn refuse_image_alias(image: &Path, local: &Path) -> Result<(), CliError> {
    let failed = |e| {
        CliError::failed(format!(
            "cannot compare image {} with local path {}: {e}",
            image.display(),
            local.display()
        ))
    };
    let image_meta = fs::metadata(image).map_err(failed)?;
    let local_meta = match fs::metadata(local) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(failed(e)),
    };
    #[cfg(unix)]
    let same = {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let same_node =
            image_meta.dev() == local_meta.dev() && image_meta.ino() == local_meta.ino();
        let same_device_kind = (image_meta.file_type().is_block_device()
            && local_meta.file_type().is_block_device())
            || (image_meta.file_type().is_char_device() && local_meta.file_type().is_char_device());
        same_node || (same_device_kind && image_meta.rdev() == local_meta.rdev())
    };
    #[cfg(not(unix))]
    let same = {
        let _ = (image_meta, local_meta);
        same_file::is_same_file(image, local).map_err(failed)?
    };
    if same {
        return Err(CliError::failed(format!(
            "image {} and local path {} identify the same file or device",
            image.display(),
            local.display()
        )));
    }
    Ok(())
}

/// Read until EOF, including any unexpected trailing bytes. The original
/// copy buffer has already been dropped, so verification holds one chunk.
fn verify_staging(
    file: &mut File,
    staging: &Path,
    expected: &Copied,
    cancellation: &Cancellation,
) -> Result<(), CliError> {
    let failed = |e| CliError::failed(format!("verify {}: {e}", staging.display()));
    file.seek(SeekFrom::Start(0)).map_err(failed)?;
    let mut buf = vec![0u8; CHUNK];
    let mut digest = Sha256::new();
    let mut bytes = 0u64;
    loop {
        cancellation.check(bytes, expected.bytes)?;
        let n = match file.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result.map_err(failed)?,
        };
        if n == 0 {
            break;
        }
        bytes = bytes
            .checked_add(n as u64)
            .ok_or_else(|| CliError::failed("verification byte count overflow"))?;
        digest.update(&buf[..n]);
    }
    let actual = Copied {
        bytes,
        sha256: digest.finalize().into(),
        replaced: false,
    };
    if actual.bytes != expected.bytes || actual.sha256 != expected.sha256 {
        return Err(CliError::failed(format!(
            "verification failed for {}: expected {} bytes, sha256 {}; read back {} bytes, sha256 {}",
            staging.display(),
            expected.bytes,
            expected.sha256_hex(),
            actual.bytes,
            actual.sha256_hex()
        )));
    }
    Ok(())
}

fn exists(path: &Path) -> CliError {
    CliError::failed(format!(
        "{}: exists; give --replace to replace it",
        path.display()
    ))
}

/// Two unpredictable decimal groups, keeping a temporary name recognisable
/// as `.NAME.#-#.partial` while preventing a squatter from reserving it.
pub(super) fn fresh_suffix() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut first = random_u64() ^ seq;
    let mut second = random_u64() ^ (seq << 1);
    // Keep every group non-empty and decimal so test instrumentation that
    // folds digits still recognises the temporary shape.
    first %= 1_000_000_000_000_000_000;
    second %= 1_000_000_000_000_000_000;
    format!("{first}-{second}")
}

fn random_u64() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mut seed = now ^ ((std::process::id() as u64) << 32);
    #[cfg(unix)]
    {
        if let Ok(mut source) = File::open("/dev/urandom") {
            let mut bytes = [0u8; 8];
            if source.read_exact(&mut bytes).is_ok() {
                seed ^= u64::from_ne_bytes(bytes);
            }
        }
    }
    seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    seed = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    seed = (seed ^ (seed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    seed ^ (seed >> 31)
}

// Preserve the replaced destination's mode, and its ownership where this
// process may set it, on the private staging file before publication.
#[cfg(unix)]
extern "C" {
    fn fchown(fd: std::os::fd::RawFd, owner: u32, group: u32) -> std::ffi::c_int;
}

#[allow(clippy::too_many_arguments)]
fn apply_destination_metadata(
    _file: &File,
    staging: &Path,
    path: &Path,
    existing: Option<&fs::Metadata>,
    #[cfg(target_os = "linux")] existing_acl: Option<&[u8]>,
) -> Result<(), CliError> {
    let _ = (staging, path, existing);
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = existing.map_or(0o600, |meta| meta.mode() & 0o7777);
        _file
            .set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|e| {
                CliError::failed(format!("set permissions for {}: {e}", path.display()))
            })?;
        if let Some(meta) = existing {
            // Best effort: an unprivileged process may not be able to give
            // the file an owner it does not control.
            let _ = unsafe { fchown(_file.as_raw_fd(), meta.uid(), meta.gid()) };
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(acl) = existing_acl {
        xattr::set(staging, "system.posix_acl_access", acl).map_err(|e| {
            CliError::failed(format!("preserve access ACL for {}: {e}", path.display()))
        })?;
    }
    #[cfg(not(unix))]
    let _ = staging;
    Ok(())
}

/// A new, empty file under a hidden, unpredictable name beside the
/// destination. It is private while staged and created exclusively, and
/// another candidate is tried when one is taken.
fn create_staging(
    parent: &Path,
    name: &OsStr,
) -> Result<(PathBuf, Option<PathBuf>, File), CliError> {
    // The stem only has to be recognisable; it is shortened so that a
    // destination name near the length limit still leaves room for the
    // suffix.
    let stem: String = name.to_string_lossy().chars().take(100).collect();
    for _ in 0..1000u32 {
        let staging = parent.join(format!(".{stem}.{}.partial", fresh_suffix()));
        #[allow(unused_mut)]
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&staging) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if let Err(e) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        let _ = fs::remove_file(&staging);
                        return Err(CliError::failed(format!(
                            "set permissions on {}: {e}",
                            staging.display()
                        )));
                    }
                }
                #[cfg(target_os = "linux")]
                let anchor = if Path::new("/proc/self/fd").is_dir() {
                    let mut chosen = None;
                    for _ in 0..1000u32 {
                        let candidate = parent.join(format!(".{stem}.{}.anchor", fresh_suffix()));
                        match fs::hard_link(&staging, &candidate) {
                            Ok(()) => {
                                chosen = Some(candidate);
                                break;
                            }
                            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                            Err(_) => break,
                        }
                    }
                    chosen
                } else {
                    None
                };
                #[cfg(not(target_os = "linux"))]
                let anchor = None;
                return Ok((staging, anchor, file));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(CliError::failed(format!(
                    "create {}: {e}",
                    staging.display()
                )))
            }
        }
    }
    Err(CliError::failed(format!(
        "{}: no free staging name beside it",
        parent.join(name).display()
    )))
}

#[cfg(target_os = "linux")]
fn link_open_file(file: &File, destination: &Path) -> io::Result<()> {
    use std::ffi::{c_char, c_int, CString};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn linkat(
            olddirfd: c_int,
            oldpath: *const c_char,
            newdirfd: c_int,
            newpath: *const c_char,
            flags: c_int,
        ) -> c_int;
    }
    const AT_FDCWD: c_int = -100;
    const AT_SYMLINK_FOLLOW: c_int = 0x400;
    let source = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let target = CString::new(destination.as_os_str().as_bytes())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let rc = unsafe {
        linkat(
            AT_FDCWD,
            source.as_ptr(),
            AT_FDCWD,
            target.as_ptr(),
            AT_SYMLINK_FOLLOW,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Give the complete staging file its real name, linking from the still-open
/// descriptor where the platform allows so a path swap cannot substitute it.
fn publish(
    _file: &File,
    staging: &Path,
    anchor: Option<&Path>,
    path: &Path,
    replace: bool,
) -> Result<(), CliError> {
    #[cfg(target_os = "linux")]
    if Path::new("/proc/self/fd").is_dir() && anchor.is_some() {
        if !replace {
            return match link_open_file(_file, path) {
                Ok(()) => remove_staging_after_publish(staging, anchor, path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(exists(path)),
                Err(e) => Err(CliError::failed(format!(
                    "{}: cannot publish without replacing, which needs a hard link: {e}; \
                     --replace publishes by rename instead",
                    path.display()
                ))),
            };
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let stem: String = path
            .file_name()
            .map(|n| n.to_string_lossy().chars().take(80).collect())
            .unwrap_or_default();
        for _ in 0..1000u32 {
            let temporary = parent.join(format!(".{stem}.{}.publish", fresh_suffix()));
            match link_open_file(_file, &temporary) {
                Ok(()) => {
                    if let Err(e) = fs::rename(&temporary, path) {
                        let _ = fs::remove_file(&temporary);
                        return Err(CliError::failed(format!("replace {}: {e}", path.display())));
                    }
                    return remove_staging_after_publish(staging, anchor, path);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(CliError::failed(format!("replace {}: {e}", path.display()))),
            }
        }
        return Err(CliError::failed(format!(
            "{}: no free staging name beside it",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = _file
            .metadata()
            .map_err(|e| CliError::failed(format!("inspect staging file: {e}")))?;
        let placed = fs::symlink_metadata(staging)
            .map_err(|e| CliError::failed(format!("inspect staging {}: {e}", staging.display())))?;
        if opened.dev() != placed.dev() || opened.ino() != placed.ino() {
            return Err(CliError::failed(format!(
                "staging {} changed before publication",
                staging.display()
            )));
        }
    }
    if replace {
        return fs::rename(staging, path)
            .map_err(|e| CliError::failed(format!("replace {}: {e}", path.display())));
    }
    match fs::hard_link(staging, path) {
        Ok(()) => remove_staging_after_publish(staging, anchor, path),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(exists(path)),
        Err(e) => Err(CliError::failed(format!(
            "{}: cannot publish without replacing, which needs a hard link: {e}; \
             --replace publishes by rename instead",
            path.display()
        ))),
    }
}

fn remove_staging_after_publish(
    staging: &Path,
    anchor: Option<&Path>,
    path: &Path,
) -> Result<(), CliError> {
    for temporary in std::iter::once(staging).chain(anchor) {
        match fs::remove_file(temporary) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(CliError::failed(format!(
                    "{} is published, but its staging name {} could not be removed: {e}",
                    path.display(),
                    temporary.display()
                )))
            }
        }
    }
    Ok(())
}

/// Make the new name durable: on Unix a rename or link is only on disk
/// once its directory is synced.
#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_: &Path) -> io::Result<()> {
    Ok(())
}

// ---------------------------------------------------------------------------
// The shared command line
// ---------------------------------------------------------------------------

/// Where an `export` command line sends the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// `-`: the bytes go to stdout, and nothing else does.
    Stdout,
    /// A local file to create (or, with `--replace`, to replace).
    File(PathBuf),
}

/// An `export` command line, parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportRequest {
    /// The file inside the image, as given.
    pub path: OsString,
    /// Where it goes.
    pub output: Output,
    /// `--replace`.
    pub replace: bool,
}

/// The arguments every driver's `export` takes, so they all parse alike:
/// `PATH DEST [--replace]`, DEST `-` meaning stdout.
pub fn export_args() -> [Arg; 3] {
    [
        Arg::new("path")
            .value_name("PATH")
            .help("The file inside the image")
            .required(true)
            .value_parser(clap::value_parser!(OsString)),
        Arg::new("dest")
            .value_name("DEST")
            .help("The local file to create, or - for stdout")
            .required(true)
            .value_parser(clap::value_parser!(OsString)),
        Arg::new("replace")
            .long("replace")
            .action(ArgAction::SetTrue)
            .help(
                "Replace DEST if it exists, atomically; without this an existing DEST is refused",
            ),
    ]
}

/// The original export arguments plus `--verify`. Drivers opting in parse
/// [`ExportOptions::from_matches`] and call [`export_with_options`]. The
/// original argument array and request fields remain unchanged.
pub fn export_args_with_verify() -> [Arg; 4] {
    let [path, dest, replace] = export_args();
    [
        path,
        dest,
        replace,
        Arg::new("verify")
            .long("verify")
            .action(ArgAction::SetTrue)
            .help("Read the synced staging file back and verify its length and SHA-256 before publishing"),
    ]
}

impl ExportRequest {
    /// The request [`export_args`] parsed. `--replace` with stdout is a
    /// usage error: there is nothing there to replace.
    pub fn from_matches(matches: &ArgMatches) -> Result<ExportRequest, CliError> {
        let given = |id: &str| {
            matches
                .get_one::<OsString>(id)
                .cloned()
                .ok_or_else(|| CliError::usage(format!("missing {}", id.to_uppercase())))
        };
        let path = given("path")?;
        let dest = given("dest")?;
        let replace = matches.get_flag("replace");
        ExportOptions::from_matches(matches)?;
        ExportManifestOptions::from_matches(matches)?;
        let output = if dest == "-" {
            if replace {
                return Err(CliError::usage("--replace needs a file DEST, not stdout"));
            }
            Output::Stdout
        } else {
            Output::File(PathBuf::from(dest))
        };
        Ok(ExportRequest {
            path,
            output,
            replace,
        })
    }
}

/// Run an `export` the driver has opened `source` for. To stdout, the
/// bytes are the whole output; to a file, the result is a report of the
/// bytes and their digest.
pub fn export(request: &ExportRequest, source: &mut dyn FileSource) -> Result<Outcome, CliError> {
    export_with_options(request, source, ExportOptions::default())
}

/// Export with optional read-back verification. A successful file report
/// carries `verified: true` only after the staged bytes matched the copy.
pub fn export_with_options(
    request: &ExportRequest,
    source: &mut dyn FileSource,
    options: ExportOptions,
) -> Result<Outcome, CliError> {
    export_with_sparse(request, source, options, SparseOptions::default())
}

/// Export a command with sparse local staging and optional verification.
/// Parse the sparse policy with [`SparseOptions::from_matches`]. Stdout stays dense.
pub fn export_with_sparse(
    request: &ExportRequest,
    source: &mut dyn FileSource,
    options: ExportOptions,
    sparse: SparseOptions,
) -> Result<Outcome, CliError> {
    let mut stderr = io::stderr();
    let terminal = stderr.is_terminal();
    let mut progress = Progress::new(&mut stderr, terminal, ProgressOptions::default());
    export_recorded(
        request,
        source,
        CopyOptions {
            verify: options.verify,
            sparse,
            ..CopyOptions::default()
        },
        &mut progress,
        None,
    )
}

/// Export content and its final report with progress confined to the reporter.
/// Construct it from stderr and [`ProgressOptions::from_matches`].
pub fn export_with_progress(
    request: &ExportRequest,
    source: &mut dyn FileSource,
    options: ExportOptions,
    progress: &mut Progress<'_>,
) -> Result<Outcome, CliError> {
    export_recorded(request, source, options.into(), progress, None)
}

fn export_recorded(
    request: &ExportRequest,
    source: &mut dyn FileSource,
    options: CopyOptions,
    progress: &mut Progress<'_>,
    mut ledger: Option<&mut manifest::ExportLedger>,
) -> Result<Outcome, CliError> {
    let identity = if ledger.is_some() && options.verify {
        Some(manifest::export_identity(
            source.manifest_identity()?,
            Path::new(&request.path),
            source.image_path(),
        )?)
    } else {
        None
    };
    if let (Some(ledger), Output::File(dest)) = (ledger.as_deref(), &request.output) {
        if let Some(entry) = ledger.resume(source, Path::new(&request.path), dest)? {
            return Ok(manifest::skipped(request, dest, entry));
        }
    }
    let cancellation = Cancellation::install()?;
    progress.set_totals(Some(source.size()), Some(1));
    let dest = match &request.output {
        Output::Stdout if options.verify => {
            return Err(CliError::usage("--verify needs a file DEST, not stdout"));
        }
        Output::Stdout => {
            let mut stdout = io::stdout().lock();
            let result = export_file_cancellable(
                source,
                Destination::Writer(&mut stdout),
                options,
                Path::new(&request.path),
                progress,
                &cancellation,
            );
            if let Err(error) = result {
                if !cancel::is_cancelled(&error) {
                    return Err(error);
                }
                let outcome = cancel::cancelled_file(request, error);
                // Stdout contains raw content, so its cancellation report is
                // diagnostic output, never appended to the content stream.
                if let Some(report) = outcome.report {
                    let _ = writeln!(io::stderr(), "{}", report.to_compact());
                }
                return Ok(Outcome::done().with_code(outcome.code));
            }
            return Ok(Outcome::done());
        }
        Output::File(dest) => dest,
    };
    let copied = match export_file_cancellable(
        source,
        Destination::File {
            path: dest,
            replace: request.replace,
        },
        options,
        Path::new(&request.path),
        progress,
        &cancellation,
    ) {
        Ok(copied) => copied,
        Err(error) if cancel::is_cancelled(&error) => {
            return Ok(cancel::cancelled_file(request, error))
        }
        Err(error) => return Err(error),
    };
    if let (Some(ledger), Some(identity)) = (ledger.as_mut(), identity) {
        ledger.record(identity, dest, &copied)?;
    }
    let path = request.path.to_string_lossy();
    let report = Json::object([
        ("path", Json::from(path.as_ref())),
        ("destination", Json::from(dest.display().to_string())),
        ("bytes", Json::from(copied.bytes)),
        ("sha256", Json::from(copied.sha256_hex())),
        ("replaced", Json::from(copied.replaced)),
        ("verified", Json::from(options.verify)),
    ]);
    let text = format!(
        "exported {path} to {} ({} bytes, sha256 {})",
        dest.display(),
        copied.bytes,
        copied.sha256_hex()
    );
    Ok(Outcome::report(report).with_text(text))
}
