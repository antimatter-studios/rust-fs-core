//! Directory listings in pages: every driver has them, and one that reads
//! its own holds a bounded number of entries however wide the directory is.

#![cfg(feature = "layers")]

use fs_core::layers::{
    ApiError, DirCursor, DirEntry, DirPage, FileAPI, Geometry, Metadata, NodeKind, SuperblockCopy,
    VolumeAPI, VolumeHealth, VolumeSupport,
};
use std::cell::Cell;
use std::fmt;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;

#[derive(Debug)]
enum WideError {
    Api(ApiError),
    Device(String),
    Unreadable,
}

impl fmt::Display for WideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(error) => error.fmt(f),
            Self::Device(error) => f.write_str(error),
            Self::Unreadable => f.write_str("unreadable entry"),
        }
    }
}

impl std::error::Error for WideError {}

impl From<ApiError> for WideError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<fs_core::Error> for WideError {
    fn from(error: fs_core::Error) -> Self {
        Self::Device(error.to_string())
    }
}

/// A volume whose root holds `files` files, each entry made up as it is read,
/// so the test itself stores none of them. Nodes are entry numbers; the root
/// is `u64::MAX`.
struct Wide {
    files: u64,
    paged: bool,
    /// The entry that cannot be read.
    unreadable: Option<u64>,
    /// The pages that lead in, and the pages that then repeat for ever.
    cycle: Option<(u64, u64)>,
    /// Pages hold one entry more than asked.
    overrun: bool,
    /// Names match whatever their case, and entry 500 is named as entry 3 is,
    /// in capitals.
    folds: bool,
    /// Pages that may still be read, so a walk that never ends fails.
    pages_left: Cell<u64>,
    /// Entries made up so far.
    made: Cell<u64>,
    /// Whole-directory listings so far.
    listings: Cell<u64>,
}

const ROOT: u64 = u64::MAX;

impl Wide {
    fn new(files: u64, paged: bool) -> Self {
        Self {
            files,
            paged,
            unreadable: None,
            cycle: None,
            overrun: false,
            folds: false,
            pages_left: Cell::new(10_000),
            made: Cell::new(0),
            listings: Cell::new(0),
        }
    }

    fn entries(&self, from: u64, to: u64) -> Result<Vec<DirEntry<u64>>, WideError> {
        (from..to)
            .map(|index| {
                if self.unreadable == Some(index) {
                    return Err(WideError::Unreadable);
                }
                self.made.set(self.made.get() + 1);
                let name = if self.folds && index == 500 {
                    "FILE-00000003".to_string()
                } else {
                    format!("file-{index:08}")
                };
                Ok(DirEntry {
                    bytes: name.clone().into_bytes(),
                    name,
                    lossy: false,
                    kind: NodeKind::File,
                    size: index,
                    node: index,
                })
            })
            .collect()
    }
}

impl VolumeAPI for Wide {
    type Error = WideError;
    type Superblock = ();

    fn format(&self) -> &'static str {
        "wide"
    }

    fn size_bytes(&self) -> u64 {
        0
    }

    fn read_volume_bytes(&self, _: u64, _: &mut [u8]) -> Result<(), WideError> {
        Ok(())
    }

    fn geometry(&self) -> Result<Geometry, WideError> {
        Ok(Geometry::default())
    }

    fn superblock(&self) -> Result<(), WideError> {
        Ok(())
    }

    fn superblocks(&self) -> Result<Vec<SuperblockCopy<()>>, WideError> {
        Ok(Vec::new())
    }

    fn support(&self) -> Result<VolumeSupport, WideError> {
        Ok(VolumeSupport::default())
    }

    fn health(&self) -> Result<VolumeHealth, WideError> {
        Ok(VolumeHealth::from_findings(Vec::new()))
    }
}

impl FileAPI for Wide {
    type Node = u64;

    fn root(&self) -> Result<u64, WideError> {
        Ok(ROOT)
    }

    fn read_dir(&self, directory: &u64) -> Result<Vec<DirEntry<u64>>, WideError> {
        if *directory != ROOT {
            return Err(ApiError::NotADirectory(directory.to_string()).into());
        }
        self.listings.set(self.listings.get() + 1);
        self.entries(0, self.files)
    }

    fn pages_directories(&self) -> bool {
        self.paged
    }

