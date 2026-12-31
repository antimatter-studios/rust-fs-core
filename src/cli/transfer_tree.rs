//! Local tree exports. Names and existing directory components are checked
//! before joining paths; callers must exclude concurrent destination mutation.
use super::*;
use crate::cli::listing::MAX_DEPTH;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, BufWriter};
use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::time::SystemTime;

/// A source entry's type. Symbolic links use `Other` and are never followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// A symlink or another unsupported type.
    Other,
}
/// Metadata supplied by a driver; time preservation is opt-in.
#[derive(Clone, Debug)]
pub struct TreeMetadata {
    /// Entry type.
    pub kind: TreeKind,
    /// File length in bytes.
    pub size: u64,
    /// Stable identity within this source: equal for hard links, unique otherwise.
    /// Used to preserve file links and refuse repeated directory visits.
    pub inode: u64,
    /// Last access time, when available.
    pub accessed: Option<SystemTime>,
    /// Last modification time, when available.
    pub modified: Option<SystemTime>,
}
/// One directory child; its name must be a single safe path component.
#[derive(Clone, Debug)]
pub struct TreeEntry {
    /// The child's name, checked before use as a path.
    pub name: OsString,
    /// Metadata for the child.
    pub metadata: TreeMetadata,
}
/// Where a directory listing continues, as [`TreeSource::read_dir_page`] gives
/// it: bytes only the driver that issued them reads. It belongs to one
/// directory and stays good while that directory does not change.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TreeCursor(Vec<u8>);
impl TreeCursor {
    /// A cursor from a driver's own bytes, or from ones a caller stored.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
    /// The bytes [`Self::new`] takes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}
/// Part of a directory, as [`TreeSource::read_dir_page`] returns it.
#[derive(Clone, Debug)]
pub struct TreePage {
    /// The children on this page.
    pub entries: Vec<TreeEntry>,
    /// Where the next page starts; `None` when this page ends the directory.
    pub next: Option<TreeCursor>,
}

/// A driver's directory listing, metadata and positioned file reads.
pub trait TreeSource {
    /// Identity of this file captured from the opened image and filesystem.
    /// Required only for verified manifest recording; legacy sources refuse.
    fn manifest_identity(&mut self, _path: &Path) -> Result<manifest::Identity, CliError> {
        Err(CliError::refused("export manifest identity unavailable"))
    }

