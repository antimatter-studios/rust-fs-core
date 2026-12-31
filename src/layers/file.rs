//! FileAPI: browse, read and copy files on a volume whose namespace is
//! intact.
//!
//! A driver implements four methods -- [`FileAPI::root`],
//! [`FileAPI::read_dir`], [`FileAPI::metadata`] and [`FileAPI::read_at`] --
//! over a node handle of its own choosing. Path lookup and copying are
//! provided on top of them, so every driver resolves paths and copies files
//! the same way.

use super::volume::{ApiError, VolumeAPI};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;

/// Bytes [`FileAPI::copy_to`] reads per call.
const COPY_CHUNK: usize = 256 * 1024;

/// Entries [`FileAPI::lookup_bytes`] asks for per page.
const LOOKUP_PAGE: NonZeroUsize = NonZeroUsize::new(256).unwrap();

/// What kind of object a node is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum NodeKind {
    File,
    Directory,
    Symlink,
    /// A device node, FIFO, socket or other special file.
    Special,
}

/// A time as seconds and nanoseconds since the Unix epoch, UTC. A format
/// with local times or coarser units converts as best it can and says so in
/// its documentation.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub struct Timestamp {
    pub seconds: i64,
    pub nanoseconds: u32,
}

/// A node's metadata, in format-neutral terms. Fields a format does not
/// record are `None`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Metadata {
    pub kind: NodeKind,
    /// The logical length in bytes; 0 for a directory where the format has
    /// no meaningful length for one.
    pub size: u64,
    /// Bytes allocated on the volume, where the format records it.
    pub allocated: Option<u64>,
    pub created: Option<Timestamp>,
    pub modified: Option<Timestamp>,
    pub accessed: Option<Timestamp>,
    /// Unix permission bits, where the format records them.
    pub mode: Option<u32>,
    /// Hard link count, where the format records it.
    pub links: Option<u64>,
    /// The format's own attribute bits (FAT and NTFS attributes, ext4 flags).
    pub attributes: Option<u64>,
}

impl Metadata {
    /// Metadata with only a kind and a size.
    pub fn new(kind: NodeKind, size: u64) -> Self {
        Self {
            kind,
            size,
            allocated: None,
            created: None,
            modified: None,
            accessed: None,
            mode: None,
            links: None,
            attributes: None,
        }
    }
}

/// One entry of a directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirEntry<N> {
    /// The name, decoded from the format's encoding. Never empty, never
    /// `.` or `..`, and never holding `/` or NUL.
    pub name: String,
    /// The name as a byte string: exactly the stored bytes on a format whose
    /// names are bytes (ext4, XFS, Btrfs, bcachefs, EROFS, SquashFS), and the
    /// UTF-8 of `name` on one that stores a text encoding (FAT, exFAT, NTFS).
    /// [`FileAPI::lookup_bytes`] matches it, so an entry whose name is not
    /// UTF-8 can still be found by path.
    pub bytes: Vec<u8>,
    /// True when `bytes` did not decode and `name` holds replacement
    /// characters. Such an entry is found by [`FileAPI::lookup_bytes`], not by
    /// [`FileAPI::lookup`].
    pub lossy: bool,
    pub kind: NodeKind,
    /// The logical size, as the directory records it or as the node's
    /// metadata gives it.
    pub size: u64,
    /// The handle for [`FileAPI::metadata`], [`FileAPI::read_at`] and, for a
    /// directory, [`FileAPI::read_dir`].
    pub node: N,
}

/// Where a directory listing continues, as [`FileAPI::read_dir_page`] gives
/// it: bytes only the driver that issued them reads -- a slot, a B-tree key,
/// a hash and its collision number. It belongs to one directory of one volume
/// and stays good while that directory does not change, so a caller may store
/// it and use it on the same volume opened again.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DirCursor(Vec<u8>);

impl DirCursor {
    /// A cursor from a driver's own bytes, or from ones a caller stored.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// The bytes [`Self::new`] takes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Part of a directory, as [`FileAPI::read_dir_page`] returns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirPage<N> {
    pub entries: Vec<DirEntry<N>>,
    /// Where the next page starts; `None` when this page ends the directory.
    pub next: Option<DirCursor>,
}

/// The top layer: the namespace of a healthy volume.
///
/// Paths are absolute, `/`-separated and start at the root; empty components
/// are ignored, so `/`, `` and `//` all name the root. Name comparison is
/// [`FileAPI::names_match`], exact by default and overridden by
/// case-insensitive formats.
pub trait FileAPI: VolumeAPI {
    /// The driver's handle on a file or directory: an inode number, an MFT
    /// reference with its sequence, a directory entry's location. It belongs
    /// to the volume that issued it.
    type Node: Clone + fmt::Debug;