    fn read_dir_page(
        &self,
        directory: &u64,
        after: Option<&DirCursor>,
        limit: NonZeroUsize,
    ) -> Result<DirPage<u64>, WideError> {
        if !self.paged {
            return Err(ApiError::Unsupported("paging a directory").into());
        }
        let left = self.pages_left.get();
        assert!(left > 0, "the page budget ran out");
        self.pages_left.set(left - 1);
        if *directory != ROOT {
            return Err(ApiError::NotADirectory(directory.to_string()).into());
        }
        let from = match after {
            None => 0,
            Some(cursor) => u64::from_be_bytes(
                cursor
                    .as_bytes()
                    .try_into()
                    .map_err(|_| ApiError::InvalidCursor)?,
            ),
        };
        let limit = limit.get() as u64;
        let to = (from + limit + u64::from(self.overrun)).min(self.files);
        let next = match self.cycle {
            Some((lead, length)) if to >= (lead + length) * limit => lead * limit,
            _ => to,
        };
        Ok(DirPage {
            entries: self.entries(from, to)?,
            next: (to < self.files).then(|| DirCursor::new(next.to_be_bytes().to_vec())),
        })
    }

    fn names_match(&self, stored: &str, wanted: &str) -> bool {
        stored == wanted || (self.folds && stored.eq_ignore_ascii_case(wanted))
    }

    fn metadata(&self, node: &u64) -> Result<Metadata, WideError> {
        Ok(if *node == ROOT {
            Metadata::new(NodeKind::Directory, 0)
        } else {
            Metadata::new(NodeKind::File, *node)
        })
    }

    fn read_at(&self, _: &u64, _: u64, _: &mut [u8]) -> Result<usize, WideError> {
        Ok(0)
    }
}

fn limit(entries: usize) -> NonZeroUsize {
    NonZeroUsize::new(entries).unwrap()
}

/// A driver from before pages: `Wide` with the required methods only.
struct Whole(Wide);

impl VolumeAPI for Whole {
    type Error = WideError;
    type Superblock = ();

    fn format(&self) -> &'static str {
        self.0.format()
    }

    fn size_bytes(&self) -> u64 {
        self.0.size_bytes()
    }

    fn read_volume_bytes(&self, offset: u64, output: &mut [u8]) -> Result<(), WideError> {
        self.0.read_volume_bytes(offset, output)
    }

    fn geometry(&self) -> Result<Geometry, WideError> {
        self.0.geometry()
    }

    fn superblock(&self) -> Result<(), WideError> {
        self.0.superblock()
    }

    fn superblocks(&self) -> Result<Vec<SuperblockCopy<()>>, WideError> {
        self.0.superblocks()
    }

    fn support(&self) -> Result<VolumeSupport, WideError> {
        self.0.support()
    }

    fn health(&self) -> Result<VolumeHealth, WideError> {
        self.0.health()
    }
}

impl FileAPI for Whole {
    type Node = u64;

    fn root(&self) -> Result<u64, WideError> {
        self.0.root()
    }

    fn read_dir(&self, directory: &u64) -> Result<Vec<DirEntry<u64>>, WideError> {
        self.0.read_dir(directory)
    }

    fn metadata(&self, node: &u64) -> Result<Metadata, WideError> {
        self.0.metadata(node)
    }

    fn read_at(&self, file: &u64, offset: u64, output: &mut [u8]) -> Result<usize, WideError> {
        self.0.read_at(file, offset, output)
    }
}

#[test]
fn a_driver_that_does_not_page_says_so_and_still_lists_and_visits() {
    let whole = Whole(Wide::new(10, true));
    let root = whole.root().unwrap();
    assert!(!whole.pages_directories());
    assert_eq!(whole.node_identity(&root), None);
    let cursor = DirCursor::new(vec![1]);
    for after in [None, Some(&cursor)] {
        let error = whole.read_dir_page(&root, after, limit(1)).unwrap_err();
        assert_eq!(error.to_string(), "unsupported: paging a directory");
    }
    let mut visited = Vec::new();
    whole
        .visit_dir(&root, limit(1), &mut |entry| {
            visited.push(entry);
            Ok(ControlFlow::Continue(()))
        })
        .unwrap();
    assert_eq!(visited.len(), 10);
    assert_eq!(visited, whole.read_dir(&root).unwrap());
    assert_eq!(whole.lookup("/file-00000003").unwrap(), 3);
}

#[test]
fn a_stored_cursor_resumes_at_the_same_entry() {
    let volume = Wide::new(10, true);
    let first = volume.read_dir_page(&ROOT, None, limit(4)).unwrap();
    // As a caller would keep it across a restart.
    let kept = DirCursor::new(first.next.unwrap().as_bytes().to_vec());
    for _ in 0..2 {
        let page = volume
            .read_dir_page(&ROOT, Some(&kept), limit(100))
            .unwrap();
        assert_eq!(page.entries[0].node, 4);
        assert_eq!(page.entries.len(), 6);
        assert_eq!(page.next, None);
    }
    let refused = volume.read_dir_page(&ROOT, Some(&DirCursor::new(vec![1])), limit(4));
    assert!(matches!(
        refused,
        Err(WideError::Api(ApiError::InvalidCursor))
    ));
}