    /// Read opaque extended attributes without following symbolic links.
    /// Override with an empty vector when supported but no attributes exist.
    /// The default refuses preservation rather than silently losing metadata.
    fn extended_attributes(&mut self, _path: &Path) -> Result<Vec<ExtendedAttribute>, CliError> {
        Err(CliError::refused(
            "extended attributes not supported by this source",
        ))
    }
    /// Enumerate opaque named streams separately from extended attributes.
    /// Override with an empty vector when the source has no named streams.
    /// The default refuses preservation instead of claiming none exist.
    fn named_streams(&mut self, _path: &Path) -> Result<Vec<NamedStream>, CliError> {
        Err(CliError::refused(
            "named streams not supported by this source",
        ))
    }
    /// Backing image identity; supplying it enables alias refusal and image locks.
    fn image_path(&self) -> Option<&Path> {
        None
    }
    /// For an `Other` entry, return its symbolic target without following it.
    /// The default leaves `Other` unsupported, preserving existing drivers.
    fn symbolic_link(&mut self, _path: &Path) -> Result<Option<SymbolicLink>, CliError> {
        Ok(None)
    }
    /// Metadata without following links, including for the selected root.
    /// Symbolic links must be `Other`; `symbolic_link` supplies their targets.
    fn metadata(&mut self, path: &Path) -> Result<TreeMetadata, CliError>;
    /// Children with metadata that does not follow links, in the source's
    /// native on-disk order -- not a sorted copy. Listing failure is reported
    /// for the directory.
    fn read_dir(&mut self, path: &Path) -> Result<Vec<TreeEntry>, CliError>;
    /// Whether the source pages directories itself, in bounded memory:
    /// everything [`Self::read_dir_page`] holds is bounded by `limit` and a
    /// fixed amount, however wide the directory is. False by default. A source
    /// that answers true implements `read_dir_page`; a type that wraps another
    /// source forwards both, or its directories are listed whole.
    fn pages_directories(&self) -> bool {
        false
    }
    /// Lists part of a directory: at most `limit` children, starting where
    /// `after` says, or at the beginning. The pages in turn hold exactly what
    /// [`Self::read_dir`] gives, in the same native on-disk order. The same
    /// cursor gives the same page again, also after other directories and
    /// files were read.
    ///
    /// A page with a `next` is not empty, and `next` is further on. A source
    /// ends its pages, with an error where it must, on a damaged directory too:
    /// cursors that repeat are caught, an endless run of new ones is not. An
    /// entry that cannot be read is an error, never the end of the directory.
    ///
    /// The default refuses as unsupported: unless [`Self::pages_directories`],
    /// use [`Self::visit_dir`] or `read_dir`.
    fn read_dir_page(
        &mut self,
        _path: &Path,
        _after: Option<&TreeCursor>,
        _limit: NonZeroUsize,
    ) -> Result<TreePage, CliError> {
        Err(CliError::refused(
            "paging a directory not supported by this source",
        ))
    }
    /// Calls `visit` with each child of a directory until it breaks or fails.
    /// Where [`Self::pages_directories`], it holds one page of at most `page`
    /// children at a time, and `visit` sees the children of the pages before
    /// one that fails. A page over its limit, an empty one with a next page,
    /// and cursors that repeat are errors; `visit` may see some children again
    /// before a repeat is found. Otherwise it is one [`Self::read_dir`].
    fn visit_dir(
        &mut self,
        path: &Path,
        page: NonZeroUsize,
        visit: &mut dyn FnMut(TreeEntry) -> Result<ControlFlow<()>, CliError>,
    ) -> Result<(), CliError> {
        if !self.pages_directories() {
            for entry in self.read_dir(path)? {
                if visit(entry)?.is_break() {
                    break;
                }
            }
            return Ok(());
        }
        let mut pages = Pages::new(page);
        while !pages.done {
            for entry in pages.read(self, path)? {
                if visit(entry)?.is_break() {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
    /// Read a regular file at an offset, with the same contract as FileSource.
    fn read_file_at(&mut self, path: &Path, offset: u64, buf: &mut [u8])
        -> Result<usize, CliError>;
}
/// Children an export asks a paging source for at a time.
const EXPORT_PAGE: NonZeroUsize = NonZeroUsize::new(256).unwrap();

/// How far one directory's pages were read. A repeated cursor is found by
/// Brent's method: `remembered` is the cursor `steps` pages back, moved up each
/// time `steps` reaches `stride`, which doubles.
struct Pages {
    limit: NonZeroUsize,
    after: Option<TreeCursor>,
    remembered: Option<TreeCursor>,
    steps: u64,
    stride: u64,
    /// The last page was read.
    done: bool,
}
impl Pages {
    fn new(limit: NonZeroUsize) -> Self {
        Self {
            limit,
            after: None,
            remembered: None,
            steps: 0,
            stride: 1,
            done: false,
        }
    }
    /// The next page's children, checked. `done` says whether it was the last;
    /// after an error it stays false.
    fn read<S: TreeSource + ?Sized>(
        &mut self,
        source: &mut S,
        path: &Path,
    ) -> Result<Vec<TreeEntry>, CliError> {
        let invalid = |how| Err(CliError::failed(format!("invalid directory page: {how}")));
        let TreePage { entries, next } =
            source.read_dir_page(path, self.after.as_ref(), self.limit)?;
        if entries.len() > self.limit.get() {
            return invalid("over its limit");
        }
        if next.is_none() {
            self.done = true;
            return Ok(entries);
        }
        if entries.is_empty() {
            return invalid("empty with a next page");
        }
        if next == self.remembered {
            return invalid("its cursors repeat");
        }
        self.steps += 1;
        if self.steps == self.stride {
            self.remembered.clone_from(&next);
            self.steps = 0;
            self.stride = self.stride.saturating_mul(2);
        }
        self.after = next;
        Ok(entries)
    }
}

/// Opt-in tree behavior; the existing single-file API is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeOptions {
    /// Permit a directory source.
    pub recursive: bool,
    /// Maximum depth below the source root (root is depth zero).
    pub max_depth: usize,
    /// Verify each staged file before publishing.
    pub verify: bool,
}
impl Default for TreeOptions {
    fn default() -> Self {
        Self {
            recursive: false,
            max_depth: MAX_DEPTH as usize,
            verify: false,
        }
    }
}
impl TreeOptions {
    /// Parse arguments supplied by [`export_args_with_tree`].
    pub fn from_matches(m: &ArgMatches) -> Result<Self, CliError> {
        Ok(Self {
            recursive: m.get_flag("recursive"),
            max_depth: *m
                .get_one::<usize>("max-depth")
                .expect("clap supplies the default"),
            verify: ExportOptions::from_matches(m)?.verify,
        })
    }
}
/// Opt-in on-disk per-item report for a tree export. When `items_file` is set,
/// each item is written to that local file as one JSON object per line (JSON
/// Lines), in the same order and with the same fields as the in-memory
/// `items` array, and the returned outcome reports `items_file` and
/// `items_count` instead of retaining `items` in memory. Memory stays bounded
/// for a wide directory; directory items are kept until their deferred times
/// are settled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeReportOptions {
    /// Local JSON Lines file receiving one record per visited item.
    pub items_file: Option<PathBuf>,
}
impl TreeReportOptions {
    /// Parse [`export_args_with_items_report`]; older argument sets select none.
    pub fn from_matches(m: &ArgMatches) -> Result<Self, CliError> {
        Ok(Self {
            items_file: m
                .try_get_one::<PathBuf>("items-report")
                .ok()
                .flatten()
                .cloned(),
        })
    }
}
/// Tree arguments with an opt-in local `--items-report FILE` for JSON Lines
/// per-item results instead of retaining every item in the outcome.
pub fn export_args_with_items_report() -> [Arg; 7] {
    let [path, dest, replace, verify, recursive, depth] = export_args_with_tree();
    [
        path,
        dest,
        replace,
        verify,
        recursive,
        depth,
        Arg::new("items-report")
            .long("items-report")
            .value_name("FILE")
            .value_parser(clap::value_parser!(PathBuf))
            .help("Write per-item results to a local JSON Lines file instead of retaining them in the report"),
    ]
}

/// Export arguments including verification, recursion and a depth bound.
pub fn export_args_with_tree() -> [Arg; 6] {
    let [path, dest, replace, verify] = export_args_with_verify();
    [path, dest, replace.help("Replace existing files; existing directories are merged into, preserving unrelated entries"), verify,
        Arg::new("recursive").long("recursive").action(ArgAction::SetTrue).help("Copy a directory tree; existing destination directories are merged into"),
        Arg::new("max-depth").long("max-depth").default_value(MAX_DEPTH.to_string()).value_parser(clap::value_parser!(usize)).help("Maximum entry depth below the source root (root is zero)")]
}
/// A symbolic link's opaque target and Windows link type; never resolve it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolicLink {
    /// Target as stored by the source, including non-Unicode names.
    pub target: PathBuf,
    /// Windows requires the source link's directory bit even for dangling links.
    /// Unix ignores this field.
    pub target_is_directory: bool,
}
/// Link behavior kept separate so existing `TreeOptions` literals still compile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkOptions {
    /// Recreate symbolic links and copy each regular inode only once.
    pub preserve_links: bool,
}
impl LinkOptions {
    /// Parse [`export_args_with_links`]; older argument sets default to false.
    pub fn from_matches(m: &ArgMatches) -> Result<Self, CliError> {
        Ok(Self {
            preserve_links: m
                .try_get_many::<String>("preserve")
                .ok()
                .flatten()
                .is_some_and(|mut values| values.any(|v| v == "links")),
        })
    }
}
/// Tree arguments with opt-in `--preserve=links`; targets are never followed.
pub fn export_args_with_links() -> [Arg; 7] {
    let [path, dest, replace, verify, recursive, depth] = export_args_with_tree();
    [path, dest, replace, verify, recursive, depth,
        Arg::new("preserve").long("preserve").value_parser(["links"])
            .help("Preserve hard links and symbolic links without following targets; report targets escaping DEST")]
}

/// Time behavior kept separate so existing option literals remain compatible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeOptions {
    /// Set access and modification times, restoring directories after children.
    pub preserve_times: bool,
}
impl TimeOptions {
    /// Parse [`export_args_with_times`]; older argument sets default to false.
    pub fn from_matches(m: &ArgMatches) -> Result<Self, CliError> {
        Ok(Self {
            preserve_times: m
                .try_get_many::<String>("preserve")
                .ok()
                .flatten()
                .is_some_and(|mut values| values.any(|v| v == "times")),
        })
    }
}
/// Tree arguments accepting `--preserve=times`, `links`, and/or `sparse`.
/// The option may also be repeated to combine preservation policies.
pub fn export_args_with_times() -> [Arg; 7] {
    let [path, dest, replace, verify, recursive, depth, preserve] = export_args_with_links();
    [path, dest, replace, verify, recursive, depth,
        preserve.value_parser(["links", "times", "sparse"]).value_delimiter(',').action(ArgAction::Append)
            .help("Preserve times, links and/or sparse holes; report unavailable times, host precision loss, and targets escaping DEST")]
}