    /// The root directory.
    fn root(&self) -> Result<Self::Node, Self::Error>;

    /// Lists a directory, without `.` and `..`, in the format's native
    /// on-disk order: the order the directory records its entries in, not a
    /// sorted copy. Fails with [`ApiError::NotADirectory`] on anything else.
    fn read_dir(&self, directory: &Self::Node) -> Result<Vec<DirEntry<Self::Node>>, Self::Error>;

    /// Whether the driver pages directories itself, in bounded memory:
    /// everything [`Self::read_dir_page`] holds -- entries, decode buffers,
    /// caches it fills and cursor state -- is bounded by `limit` and a fixed
    /// amount, however wide the directory is. False by default.
    ///
    /// A driver that answers true implements `read_dir_page` and
    /// [`Self::node_identity`]. A type that wraps another `FileAPI` forwards
    /// all three; one that does not lists directories whole.
    fn pages_directories(&self) -> bool {
        false
    }

    /// Lists part of a directory: at most `limit` entries, starting where
    /// `after` says, or at the beginning. The pages in turn hold exactly what
    /// [`Self::read_dir`] gives, in the same native on-disk order, so a
    /// visitor or lookup finds the same entries in the same sequence either
    /// way. The same cursor gives the same page again, and a failed page may
    /// be asked for again.
    ///
    /// Every page makes progress: one with a `next` is not empty, and `next`
    /// is after `after` in the directory's order. On a damaged directory too,
    /// a driver ends its pages, with an error where it must: following `next`
    /// never takes more pages than the directory's blocks can hold entries.
    /// [`Self::visit_dir`] catches cursors that repeat; it cannot tell an
    /// endless run of new ones from a wide directory.
    ///
    /// Fails with [`ApiError::NotADirectory`] on anything but a directory,
    /// and with [`ApiError::InvalidCursor`] on a cursor that cannot be one of
    /// this directory's. The default is [`ApiError::Unsupported`]: unless
    /// [`Self::pages_directories`], use [`Self::visit_dir`] or `read_dir`.
    fn read_dir_page(
        &self,
        directory: &Self::Node,
        after: Option<&DirCursor>,
        limit: NonZeroUsize,
    ) -> Result<DirPage<Self::Node>, Self::Error> {
        let _ = (directory, after, limit);
        Err(ApiError::Unsupported("paging a directory").into())
    }

    /// Which object a handle is on, as bytes: equal for two handles on one
    /// object of this volume, different for handles on different objects --
    /// an inode number, an MFT reference, an entry's location -- and free of
    /// anything that may change while the handle is held. `None` by default;
    /// a driver that [`Self::pages_directories`] answers for every handle.
    fn node_identity(&self, node: &Self::Node) -> Option<Vec<u8>> {
        let _ = node;
        None
    }

    /// Calls `visit` with each entry of a directory until it breaks or fails.
    /// Where [`Self::pages_directories`], it holds one page of at most `page`
    /// entries at a time, and `visit` sees the entries of the pages before
    /// one that fails. A page over its limit, an empty one with a next page,
    /// and cursors that repeat are [`ApiError::InvalidPage`]. A repeat is found
    /// by remembering one cursor, so `visit` may first see some of its entries
    /// again. Otherwise it is one [`Self::read_dir`].
    fn visit_dir(
        &self,
        directory: &Self::Node,
        page: NonZeroUsize,
        visit: &mut dyn FnMut(DirEntry<Self::Node>) -> Result<ControlFlow<()>, Self::Error>,
    ) -> Result<(), Self::Error> {
        if !self.pages_directories() {
            for entry in self.read_dir(directory)? {
                if visit(entry)?.is_break() {
                    break;
                }
            }
            return Ok(());
        }
        let mut after: Option<DirCursor> = None;
        // Brent's method: the cursor `steps` pages back, moved up each time
        // `steps` reaches `stride`, which doubles. A cycle of any length is
        // found once `stride` covers it.
        let mut remembered: Option<DirCursor> = None;
        let mut steps = 0u64;
        let mut stride = 1u64;
        loop {
            let DirPage { entries, next } = self.read_dir_page(directory, after.as_ref(), page)?;
            if entries.len() > page.get() {
                return Err(ApiError::InvalidPage("over its limit").into());
            }
            if next.is_some() && entries.is_empty() {
                return Err(ApiError::InvalidPage("empty with a next page").into());
            }
            for entry in entries {
                if visit(entry)?.is_break() {
                    return Ok(());
                }
            }
            if next.is_none() {
                return Ok(());
            }
            if next == remembered {
                return Err(ApiError::InvalidPage("its cursors repeat").into());
            }
            steps += 1;
            if steps == stride {
                remembered.clone_from(&next);
                steps = 0;
                stride = stride.saturating_mul(2);
            }
            after = next;
        }
    }