#[test]
fn an_oversized_page_is_refused_before_any_of_it_is_visited() {
    let mut volume = Wide::new(100, true);
    volume.overrun = true;
    let mut visited = 0;
    let refused = volume.visit_dir(&ROOT, limit(8), &mut |_| {
        visited += 1;
        Ok(ControlFlow::Continue(()))
    });
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(visited, 0);
}

/// A lookup of an absent name would follow such pages for ever; the page budget
/// ends it, and allows a few turns of the cycle.
#[test]
fn pages_that_repeat_are_refused_whatever_the_cycle_length() {
    for lead in [0, 1, 5] {
        for length in [1, 2, 3, 7, 64, 100] {
            let mut volume = Wide::new(100_000, true);
            volume.cycle = Some((lead, length));
            volume.pages_left.set(5 * (lead + length) + 5);
            let error = volume.lookup("/absent").unwrap_err().to_string();
            assert!(
                error.contains("repeat"),
                "lead {lead}, length {length}: {error}"
            );
        }
    }
}

#[test]
fn visiting_sees_each_entry_once_and_stops_when_asked() {
    for paged in [false, true] {
        let volume = Wide::new(1000, paged);
        let mut seen = Vec::new();
        volume
            .visit_dir(&ROOT, limit(64), &mut |entry| {
                seen.push(entry.node);
                Ok(ControlFlow::Continue(()))
            })
            .unwrap();
        assert!(seen.iter().copied().eq(0..1000));
        // A driver without its own pages is listed once, not once per page.
        assert_eq!(volume.listings.get(), u64::from(!paged));
        assert_eq!(volume.made.get(), 1000);

        let mut visited = 0;
        volume
            .visit_dir(&ROOT, limit(64), &mut |_| {
                visited += 1;
                Ok(if visited == 65 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                })
            })
            .unwrap();
        assert_eq!(visited, 65);
        if paged {
            assert_eq!(volume.made.get(), 1000 + 128);
        }

        let stopped = volume.visit_dir(&ROOT, limit(64), &mut |_| Err(WideError::Unreadable));
        assert!(matches!(stopped, Err(WideError::Unreadable)));
    }
}

#[test]
fn a_page_that_cannot_be_read_fails_after_the_entries_before_it() {
    let mut volume = Wide::new(100, true);
    volume.unreadable = Some(70);
    let mut seen = 0;
    let failed = volume.visit_dir(&ROOT, limit(32), &mut |_| {
        seen += 1;
        Ok(ControlFlow::Continue(()))
    });
    assert!(matches!(failed, Err(WideError::Unreadable)));
    assert_eq!(seen, 64);
}

#[test]
fn a_driver_whose_pages_never_end_is_refused() {
    use crate::layers::toyfs::{healthy, Bug, Memory, ToyVolume};
    use fs_core::layers::OpenVolume;

    let volume = ToyVolume::open(Memory(healthy()))
        .unwrap()
        .with_pages()
        .with_bug(Bug::PageNeverEnds);
    let error = volume.lookup("/absent").unwrap_err().to_string();
    assert!(error.contains("empty with a next page"), "{error}");
}

#[test]
fn a_lookup_finds_and_fails_the_same_however_the_directory_is_read() {
    for paged in [false, true] {
        let mut volume = Wide::new(1000, paged);
        assert_eq!(volume.lookup("/file-00000003").unwrap(), 3);
        assert!(volume.lookup("/absent").is_err());

        // Two names equal under folding, on different pages: the first in the
        // listing's order, though the second is spelled as wanted.
        volume.folds = true;
        assert_eq!(volume.lookup("/FILE-00000003").unwrap(), 3);

        // An entry pages after the wanted one cannot be read.
        volume.unreadable = Some(900);
        let failed = volume.lookup("/file-00000003");
        assert!(
            matches!(failed, Err(WideError::Unreadable)),
            "paged {paged}: {failed:?}"
        );
    }
    let volume = Wide::new(1000, true);
    volume.lookup("/file-00000003").unwrap();
    assert_eq!(volume.listings.get(), 0);
}