// Compare with host metadata: success from set_times alone can hide rounding
// or clamping by the destination filesystem. Never open a symbolic link here.
fn preserve_times(local: &Path, metadata: &TreeMetadata) -> Result<String, CliError> {
    let mut notes = Vec::new();
    let mut times = fs::FileTimes::new();
    for (label, time) in [
        ("access", metadata.accessed),
        ("modification", metadata.modified),
    ] {
        if let Some(time) = time {
            if time < std::time::UNIX_EPOCH {
                notes.push(format!("pre-epoch {label} time"));
            }
            times = if label == "access" {
                times.set_accessed(time)
            } else {
                times.set_modified(time)
            };
        }
    }
    if metadata.accessed.is_none() && metadata.modified.is_none() {
        return Ok("source times unavailable".into());
    }
    if metadata.accessed.is_none() || metadata.modified.is_none() {
        notes.push("one source time unavailable".into());
    }
    let failed = |e| {
        CliError::failed(format!(
            "times not preserved exactly{}: {e}",
            if notes.is_empty() {
                String::new()
            } else {
                format!(" ({})", notes.join("; "))
            }
        ))
    };
    let mut open = OpenOptions::new();
    open.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES, plus directory access.
        open.access_mode(0x180).custom_flags(0x02000000);
    }
    let file = open.open(local).map_err(failed)?;
    file.set_times(times).map_err(failed)?;
    let actual = file.metadata().map_err(failed)?;
    for (label, wanted, actual) in [
        ("access", metadata.accessed, actual.accessed()),
        ("modification", metadata.modified, actual.modified()),
    ] {
        if let Some(wanted) = wanted {
            let actual = actual.map_err(failed)?;
            if actual != wanted {
                return Err(failed(io::Error::other(format!(
                    "{label} time rounded or clamped by destination; requested {wanted:?}, observed {actual:?}"
                ))));
            }
        }
    }
    Ok(notes.join("; "))
}

fn append_reason(reason: &mut String, note: &str) {
    if !note.is_empty() {
        if !reason.is_empty() {
            reason.push_str("; ");
        }
        reason.push_str(note);
    }
}

// Use exclusive creation; replacing a name stages the link beside it and
// renames it atomically, so an error cannot remove the previous destination.
fn publish_link(
    local: &Path,
    replace: bool,
    create: impl Fn(&Path) -> io::Result<()>,
) -> Result<(), CliError> {
    let parent = local
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let failed = |e| CliError::failed(format!("publish link {}: {e}", local.display()));
    if !replace {
        create(local).map_err(failed)?;
    } else {
        let mut staging = None;
        for _ in 0..1000u32 {
            let candidate = parent.join(format!(".core-link-{}.partial", fresh_suffix()));
            match create(&candidate) {
                Ok(()) => {
                    staging = Some(candidate);
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(failed(e)),
            }
        }
        let staging = staging.ok_or_else(|| CliError::failed("no free link staging name"))?;
        if let Err(e) = fs::rename(&staging, local) {
            let _ = fs::remove_file(&staging);
            return Err(failed(e));
        }
    }
    sync_dir(parent).map_err(failed)
}
fn create_symbolic_link(link: &SymbolicLink, local: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&link.target, local)
    }
    #[cfg(windows)]
    {
        if link.target_is_directory {
            std::os::windows::fs::symlink_dir(&link.target, local)
        } else {
            std::os::windows::fs::symlink_file(&link.target, local)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (link, local);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "symbolic links unsupported",
        ))
    }
}
fn target_escapes(target: &Path, mut parent_depth: usize) -> bool {
    use std::path::Component;
    for part in target.components() {
        match part {
            Component::RootDir | Component::Prefix(_) => return true,
            Component::ParentDir if parent_depth == 0 => return true,
            Component::ParentDir => parent_depth -= 1,
            Component::Normal(_) => parent_depth += 1,
            Component::CurDir => {}
        }
    }
    false
}
struct TreeFile<'a> {
    source: &'a mut dyn TreeSource,
    path: &'a Path,
    size: u64,
}
impl FileSource for TreeFile<'_> {
    fn image_path(&self) -> Option<&Path> {
        self.source.image_path()
    }
    fn size(&self) -> u64 {
        self.size
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, CliError> {
        self.source.read_file_at(self.path, offset, buf)
    }
}
fn safe_name(name: &OsStr) -> bool {
    use std::path::Component;
    let bytes = name.as_encoded_bytes();
    !bytes.is_empty()
        && name != "."
        && name != ".."
        && !bytes.iter().any(|b| [0, b'/', b'\\'].contains(b))
        // Win32 strips trailing dots/spaces and interprets colons as streams.
        && (!cfg!(windows)
            || (!bytes.contains(&b':') && !matches!(bytes.last(), Some(b'.' | b' '))))
        && matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
}