    fn metadata(&self, node: &Self::Node) -> Result<Metadata, Self::Error>;

    /// Reads file bytes from `offset` and returns how many were read: exactly
    /// the smaller of the bytes left in the file and the output's length, so
    /// 0 at or past the end and never a short read before it. Fails with
    /// [`ApiError::IsADirectory`] on a directory.
    fn read_at(
        &self,
        file: &Self::Node,
        offset: u64,
        output: &mut [u8],
    ) -> Result<usize, Self::Error>;

    /// A symbolic link's target, as stored. Defaults to
    /// [`ApiError::Unsupported`] for formats without links.
    fn read_link(&self, link: &Self::Node) -> Result<Vec<u8>, Self::Error> {
        let _ = link;
        Err(ApiError::Unsupported("symbolic links").into())
    }

    /// Whether a stored name matches a wanted one. Exact by default; a
    /// case-insensitive format overrides it with its own folding.
    fn names_match(&self, stored: &str, wanted: &str) -> bool {
        stored == wanted
    }

    /// Whether a stored byte name matches a wanted one: through
    /// [`Self::names_match`] when both are UTF-8, so a format's case folding
    /// still applies, and byte for byte otherwise.
    fn names_match_bytes(&self, stored: &[u8], wanted: &[u8]) -> bool {
        match (std::str::from_utf8(stored), std::str::from_utf8(wanted)) {
            (Ok(stored), Ok(wanted)) => self.names_match(stored, wanted),
            _ => stored == wanted,
        }
    }

    /// Resolves a path from the root, one [`Self::visit_dir`] per component.
    /// Symbolic links are not followed. The same as [`Self::lookup_bytes`]
    /// over the path's UTF-8.
    fn lookup(&self, path: &str) -> Result<Self::Node, Self::Error> {
        self.lookup_bytes(path.as_bytes())
    }

    /// Resolves a byte path from the root: `/`-separated, empty components
    /// ignored, each matched against [`DirEntry::bytes`] through
    /// [`Self::names_match_bytes`]. A name that is not UTF-8 is found this
    /// way. Symbolic links are not followed.
    fn lookup_bytes(&self, path: &[u8]) -> Result<Self::Node, Self::Error> {
        let mut node = self.root()?;
        let mut walked = Vec::new();
        for component in path
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty())
        {
            if self.metadata(&node)?.kind != NodeKind::Directory {
                let shown = String::from_utf8_lossy(&walked).into_owned();
                return Err(ApiError::NotADirectory(shown).into());
            }
            walked.push(b'/');
            walked.extend_from_slice(component);
            // The first match, and the whole directory read: one that cannot
            // all be read fails the lookup wherever the match is.
            let mut found = None;
            self.visit_dir(&node, LOOKUP_PAGE, &mut |entry| {
                if found.is_none() && self.names_match_bytes(&entry.bytes, component) {
                    found = Some(entry.node);
                }
                Ok(ControlFlow::Continue(()))
            })?;
            node = found
                .ok_or_else(|| ApiError::NotFound(String::from_utf8_lossy(&walked).into_owned()))?;
        }
        Ok(node)
    }

    /// Copies a file's bytes to `sink` and returns how many were copied:
    /// exactly the file's size, or an error.
    fn copy_to(&self, file: &Self::Node, sink: &mut dyn io::Write) -> Result<u64, Self::Error> {
        let size = self.metadata(file)?.size;
        let mut buffer = vec![0u8; COPY_CHUNK];
        let mut copied = 0u64;
        while copied < size {
            let want = (size - copied).min(COPY_CHUNK as u64) as usize;
            let read = self.read_at(file, copied, &mut buffer[..want])?;
            if read == 0 {
                return Err(ApiError::Bounds {
                    offset: copied,
                    length: want as u64,
                    size,
                }
                .into());
            }
            sink.write_all(&buffer[..read]).map_err(ApiError::Sink)?;
            copied += read as u64;
        }
        Ok(copied)
    }
}