/// Heap, measured by the allocator this test binary shares: the bound is the
/// same for a directory of a thousand entries and of a hundred thousand.
#[cfg(feature = "cli")]
#[test]
fn a_wide_directory_is_listed_in_a_fixed_amount_of_memory() {
    use crate::transfer_import::heap_peak;

    const PER_PAGE: usize = 64;
    const BOUND: usize = 64 << 10;
    let visit = |volume: &Wide| {
        let mut sum = 0u64;
        let peak = heap_peak(|| {
            volume
                .visit_dir(&ROOT, limit(PER_PAGE), &mut |entry| {
                    sum += entry.node;
                    Ok(ControlFlow::Continue(()))
                })
                .unwrap();
        });
        assert_eq!(sum, volume.files * (volume.files - 1) / 2);
        peak
    };
    let narrow = visit(&Wide::new(1_000, true));
    let wide = visit(&Wide::new(100_000, true));
    assert_eq!(narrow, wide);
    assert!(wide < BOUND, "{wide} bytes held, bound {BOUND}");

    let volume = Wide::new(100_000, true);
    let found = heap_peak(|| assert_eq!(volume.lookup("/file-00099999").unwrap(), 99_999));
    assert!(found < BOUND, "{found} bytes held, bound {BOUND}");

    // The measurement sees a listing that is not bounded: the whole of a
    // directory a tenth as wide passes the bound.
    let whole = visit(&Wide::new(10_000, false));
    assert!(whole > BOUND, "{whole} bytes held");
}

/// The issue's 1 TiB sparse fixture: a volume whose logical size is one
/// terabyte and whose single directory's entries are generated from their
/// index, so no entry table is stored. `files` is a stated 1,000x scale-down
/// of the issue's 100-million-entry directory.
const TERABYTE: u64 = 1 << 40;
const SCALED_WIDE_FILES: u64 = 100_000;

struct SparseFixture {
    files: u64,
    unreadable: Option<u64>,
    pages: Cell<u64>,
}

impl SparseFixture {
    fn new(files: u64) -> Self {
        Self {
            files,
            unreadable: None,
            pages: Cell::new(0),
        }
    }

    fn entries(&self, from: u64, to: u64) -> Result<Vec<DirEntry<u64>>, WideError> {
        (from..to)
            .map(|index| {
                if self.unreadable == Some(index) {
                    return Err(WideError::Unreadable);
                }
                let name = format!("file-{index:08}");
                Ok(DirEntry {
                    bytes: name.as_bytes().to_vec(),
                    name,
                    lossy: false,
                    kind: NodeKind::File,
                    size: index,
                    node: index,
                })
            })
            .collect()
    }
}

impl VolumeAPI for SparseFixture {
    type Error = WideError;
    type Superblock = ();

    fn format(&self) -> &'static str {
        "sparse-wide"
    }

    fn size_bytes(&self) -> u64 {
        TERABYTE
    }

    fn read_volume_bytes(&self, _: u64, _: &mut [u8]) -> Result<(), WideError> {
        Ok(())
    }

    fn geometry(&self) -> Result<Geometry, WideError> {
        Ok(Geometry::default())
    }

    fn superblock(&self) -> Result<(), WideError> {
        Ok(())
    }

    fn superblocks(&self) -> Result<Vec<SuperblockCopy<()>>, WideError> {
        Ok(Vec::new())
    }

    fn support(&self) -> Result<VolumeSupport, WideError> {
        Ok(VolumeSupport::default())
    }

    fn health(&self) -> Result<VolumeHealth, WideError> {
        Ok(VolumeHealth::from_findings(Vec::new()))
    }
}

impl FileAPI for SparseFixture {
    type Node = u64;

    fn root(&self) -> Result<u64, WideError> {
        Ok(ROOT)
    }

    fn read_dir(&self, directory: &u64) -> Result<Vec<DirEntry<u64>>, WideError> {
        if *directory != ROOT {
            return Err(ApiError::NotADirectory(directory.to_string()).into());
        }
        self.entries(0, self.files)
    }

    fn pages_directories(&self) -> bool {
        true
    }

    fn read_dir_page(
        &self,
        directory: &u64,
        after: Option<&DirCursor>,
        limit: NonZeroUsize,
    ) -> Result<DirPage<u64>, WideError> {
        self.pages.set(self.pages.get() + 1);
        if *directory != ROOT {
            return Err(ApiError::NotADirectory(directory.to_string()).into());
        }
        let from = match after {
            None => 0,
            Some(cursor) => u64::from_be_bytes(
                cursor
                    .as_bytes()
                    .try_into()
                    .map_err(|_| ApiError::InvalidCursor)?,
            ),
        };
        if from > self.files {
            return Err(ApiError::InvalidCursor.into());
        }
        let to = (from + limit.get() as u64).min(self.files);
        Ok(DirPage {
            entries: self.entries(from, to)?,
            next: (to < self.files).then(|| DirCursor::new(to.to_be_bytes().to_vec())),
        })
    }