/// Reserve source names on the destination filesystem before copying anything.
/// Real lookups, rather than a Unicode case table, decide which names alias.
/// A private child directory inherits the destination's case behavior; its
/// markers disappear before any of the queued children are exported.
struct NameProbe(Option<PathBuf>);
impl NameProbe {
    fn new(parent: &Path) -> Result<Self, CliError> {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        for _ in 0..1000u32 {
            let dir = parent.join(format!(".core-name-probe-{}", fresh_suffix()));
            match builder.create(&dir) {
                Ok(()) => return Ok(Self(Some(dir))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(CliError::failed(format!("probe destination names: {e}"))),
            }
        }
        Err(CliError::failed("no free destination name-probe directory"))
    }

    fn reserve(&self, name: &OsStr) -> Result<(), CliError> {
        let marker = self.0.as_ref().expect("probe is active").join(name);
        let failed = |e| {
            CliError::failed(format!(
                "probe destination name {}: {e}",
                name.to_string_lossy()
            ))
        };
        match fs::symlink_metadata(&marker) {
            Ok(_) => {
                let first = fs::read_to_string(&marker).map_err(failed)?;
                return Err(CliError::refused(format!("collides with {first}")));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(failed(e)),
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(marker)
            .map_err(failed)?;
        file.write_all(name.to_string_lossy().as_bytes())
            .map_err(failed)
    }

    fn finish(mut self) -> Result<(), CliError> {
        fs::remove_dir_all(self.0.as_ref().expect("probe is active"))
            .map_err(|e| CliError::failed(format!("remove destination name probes: {e}")))?;
        self.0 = None;
        Ok(())
    }
}
impl Drop for NameProbe {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
/// What a directory's two readings must agree on, up to the end of a page.
#[derive(Default)]
struct Listed {
    count: u64,
    hash: DefaultHasher,
}
impl Listed {
    fn add(&mut self, entry: &TreeEntry) {
        self.count += 1;
        entry.name.hash(&mut self.hash);
        std::mem::discriminant(&entry.metadata.kind).hash(&mut self.hash);
        entry.metadata.inode.hash(&mut self.hash);
    }
    /// The count and hash so far, 16 bytes.
    fn mark(&self) -> (u64, u64) {
        (self.count, self.hash.finish())
    }
}

/// The children of a wide directory not queued yet, after every name of it was
/// checked against the others.
struct Rest {
    path: PathBuf,
    local: PathBuf,
    depth: usize,
    pages: Pages,
    /// Positions of the refused names, which are reported already.
    refused: VecDeque<u64>,
    listed: Listed,
    /// What `listed` must be after each page: 16 bytes per [`EXPORT_PAGE`]
    /// children, so no child of a page that differs is queued.
    expected: VecDeque<(u64, u64)>,
    /// The directory's place in the report, and the status it was counted as.
    item: usize,
    status: usize,
}
impl Rest {
    /// The next page's children. `pages.done` says whether it was the last.
    fn next(&mut self, source: &mut dyn TreeSource) -> Result<Vec<Pending>, CliError> {
        let changed = || CliError::failed("directory listing changed during the export");
        let children = self.pages.read(source, &self.path)?;
        let first = self.listed.count;
        for child in &children {
            self.listed.add(child);
        }
        // The whole page, before any of it is queued: the refused names are
        // known by position only.
        if self.expected.pop_front() != Some(self.listed.mark())
            || self.pages.done != self.expected.is_empty()
        {
            return Err(changed());
        }
        let mut queued = Vec::new();
        for (position, child) in (first..).zip(children) {
            if self.refused.front() == Some(&position) {
                self.refused.pop_front();
            } else if !safe_name(&child.name) {
                // Two pages may share a hash; an unsafe name is never joined.
                return Err(changed());
            } else {
                queued.push(Pending::child(&self.path, &self.local, child, self.depth));
            }
        }
        Ok(queued)
    }
}

enum Pending {
    Item(PathBuf, PathBuf, TreeMetadata, usize),
    Rest(Box<Rest>),
}
impl Pending {
    fn child(path: &Path, local: &Path, child: TreeEntry, depth: usize) -> Self {
        Self::Item(
            image_join(path, &child.name),
            local.join(&child.name),
            child.metadata,
            depth.saturating_add(1),
        )
    }
}

/// Export a file or, with `recursive`, a directory into a local destination.
/// Every visited item appears once in the report, with counts for all four
/// statuses. A refused/skipped directory is not enumerated. Any incomplete
/// item makes the outcome nonzero; item errors do not stop siblings. Existing
/// directories merge; symlinks and directory cycles are refused. Within each
/// directory, the first source name wins and later names that the destination
/// filesystem considers equivalent are refused, even with `--replace`.
/// A source that pages is never asked for a whole directory. A directory of
/// more than one page is paged twice: once to check every name before copying
/// anything, so one that cannot be listed copies no child, and once to copy. A
/// directory whose second reading fails or differs is reported as failed, and
/// no child of the page that differs, or of a later one, is copied. Comparing
/// the readings takes 16 bytes per 256 children of such a directory, and 8 per
/// refused name, until it is copied.
/// No snapshot or protection against concurrent source/destination mutation
/// is promised.
/// On Unix, cancellation stops further items, retains completed entries, and
/// reports the in-flight and queued paths with status 130 (SIGINT) or 143
/// (SIGTERM). Cancellation is the exception to continuing after item errors.
/// A queued path with `"remaining": true` is a paged directory, for the children
/// not listed yet. Nothing is in flight when the signal is seen between pages.
pub fn export_tree(
    request: &ExportRequest,
    source: &mut dyn TreeSource,
    options: TreeOptions,
) -> Result<Outcome, CliError> {
    export_tree_with_links(request, source, options, LinkOptions::default())
}
/// Export with explicit link preservation. File identities are source-wide;
/// only successfully published files become hard-link anchors. Symbolic targets
/// are copied unchanged, with escaping targets reported as completed warnings.
/// Repeated directories are refused as `loop` under either link policy.
/// Drivers must supply [`TreeSource::symbolic_link`] to identify symbolic links;
/// unclassified `Other` entries retain their existing unsupported status.
pub fn export_tree_with_links(
    request: &ExportRequest,
    source: &mut dyn TreeSource,
    options: TreeOptions,
    links: LinkOptions,
) -> Result<Outcome, CliError> {
    export_tree_with_times(request, source, options, links, TimeOptions::default())
}
/// Export with optional access and modification time preservation.
/// Files are timestamped after publication and verification; directories after
/// all descendants. Failed settings or inexact host read-back fail that item
/// without removing its published contents or stopping siblings. Missing source
/// times and pre-epoch values are reported. Symbolic links are never followed;
/// their times are left to the host and this limitation is reported.
pub fn export_tree_with_times(
    request: &ExportRequest,
    source: &mut dyn TreeSource,
    options: TreeOptions,
    links: LinkOptions,
    times: TimeOptions,
) -> Result<Outcome, CliError> {
    let mut stderr = io::stderr();
    let terminal = stderr.is_terminal();
    let mut progress = Progress::new(&mut stderr, terminal, ProgressOptions::default());
    export_tree_with_progress(request, source, options, links, times, &mut progress)
}

// Keep enough of the progress prepass to avoid rereading small trees.
const LISTING_CACHE_BYTES: usize = 8 * 1024 * 1024;

struct ListingCache {
    entries: HashMap<PathBuf, Vec<TreeEntry>>,
    remaining: usize,
}

impl ListingCache {
    fn new(budget: usize) -> Self {
        Self {
            entries: HashMap::new(),
            remaining: budget,
        }
    }

    fn keep(&mut self, path: PathBuf, children: Vec<TreeEntry>) {
        // Charge the owned allocations, plus space for the map entry and
        // bucket slack. A single oversize listing is never retained.
        let mut bytes = (2 * size_of::<(PathBuf, Vec<TreeEntry>)>())
            .saturating_add(path.capacity())
            .saturating_add(children.capacity().saturating_mul(size_of::<TreeEntry>()));
        for child in &children {
            bytes = bytes.saturating_add(child.name.capacity());
        }
        if let Some(remaining) = self.remaining.checked_sub(bytes) {
            self.remaining = remaining;
            self.entries.insert(path, children);
        }
    }

    fn take(&mut self, path: &Path) -> Option<Vec<TreeEntry>> {
        self.entries.remove(path)
    }
}

// Enumerate metadata only, never content. A failed listing, cycle, depth bound
// or counter overflow makes totals unknown; normal traversal reports the error.
fn totals(
    source: &mut dyn TreeSource,
    root: &Path,
    metadata: TreeMetadata,
    max_depth: usize,
    listings: &mut ListingCache,
    cancellation: &Cancellation,
) -> Option<(u64, u64)> {
    enum Pending {
        Item(PathBuf, TreeMetadata, usize),
        /// The pages of a wide directory not read yet.
        Rest(PathBuf, Pages, usize),
    }
    let queue = |pending: &mut Vec<_>, path: &Path, children: &[TreeEntry], depth: usize| {
        for child in children.iter().filter(|child| safe_name(&child.name)) {
            pending.push(Pending::Item(
                image_join(path, &child.name),
                child.metadata.clone(),
                depth.saturating_add(1),
            ));
        }
    };
    let mut pending = vec![Pending::Item(root.to_path_buf(), metadata, 0usize)];
    let mut seen = HashSet::new();
    let (mut bytes, mut files) = (0u64, 0u64);
    while let Some(next) = pending.pop() {
        cancellation.check(0, 0).ok()?;
        let (path, metadata, depth) = match next {
            Pending::Item(path, metadata, depth) => (path, metadata, depth),
            Pending::Rest(path, mut pages, depth) => {
                let children = pages.read(source, &path).ok()?;
                let done = pages.done;
                let parent = path.clone();
                if !done {
                    pending.push(Pending::Rest(path, pages, depth));
                }
                queue(&mut pending, &parent, &children, depth);
                continue;
            }
        };
        if depth > max_depth {
            return None;
        }
        match metadata.kind {
            TreeKind::File => {
                bytes = bytes.checked_add(metadata.size)?;
                files = files.checked_add(1)?;
            }
            TreeKind::Directory => {
                if !seen.insert(metadata.inode) {
                    return None;
                }
                if source.pages_directories() {
                    let mut pages = Pages::new(EXPORT_PAGE);
                    let children = pages.read(source, &path).ok()?;
                    if !pages.done {
                        pending.push(Pending::Rest(path.clone(), pages, depth));
                        queue(&mut pending, &path, &children, depth);
                        continue;
                    }
                    queue(&mut pending, &path, &children, depth);
                    listings.keep(path, children);
                } else {
                    let children = source.read_dir(&path).ok()?;
                    queue(&mut pending, &path, &children, depth);
                    listings.keep(path, children);
                }
            }
            TreeKind::Other => {}
        }
    }
    Some((bytes, files))
}

/// Export a tree with pre-counted logical regular-file totals and stderr-only
/// progress. Totals are unknown when metadata cannot be enumerated completely.
/// Listings are cached to avoid reading directories twice or changing captured
/// access times during counting; a directory of more than one page is not
/// cached but paged again. No source snapshot is promised.
pub fn export_tree_with_progress(
    request: &ExportRequest,
    source: &mut dyn TreeSource,
    options: TreeOptions,
    links: LinkOptions,
    times: TimeOptions,
    progress: &mut Progress<'_>,
) -> Result<Outcome, CliError> {
    export_tree_with_xattrs_and_progress(
        request,
        source,
        options,
        links,
        times,
        XattrOptions::default(),
        progress,
    )
}

/// Export with optional host attributes and stderr-only progress. Attribute
/// errors refuse the affected item after publication; siblings still run.
/// Attribute calls never follow symbolic links or create metadata side files.
pub fn export_tree_with_xattrs_and_progress(
    request: &ExportRequest,
    source: &mut dyn TreeSource,
    options: TreeOptions,
    links: LinkOptions,
    times: TimeOptions,
    xattrs: XattrOptions,
    progress: &mut Progress<'_>,
) -> Result<Outcome, CliError> {
    export_tree_recorded(
        request,
        source,
        options,
        (links, times, xattrs, SparseOptions::default()),
        None,
        progress,
        None,
    )
}

/// Export a tree with sparse staging, link/time policies and logical progress.
/// Existing tree entry points retain dense copies. Parse the sparse policy
/// separately from the existing option structs with [`SparseOptions::from_matches`].
pub fn export_tree_with_sparse(
    request: &ExportRequest,
    source: &mut dyn TreeSource,
    options: TreeOptions,
    links: LinkOptions,
    times: TimeOptions,
    sparse: SparseOptions,
    progress: &mut Progress<'_>,
) -> Result<Outcome, CliError> {
    export_tree_recorded(
        request,
        source,
        options,
        (links, times, XattrOptions::default(), sparse),
        None,
        progress,
        None,
    )
}

static ITEMS_SPOOL: AtomicU64 = AtomicU64::new(0);

/// Per-item export results: retained in memory by default, or streamed to an
/// on-disk JSON Lines report. Only directory items are held in memory in
/// report mode because their times are amended after their children finish;
/// all other items are spooled in order and merged into the final file.
struct ReportItems {
    memory: Vec<Json>,
    spool: Option<ItemsSpool>,
    count: usize,
    last: Option<Json>,
}
struct ItemsSpool {
    target: PathBuf,
    temp: PathBuf,
    file: Option<File>,
    directories: HashMap<usize, Json>,
}
impl Drop for ItemsSpool {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temp);
    }
}
type FinishedItems = Result<(Vec<Json>, Option<(PathBuf, u64)>), CliError>;
impl ReportItems {
    fn new(target: Option<&Path>) -> Result<Self, CliError> {
        if let Some(target) = target {
            let mut last_error = None;
            for _ in 0..16 {
                let temp = std::env::temp_dir().join(format!(
                    "fs-core-tree-items-{}-{}.tmp",
                    std::process::id(),
                    ITEMS_SPOOL.fetch_add(1, Ordering::Relaxed)
                ));
                match OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .open(&temp)
                {
                    Ok(file) => {
                        return Ok(Self {
                            memory: Vec::new(),
                            spool: Some(ItemsSpool {
                                target: target.to_path_buf(),
                                temp,
                                file: Some(file),
                                directories: HashMap::new(),
                            }),
                            count: 0,
                            last: None,
                        })
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        last_error = Some(e);
                    }
                    Err(e) => {
                        return Err(CliError::failed(format!(
                            "items report {}: {e}",
                            target.display()
                        )))
                    }
                }
            }
            return Err(CliError::failed(format!(
                "items report {}: {}",
                target.display(),
                last_error
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "could not create spool".into())
            )));
        }
        Ok(Self {
            memory: Vec::new(),
            spool: None,
            count: 0,
            last: None,
        })
    }
    fn len(&self) -> usize {
        self.count
    }
    fn push(&mut self, item: Json, keep: bool) -> Result<(), CliError> {
        let index = self.count;
        self.count += 1;
        if let Some(spool) = self.spool.as_mut() {
            self.last = Some(item.clone());
            if keep {
                spool.directories.insert(index, item);
            } else {
                let file = spool.file.as_mut().expect("open spool");
                if let Err(e) = writeln!(file, "{}", item.to_compact()) {
                    return Err(CliError::failed(format!(
                        "items report {}: {e}",
                        spool.target.display()
                    )));
                }
            }
        } else {
            self.memory.push(item);
        }
        Ok(())
    }
    fn amend(&mut self, index: usize, note: &str, failed: bool) {
        let item = if let Some(spool) = self.spool.as_mut() {
            spool.directories.get_mut(&index)
        } else {
            self.memory.get_mut(index)
        };
        if let Some(item) = item {
            amend(item, note, failed);
        }
    }
    fn last(&self) -> Option<&Json> {
        if self.spool.is_some() {
            self.last.as_ref()
        } else {
            self.memory.last()
        }
    }
    fn finish(mut self) -> FinishedItems {
        let Some(mut spool) = self.spool.take() else {
            return Ok((std::mem::take(&mut self.memory), None));
        };
        let mut file = spool.file.take().expect("open spool");
        let fail = |e: io::Error| {
            CliError::failed(format!("items report {}: {e}", spool.target.display()))
        };
        file.flush().map_err(fail)?;
        file.seek(SeekFrom::Start(0)).map_err(fail)?;
        let mut reader = BufReader::new(file);
        let output = File::create(&spool.target).map_err(fail)?;
        let mut writer = BufWriter::new(output);
        for index in 0..self.count {
            if let Some(item) = spool.directories.remove(&index) {
                writeln!(writer, "{}", item.to_compact()).map_err(fail)?;
            } else {
                let mut line = String::new();
                let read = reader.read_line(&mut line).map_err(fail)?;
                if read == 0 {
                    return Err(CliError::failed(format!(
                        "items report {}: spool ended early",
                        spool.target.display()
                    )));
                }
                writer.write_all(line.as_bytes()).map_err(fail)?;
            }
        }
        writer.flush().map_err(fail)?;
        writer.get_ref().sync_all().map_err(fail)?;
        Ok((Vec::new(), Some((spool.target.clone(), self.count as u64))))
    }
}

/// Export a tree with an opt-in on-disk JSON Lines item report. The returned
/// outcome carries `items_file` and `items_count` instead of `items`, and
/// memory stays bounded for a wide directory.
pub fn export_tree_with_items_report(
    request: &ExportRequest,
    source: &mut dyn TreeSource,
    options: TreeOptions,
    links: LinkOptions,
    times: TimeOptions,
    report: TreeReportOptions,
    progress: &mut Progress<'_>,
) -> Result<Outcome, CliError> {
    export_tree_recorded(
        request,
        source,
        options,
        (
            links,
            times,
            XattrOptions::default(),
            SparseOptions::default(),
        ),
        report.items_file.as_deref(),
        progress,
        None,
    )
}

pub(super) fn export_tree_recorded(
    request: &ExportRequest,
    source: &mut dyn TreeSource,
    options: TreeOptions,
    policies: (LinkOptions, TimeOptions, XattrOptions, SparseOptions),
    items_report: Option<&Path>,
    progress: &mut Progress<'_>,
    mut ledger: Option<&mut manifest::ExportLedger>,
) -> Result<Outcome, CliError> {
    let (links, times, xattrs, sparse) = policies;
    let cancellation = Cancellation::install()?;
    let Output::File(dest) = &request.output else {
        return Err(CliError::usage("tree export needs a local DEST"));
    };
    let _lock = source
        .image_path()
        .map(|p| ImageLock::for_export(p, &mut io::stderr().lock()))
        .transpose()?;
    let root = PathBuf::from(&request.path);
    let metadata = source.metadata(&root)?;
    if metadata.kind == TreeKind::Directory && !options.recursive {
        return Err(CliError::usage("directory source requires --recursive"));
    }
    let mut listings = ListingCache::new(LISTING_CACHE_BYTES);
    if progress.enabled() {
        let totals = totals(
            source,
            &root,
            metadata.clone(),
            options.max_depth,
            &mut listings,
            &cancellation,
        );
        progress.set_totals(totals.map(|t| t.0), totals.map(|t| t.1));
    }
    let mut pending = vec![Pending::Item(root, dest.clone(), metadata, 0usize)];
    let mut directories = HashSet::new();
    let mut files: HashMap<u64, (PathBuf, Copied)> = HashMap::new();
    let mut items = ReportItems::new(items_report)?;
    let mut counts = [0u64; 5];
    let mut verified_skips = 0u64;
    let mut cancel_code = 0;
    let mut in_flight = Json::Null;
    let mut merged = 0u64;
    let mut deferred_times = Vec::new();
    while let Some(next) = pending.pop() {
        let (path, local, metadata, depth) = match next {
            Pending::Item(path, local, metadata, depth) => (path, local, metadata, depth),
            Pending::Rest(mut rest) => {
                if let Err(e) = cancellation.check(0, 0) {
                    cancel_code = e.code;
                    pending.push(Pending::Rest(rest));
                    break;
                }
                match rest.next(source) {
                    Ok(queued) => {
                        if !rest.pages.done {
                            pending.push(Pending::Rest(rest));
                        }
                        pending.extend(queued.into_iter().rev());
                    }
                    Err(e) => {
                        counts[rest.status] -= 1;
                        counts[3] += 1;
                        items.amend(rest.item, &e.message, true);
                        // A failed directory is not given its times.
                        deferred_times.retain(|(_, _, item)| *item != rest.item);
                    }
                }
                continue;
            }
        };
        let regular = metadata.kind == TreeKind::File;
        let directory = metadata.kind == TreeKind::Directory;
        if regular {
            progress.begin_file(&path, Some(metadata.size));
        }
        let mut reason = String::new();
        let mut evidence = Json::Null;
        let mut identity = None;
        let mut completion = None;
        let mut rest = None;
        let result = (|| -> Result<usize, CliError> {
            cancellation.check(0, metadata.size)?;
            if depth > options.max_depth {
                return Err(CliError::failed("maximum depth exceeded"));
            }
            if let Some(image) = source.image_path() {
                refuse_image_alias(image, &local).map_err(|e| CliError::refused(e.message))?;
            }
            let existing = match fs::symlink_metadata(&local) {
                Ok(m) => Some(m),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(CliError::failed(e.to_string())),
            };
            // Every parent below DEST was checked as a directory before its
            // children were queued. Do not follow a destination entry's link.
            if existing
                .as_ref()
                .is_some_and(|m| m.file_type().is_symlink())
            {
                return Err(CliError::refused("destination is a symlink"));
            }
            match metadata.kind {
                TreeKind::Other => {
                    if let Some(link) = source.symbolic_link(&path)? {
                        if !links.preserve_links {
                            return Err(CliError::refused(
                                "symbolic link requires --preserve=links",
                            ));
                        }
                        if existing
                            .as_ref()
                            .is_some_and(|m| m.is_dir() || !request.replace)
                        {
                            return Err(CliError::refused(
                                "destination exists; --replace permits existing files only",
                            ));
                        }
                        cancellation.check(0, 0)?;
                        publish_link(&local, request.replace, |p| create_symbolic_link(&link, p))?;
                        reason = if target_escapes(&link.target, depth.saturating_sub(1)) {
                            "symbolic link preserved; target escapes DEST"
                        } else {
                            "symbolic link preserved"
                        }
                        .into();
                        if times.preserve_times {
                            append_reason(
                                &mut reason,
                                "symbolic link times not preserved; target not followed",
                            );
                        }
                        return Ok(0);
                    }
                    reason = "unsupported entry type".into();
                    return Ok(1);
                }
                TreeKind::File => {
                    if let Some(ledger) = ledger.as_deref() {
                        if let Some(entry) = ledger.resume_tree(
                            source,
                            &path,
                            metadata.size,
                            &local,
                            &cancellation,
                        )? {
                            let skipped = manifest::skipped(
                                &ExportRequest {
                                    path: path.clone().into_os_string(),
                                    output: Output::File(local.clone()),
                                    replace: request.replace,
                                },
                                &local,
                                entry,
                            );
                            reason = skipped.text.expect("earlier verification has text");
                            evidence = skipped.report.expect("earlier verification has evidence");
                            verified_skips += 1;
                            progress.advance(metadata.size);
                            return Ok(1);
                        }
                    }
                    if ledger.is_some() && options.verify {
                        identity = Some(manifest::export_identity(
                            source.manifest_identity(&path)?,
                            &path,
                            source.image_path(),
                        )?);
                    }
                    if existing
                        .as_ref()
                        .is_some_and(|m| m.is_dir() || !request.replace)
                    {
                        return Err(CliError::refused(
                            "destination exists; --replace permits existing files only",
                        ));
                    }
                    if let Some((first, copied)) = files.get(&metadata.inode) {
                        if links.preserve_links {
                            cancellation.check(0, metadata.size)?;
                            publish_link(&local, request.replace, |p| fs::hard_link(first, p))?;
                            evidence = Json::object([
                                ("bytes", Json::from(copied.bytes)),
                                ("sha256", Json::from(copied.sha256_hex())),
                            ]);
                            completion = Some(copied.clone());
                            reason = "hard link preserved".into();
                            progress.advance(metadata.size);
                            return Ok(0);
                        }
                        reason = "hard link copied as separate file; links not preserved".into();
                    }
                    let copied = copy_file(
                        &mut TreeFile {
                            source,
                            path: &path,
                            size: metadata.size,
                        },
                        Destination::File {
                            path: &local,
                            replace: request.replace,
                        },
                        CopyOptions {
                            verify: options.verify,
                            sparse,
                            ..CopyOptions::default()
                        },
                        progress,
                        &cancellation,
                    )?;
                    evidence = Json::object([
                        ("bytes", Json::from(copied.bytes)),
                        ("sha256", Json::from(copied.sha256_hex())),
                    ]);
                    files
                        .entry(metadata.inode)
                        .or_insert_with(|| (local.clone(), copied.clone()));
                    completion = Some(copied);
                }
                TreeKind::Directory => {
                    if !directories.insert(metadata.inode) {
                        return Err(CliError::refused("loop: directory inode already visited"));
                    }
                    if existing.as_ref().is_some_and(|m| !m.is_dir()) {
                        return Err(CliError::refused(
                            "destination exists and is not a directory",
                        ));
                    }
                    if existing.is_some() {
                        merged += 1;
                        reason = "merged into existing directory".into();
                    } else {
                        fs::create_dir(&local).map_err(|e| CliError::failed(e.to_string()))?;
                    }
                    let mut pages = None;
                    let mut children = match listings.take(&path) {
                        Some(children) => children,
                        None if source.pages_directories() => {
                            pages.insert(Pages::new(EXPORT_PAGE)).read(source, &path)?
                        }
                        None => source.read_dir(&path)?,
                    };
                    let mut pages = pages.filter(|pages| !pages.done);
                    let wide = pages.is_some();
                    cancellation.check(0, 0)?;
                    let probe = NameProbe::new(&local)?;
                    let mut queued = Vec::new();
                    let mut refused = VecDeque::new();
                    let mut listed = Listed::default();
                    let mut expected = VecDeque::new();
                    loop {
                        for child in children {
                            let position = listed.count;
                            listed.add(&child);
                            let checked = if safe_name(&child.name) {
                                probe.reserve(&child.name)
                            } else {
                                Err(CliError::refused("unsafe entry name"))
                            };
                            if let Err(e) = checked {
                                let status = if e.code == super::super::output::EXIT_UNSUPPORTED {
                                    2
                                } else {
                                    3
                                };
                                counts[status] += 1;
                                items.push(
                                    Json::object([
                                        ("parent", Json::from(path.display().to_string())),
                                        (
                                            "name",
                                            Json::from(child.name.to_string_lossy().into_owned()),
                                        ),
                                        (
                                            "status",
                                            Json::from(
                                                ["completed", "skipped", "refused", "failed"]
                                                    [status],
                                            ),
                                        ),
                                        ("reason", Json::from(e.message)),
                                    ]),
                                    false,
                                )?;
                                if wide {
                                    refused.push_back(position);
                                }
                            } else if !wide {
                                queued.push(Pending::child(&path, &local, child, depth));
                            }
                        }
                        if wide {
                            expected.push_back(listed.mark());
                        }
                        match &mut pages {
                            Some(pages) if !pages.done => {
                                cancellation.check(0, 0)?;
                                children = pages.read(source, &path)?;
                            }
                            _ => break,
                        }
                    }
                    probe.finish()?;
                    // The stack is LIFO; reversing preserves the driver's
                    // listing order, including which spelling wins a collision.
                    pending.extend(queued.into_iter().rev());
                    if wide {
                        rest = Some(Box::new(Rest {
                            path: path.clone(),
                            local: local.clone(),
                            depth,
                            pages: Pages::new(EXPORT_PAGE),
                            refused,
                            listed: Listed::default(),
                            expected,
                            item: 0,
                            status: 0,
                        }));
                    }
                }
            }
            Ok(0)
        })();
        let result = result.and_then(|status| {
            if status == 0 && xattrs.preserve_xattrs {
                xattrs::preserve(&local, source.extended_attributes(&path)?)?;
                preserve_named_streams(source, &path, &mut xattrs::HostStreams, &local, xattrs)?;
            }
            if status == 0 && times.preserve_times && metadata.kind == TreeKind::File {
                append_reason(&mut reason, &preserve_times(&local, &metadata)?);
            }
            if let (Some(ledger), Some(identity), Some(copied)) =
                (ledger.as_mut(), identity, completion)
            {
                // A ledger error aborts traversal: later copies cannot outrun evidence.
                ledger.record(identity, &local, &copied)?;
            }
            Ok(status)
        });
        if ledger.as_ref().is_some_and(|ledger| ledger.failed) {
            return Err(result.expect_err("a failed append stops the transfer"));
        }
        let status = match result {
            Ok(s) => s,
            Err(e) => {
                let cancelled = cancel::is_cancelled(&e);
                reason = e.message;
                if cancelled {
                    cancel_code = e.code;
                    4
                } else if e.code == super::super::output::EXIT_UNSUPPORTED {
                    2
                } else {
                    3
                }
            }
        };
        counts[status] += 1;
        if regular {
            progress.finish_file(status == 0 || (status == 1 && !matches!(evidence, Json::Null)));
        }
        if status == 0 && times.preserve_times && directory {
            deferred_times.push((local.clone(), metadata, items.len()));
        }
        if let Some(mut rest) = rest {
            (rest.item, rest.status) = (items.len(), status);
            pending.push(Pending::Rest(rest));
        }
        items.push(
            Json::object([
                ("path", Json::from(path.display().to_string())),
                ("destination", Json::from(local.display().to_string())),
                (
                    "status",
                    Json::from(["completed", "skipped", "refused", "failed", "cancelled"][status]),
                ),
                ("reason", Json::from(reason)),
                ("copy", evidence),
            ]),
            directory,
        )?;
        if cancel_code != 0 {
            in_flight = items.last().expect("cancelled item was recorded").clone();
            break;
        }
    }
    // Reverse visitation order restores every child directory before its parent.
    for (local, metadata, index) in deferred_times.into_iter().rev() {
        if cancel_code != 0 {
            break;
        }
        let (note, failed) = match preserve_times(&local, &metadata) {
            Ok(note) => (note, false),
            Err(e) => (e.message, true),
        };
        if failed {
            counts[0] -= 1;
            counts[3] += 1;
        }
        items.amend(index, &note, failed);
    }
    let (items_memory, items_file) = items.finish()?;
    let mut report = vec![
        ("completed", Json::from(counts[0])),
        ("skipped", Json::from(counts[1])),
        ("refused", Json::from(counts[2])),
        ("failed", Json::from(counts[3])),
        ("merged_directories", Json::from(merged)),
        ("cancelled", Json::from(cancel_code != 0)),
        (
            "signal",
            if cancel_code == 0 {
                Json::Null
            } else {
                Json::from(u64::from(cancel_code - 128))
            },
        ),
        ("in_flight", in_flight),
        (
            "pending",
            Json::Arr(
                pending
                    .into_iter()
                    .rev()
                    .map(|pending| {
                        let (path, local, remaining) = match &pending {
                            Pending::Item(path, local, ..) => (path, local, false),
                            Pending::Rest(rest) => (&rest.path, &rest.local, true),
                        };
                        let mut fields = vec![
                            ("path", Json::from(path.display().to_string())),
                            ("destination", Json::from(local.display().to_string())),
                        ];
                        if remaining {
                            fields.push(("remaining", Json::from(true)));
                        }
                        Json::object(fields)
                    })
                    .collect(),
            ),
        ),
    ];
    match items_file {
        Some((path, count)) => {
            report.push(("items_file", Json::from(path.display().to_string())));
            report.push(("items_count", Json::from(count)));
        }
        None => report.push(("items", Json::Arr(items_memory))),
    }
    Ok(
        Outcome::report(Json::object(report)).with_code(if cancel_code != 0 {
            cancel_code
        } else {
            tree_exit_code(&counts, verified_skips)
        }),
    )
}

/// Adds to a reported item's reason, and makes it failed.
fn amend(item: &mut Json, note: &str, failed: bool) {
    if let Json::Obj(fields) = item {
        for (key, value) in fields {
            if key == "reason" {
                if let Json::Str(reason) = value {
                    append_reason(reason, note);
                }
            } else if key == "status" && failed {
                *value = Json::from("failed");
            }
        }
    }
}

/// The exit status of a tree transfer that ran to its end, from its counts of
/// completed, skipped, refused and failed items. 0 when every item is there;
/// [`EXIT_PARTIAL`] when some are not but the report's others are usable; and
/// [`EXIT_FAILED`] when nothing was published to use.
///
/// [`EXIT_PARTIAL`]: super::super::output::EXIT_PARTIAL
/// [`EXIT_FAILED`]: super::super::output::EXIT_FAILED
pub(super) fn tree_exit_code(counts: &[u64], verified_skips: u64) -> u8 {
    use super::super::output::{EXIT_FAILED, EXIT_PARTIAL};
    if counts[1] <= verified_skips && counts[2..].iter().all(|n| *n == 0) {
        0
    } else if counts[0] != 0 || verified_skips != 0 {
        EXIT_PARTIAL
    } else {
        EXIT_FAILED
    }
}

#[cfg(test)]
mod exit_code_tests {
    use super::super::super::output::{EXIT_FAILED, EXIT_PARTIAL};
    use super::tree_exit_code;

    #[test]
    fn prepass_retains_only_listings_that_fit_the_budget() {
        use super::{ListingCache, Path, PathBuf, TreeEntry, TreeKind, TreeMetadata};

        let child = TreeEntry {
            name: "child".into(),
            metadata: TreeMetadata {
                kind: TreeKind::File,
                size: 1,
                inode: 1,
                accessed: None,
                modified: None,
            },
        };
        let mut cache = ListingCache::new(1024);
        cache.keep(PathBuf::from("/first"), vec![child.clone()]);
        cache.keep(PathBuf::from("/wide"), vec![child; 1024]);
        for i in 0..1024 {
            cache.keep(PathBuf::from(format!("/dir{i}")), Vec::new());
        }
        assert!(cache.entries.len() < 24);
        assert!(cache.take(Path::new("/wide")).is_none());
        assert_eq!(cache.take(Path::new("/first")).unwrap().len(), 1);
    }

    #[test]
    fn a_tree_exits_by_what_it_published() {
        // Completed, skipped, refused, failed, cancelled.
        assert_eq!(tree_exit_code(&[3, 0, 0, 0, 0], 0), 0);
        assert_eq!(tree_exit_code(&[0, 2, 0, 0, 0], 2), 0);
        assert_eq!(tree_exit_code(&[3, 0, 0, 1, 0], 0), EXIT_PARTIAL);
        assert_eq!(tree_exit_code(&[3, 0, 1, 0, 0], 0), EXIT_PARTIAL);
        assert_eq!(tree_exit_code(&[3, 1, 0, 0, 0], 0), EXIT_PARTIAL);
        assert_eq!(tree_exit_code(&[0, 2, 0, 1, 0], 2), EXIT_PARTIAL);
        assert_eq!(tree_exit_code(&[0, 0, 1, 1, 0], 0), EXIT_FAILED);
    }
}