    fn node_identity(&self, node: &u64) -> Option<Vec<u8>> {
        Some(node.to_be_bytes().to_vec())
    }

    fn metadata(&self, node: &u64) -> Result<Metadata, WideError> {
        Ok(if *node == ROOT {
            Metadata::new(NodeKind::Directory, 0)
        } else {
            Metadata::new(NodeKind::File, *node)
        })
    }

    fn read_at(&self, _: &u64, _: u64, _: &mut [u8]) -> Result<usize, WideError> {
        Ok(0)
    }
}

#[test]
fn a_terabyte_sparse_fixture_enumerates_and_resumes_like_the_vec_path() {
    let fixture = SparseFixture::new(SCALED_WIDE_FILES);
    assert_eq!(fixture.size_bytes(), TERABYTE);
    assert!(fixture.pages_directories());
    let root = fixture.root().unwrap();

    // The Vec path is the reference: every paged entry, in order, matches it.
    let listed = fixture.read_dir(&root).unwrap();
    assert_eq!(listed.len() as u64, SCALED_WIDE_FILES);
    let mut index = 0usize;
    fixture
        .visit_dir(&root, limit(64), &mut |entry| {
            assert_eq!(entry, listed[index]);
            index += 1;
            Ok(ControlFlow::Continue(()))
        })
        .unwrap();
    assert_eq!(index as u64, SCALED_WIDE_FILES);

    // A cursor stored from one reading resumes at the same entry on the same
    // fixture opened again, and the same cursor gives the same page again.
    let first = fixture.read_dir_page(&root, None, limit(64)).unwrap();
    assert_eq!(first.entries.len(), 64);
    let kept = DirCursor::new(first.next.unwrap().as_bytes().to_vec());
    let reopened = SparseFixture::new(SCALED_WIDE_FILES);
    let resumed = reopened
        .read_dir_page(&root, Some(&kept), limit(64))
        .unwrap();
    assert_eq!(resumed.entries[0].node, 64);
    assert_eq!(
        resumed.entries,
        fixture
            .read_dir_page(&root, Some(&kept), limit(64))
            .unwrap()
            .entries
    );
    assert!(matches!(
        fixture.read_dir_page(&root, Some(&DirCursor::new(vec![1])), limit(64)),
        Err(WideError::Api(ApiError::InvalidCursor))
    ));

    // Paths through lookup resolve and fail exactly as the Vec listing says.
    for probe in [0, 63, 64, SCALED_WIDE_FILES - 1] {
        assert_eq!(fixture.lookup(&format!("/file-{probe:08}")).unwrap(), probe);
    }
    assert!(matches!(
        fixture.lookup("/file-00100000").unwrap_err(),
        WideError::Api(ApiError::NotFound(_))
    ));

    // An unreadable entry is the same error on both readings, and the paged
    // path still visits the entries of the pages before it.
    let mut broken = SparseFixture::new(SCALED_WIDE_FILES);
    broken.unreadable = Some(70);
    assert!(matches!(broken.read_dir(&root), Err(WideError::Unreadable)));
    let mut seen = 0u64;
    let failed = broken.visit_dir(&root, limit(32), &mut |_| {
        seen += 1;
        Ok(ControlFlow::Continue(()))
    });
    assert!(matches!(failed, Err(WideError::Unreadable)));
    assert_eq!(seen, 64);
}

#[cfg(feature = "cli")]
#[test]
fn a_terabyte_sparse_fixture_enumerates_in_a_fixed_memory_budget() {
    use crate::transfer_import::heap_peak;

    const BOUND: usize = 64 << 10;
    let measure = |files: u64| {
        let fixture = SparseFixture::new(files);
        let mut count = 0u64;
        let peak = heap_peak(|| {
            fixture
                .visit_dir(&ROOT, limit(64), &mut |entry| {
                    count += entry.node + 1;
                    Ok(ControlFlow::Continue(()))
                })
                .unwrap();
        });
        assert_eq!(count, files * (files + 1) / 2);
        peak
    };
    let narrow = measure(1_000);
    let wide = measure(SCALED_WIDE_FILES);
    assert_eq!(narrow, wide);
    assert!(wide < BOUND, "{wide} bytes held, bound {BOUND}");
    assert_eq!(SparseFixture::new(SCALED_WIDE_FILES).size_bytes(), TERABYTE);
}
