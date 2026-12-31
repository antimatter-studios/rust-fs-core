//! Folders a tree source lists in pages: nothing is lost or repeated, a failure
//! part way is never the end of the folder, and memory does not grow with it.
//! Children are of no exportable type, so no test writes file contents.
#![cfg(feature = "cli")]

use crate::transfer_import::heap_peak;
use fs_core::cli::transfer::{
    self, ExportRequest, LinkOptions, Output, Progress, ProgressOptions, TimeOptions, TreeCursor,
    TreeEntry, TreeKind, TreeMetadata, TreeOptions, TreePage, TreeReportOptions, TreeSource,
};
use fs_core::cli::{CliError, Json, Outcome};
use std::ffi::OsString;
use std::fs;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How a later reading of the folder differs, with as many children.
#[derive(Clone, Copy, Debug)]
enum Alter {
    Swap(u64, u64),
    Rename(u64),
    Kind(u64),
    Inode(u64),
}

/// One made-up folder of `files` children and, with `sub`, a folder "sub" of as
/// many more as its last child.
struct Wide {
    files: u64,
    paged: bool,
    sub: bool,
    /// The child that cannot be read, from the page read with this number on.
    unreadable: Option<(u64, u64)>,
    /// Pages read from this number on end the folder one child early.
    shrinks: Option<u64>,
    /// Pages hold one child too many.
    overrun: bool,
    /// After `lead + length` pages, the cursor goes back to page `lead`.
    cycle: Option<(u64, u64)>,
    /// An empty page names a next one.
    empty: bool,
    /// Children named as another, or with an unsafe name.
    renamed: Vec<(u64, &'static str)>,
    /// The process signals itself when this many children were asked about.
    #[cfg(unix)]
    cancels: Option<u64>,
    /// Pages read from this number on are altered.
    altered: Option<(u64, Alter)>,
    /// Children that are empty folders.
    folders: Vec<u64>,
    /// The process signals itself while it reads the page of this number.
    #[cfg(unix)]
    cancels_page: Option<u64>,
    /// The folder's modification time, and the copy's as an export left it.
    modified: Option<SystemTime>,
    copied_modified: Option<SystemTime>,
    page_reads: u64,
    listings: u64,
    /// Children asked about, each with how many pages were read by then.
    visited: Vec<(PathBuf, u64)>,
    /// Whether `visited` records every symbolic-link probe.
    record_visited: bool,
}
impl Wide {
    fn new(files: u64, paged: bool) -> Self {
        Self {
            files,
            paged,
            sub: false,
            unreadable: None,
            shrinks: None,
            overrun: false,
            cycle: None,
            empty: false,
            renamed: Vec::new(),
            #[cfg(unix)]
            cancels: None,
            altered: None,
            folders: Vec::new(),
            #[cfg(unix)]
            cancels_page: None,
            modified: None,
            copied_modified: None,
            page_reads: 0,
            listings: 0,
            visited: Vec::new(),
            record_visited: true,
        }
    }
    fn metadata_of(kind: TreeKind, inode: u64) -> TreeMetadata {
        TreeMetadata {
            kind,
            size: 0,
            inode,
            accessed: None,
            modified: None,
        }
    }
    fn count(&self, path: &Path) -> u64 {
        if path.to_string_lossy().starts_with("child-") {
            return 0;
        }
        self.files + u64::from(self.sub && path.as_os_str().is_empty())
    }
    fn entries(&self, from: u64, to: u64) -> Result<Vec<TreeEntry>, CliError> {
        (from..to)
            .map(|n| {
                if self
                    .unreadable
                    .is_some_and(|(child, since)| n == child && self.page_reads >= since)
                {
                    return Err(CliError::failed("unreadable folder block"));
                }
                if n == self.files {
                    return Ok(TreeEntry {
                        name: "sub".into(),
                        metadata: Self::metadata_of(TreeKind::Directory, 1),
                    });
                }
                let alter = self
                    .altered
                    .filter(|(since, _)| self.page_reads >= *since)
                    .map(|(_, alter)| alter);
                let n = match alter {
                    Some(Alter::Swap(a, b)) if n == a => b,
                    Some(Alter::Swap(a, b)) if n == b => a,
                    _ => n,
                };
                if matches!(alter, Some(Alter::Rename(child)) if child == n) {
                    return Ok(TreeEntry {
                        name: "child-renamed".into(),
                        metadata: Self::metadata_of(TreeKind::Other, n + 10),
                    });
                }
                let folder = self.folders.contains(&n)
                    || matches!(alter, Some(Alter::Kind(child)) if child == n);
                let inode = match alter {
                    Some(Alter::Inode(child)) if child == n => 1 << 40,
                    _ => n + 10,
                };
                let renamed = self.renamed.iter().find(|(child, _)| *child == n);
                Ok(TreeEntry {
                    name: match renamed {
                        Some((_, name)) => OsString::from(name),
                        None => format!("child-{n:08}").into(),
                    },
                    metadata: Self::metadata_of(
                        if folder {
                            TreeKind::Directory
                        } else {
                            TreeKind::Other
                        },
                        inode,
                    ),
                })
            })
            .collect()
    }
}
impl TreeSource for Wide {
    fn symbolic_link(&mut self, path: &Path) -> Result<Option<transfer::SymbolicLink>, CliError> {
        #[cfg(unix)]
        if self.cancels == Some(self.visited.len() as u64) {
            // Handled on this thread before it returns.
            signal_hook::low_level::raise(signal_hook::consts::SIGTERM).unwrap();
        }
        if self.record_visited {
            self.visited.push((path.into(), self.page_reads));
        }
        Ok(None)
    }
    fn metadata(&mut self, path: &Path) -> Result<TreeMetadata, CliError> {
        assert!(path.as_os_str().is_empty());
        Ok(TreeMetadata {
            modified: self.modified,
            ..Self::metadata_of(TreeKind::Directory, 0)
        })
    }
    fn read_dir(&mut self, path: &Path) -> Result<Vec<TreeEntry>, CliError> {
        self.listings += 1;
        self.entries(0, self.count(path))
    }
    fn pages_directories(&self) -> bool {
        self.paged
    }
    fn read_dir_page(
        &mut self,
        path: &Path,
        after: Option<&TreeCursor>,
        limit: NonZeroUsize,
    ) -> Result<TreePage, CliError> {
        self.page_reads += 1;
        #[cfg(unix)]
        if self.cancels_page == Some(self.page_reads) {
            signal_hook::low_level::raise(signal_hook::consts::SIGTERM).unwrap();
        }
        assert!(self.page_reads < 10_000, "the pages never end");
        let count =
            self.count(path) - u64::from(self.shrinks.is_some_and(|n| self.page_reads >= n));
        let from = match after {
            None => 0,
            Some(cursor) => u64::from_be_bytes(cursor.as_bytes().try_into().unwrap()),
        };
        if self.empty && from > 0 {
            return Ok(TreePage {
                entries: Vec::new(),
                next: Some(TreeCursor::new((from + 1).to_be_bytes().to_vec())),
            });
        }
        let limit = limit.get() as u64;
        let to = (from + limit + u64::from(self.overrun)).min(count);
        let next = match self.cycle {
            Some((lead, length)) if to >= (lead + length) * limit => lead * limit,
            _ => to,
        };
        Ok(TreePage {
            entries: self.entries(from, to)?,
            next: (to < count).then(|| TreeCursor::new(next.to_be_bytes().to_vec())),
        })
    }
    fn read_file_at(&mut self, _: &Path, _: u64, _: &mut [u8]) -> Result<usize, CliError> {
        unreachable!("no child is a file")
    }
}

fn limit(entries: usize) -> NonZeroUsize {
    NonZeroUsize::new(entries).unwrap()
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("core-tree-pages-{}-{tag}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn export(source: &mut Wide, tag: &str, progress: bool) -> Outcome {
    let dir = scratch(tag);
    let request = ExportRequest {
        path: OsString::new(),
        output: Output::File(dir.join("dest")),
        replace: false,
    };
    let options = TreeOptions {
        recursive: true,
        ..TreeOptions::default()
    };
    let mut lines = Vec::new();
    let mut progress = Progress::new(&mut lines, false, ProgressOptions { progress });
    let outcome = transfer::export_tree_with_progress(
        &request,
        source,
        options,
        LinkOptions::default(),
        TimeOptions {
            preserve_times: true,
        },
        &mut progress,
    )
    .unwrap();
    source.copied_modified = fs::metadata(dir.join("dest")).unwrap().modified().ok();
    fs::remove_dir_all(dir).unwrap();
    outcome
}

fn items(outcome: &Outcome) -> &[Json] {
    match outcome.report.as_ref().unwrap().get("items").unwrap() {
        Json::Arr(items) => items,
        _ => panic!("items"),
    }
}

fn text<'a>(item: &'a Json, key: &str) -> &'a str {
    match item.get(key) {
        Some(Json::Str(text)) => text,
        other => panic!("{key}: {other:?}"),
    }
}

fn count(outcome: &Outcome, key: &str) -> u64 {
    match outcome.report.as_ref().unwrap().get(key).unwrap() {
        Json::UInt(n) => *n,
        _ => panic!("{key}"),
    }
}

fn names(source: &mut Wide, page: usize) -> Result<Vec<OsString>, CliError> {
    let mut seen = Vec::new();
    source.visit_dir(Path::new(""), limit(page), &mut |entry| {
        seen.push(entry.name);
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(seen)
}

#[test]
fn visiting_sees_each_child_once_at_any_page_size_and_stops_when_asked() {
    let whole = names(&mut Wide::new(100, false), 1).unwrap();
    assert_eq!(whole.len(), 100);
    for page in [1, 2, 7, 99, 100, 101] {
        let mut source = Wide::new(100, true);
        assert_eq!(names(&mut source, page).unwrap(), whole, "page {page}");
        assert_eq!(source.listings, 0);
    }
    let mut source = Wide::new(0, true);
    assert!(names(&mut source, 8).unwrap().is_empty());
    let mut source = Wide::new(1000, true);
    let mut seen = 0;
    source
        .visit_dir(Path::new(""), limit(64), &mut |_| {
            seen += 1;
            Ok(if seen == 65 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })
        .unwrap();
    assert_eq!((seen, source.page_reads), (65, 2));
}

#[test]
fn a_source_that_does_not_page_says_so_and_is_listed_once() {
    struct Old(Wide);
    impl TreeSource for Old {
        fn metadata(&mut self, path: &Path) -> Result<TreeMetadata, CliError> {
            self.0.metadata(path)
        }
        fn read_dir(&mut self, path: &Path) -> Result<Vec<TreeEntry>, CliError> {
            self.0.read_dir(path)
        }
        fn read_file_at(&mut self, p: &Path, o: u64, b: &mut [u8]) -> Result<usize, CliError> {
            self.0.read_file_at(p, o, b)
        }
    }
    let mut old = Old(Wide::new(10, true));
    let source: &mut dyn TreeSource = &mut old;
    assert!(!source.pages_directories());
    let refused = source.read_dir_page(Path::new(""), None, limit(1));
    assert!(refused.unwrap_err().message.contains("not supported"));
    let mut seen = 0;
    source
        .visit_dir(Path::new(""), limit(1), &mut |_| {
            seen += 1;
            Ok(ControlFlow::Continue(()))
        })
        .unwrap();
    assert_eq!((seen, old.0.listings), (10, 1));
}

#[test]
fn bad_pages_are_errors_never_the_end_of_the_folder() {
    let refused = |source: &mut Wide, why: &str| {
        let error = names(source, 8).unwrap_err().message;
        assert!(error.contains(why), "{error}");
    };
    let mut source = Wide::new(100, true);
    source.unreadable = Some((70, 0));
    refused(&mut source, "unreadable folder block");
    let mut source = Wide::new(100, true);
    source.overrun = true;
    refused(&mut source, "over its limit");
    let mut source = Wide::new(100, true);
    source.empty = true;
    refused(&mut source, "empty with a next page");
    for lead in [0, 1, 5] {
        for length in [1, 2, 3, 7, 64, 100] {
            let mut source = Wide::new(100_000, true);
            source.cycle = Some((lead, length));
            refused(&mut source, "cursors repeat");
            assert!(source.page_reads <= 5 * (lead + length) + 5);
        }
    }
}

/// The paged report is the unpaged one, whole: order, collisions, unsafe names
/// and what is in a folder below the last page.
#[test]
fn an_export_reports_the_same_however_the_folder_is_listed() {
    for files in [0, 1, 255, 256, 257, 600] {
        for progress in [false, true] {
            let run = |paged: bool| {
                let mut source = Wide::new(files, paged);
                source.sub = true;
                // On another page than the name it repeats; and unsafe
                // names.
                source.renamed = vec![(300, "child-00000002"), (301, ".."), (520, "a/b")];
                let outcome = export(&mut source, &format!("same-{files}-{progress}"), progress);
                (outcome, source)
            };
            let (whole, _) = run(false);
            let (paged, source) = run(true);
            assert_eq!(paged.code, whole.code);
            assert_eq!(
                paged.report.unwrap().to_compact(),
                whole.report.unwrap().to_compact(),
                "{files} files, progress {progress}"
            );
            assert_eq!(source.listings, 0, "a whole folder was asked for");
        }
    }
}

#[test]
fn an_export_copies_the_first_pages_before_it_lists_the_last_ones() {
    let mut source = Wide::new(700, true);
    export(&mut source, "interleaved", false);
    // Three pages to check the names, and three again to copy.
    assert_eq!(source.page_reads, 6);
    assert_eq!(source.visited.len(), 700);
    for (n, (path, pages)) in source.visited.iter().enumerate() {
        assert_eq!(path, Path::new(&format!("child-{n:08}")));
        assert_eq!(*pages, 4 + n as u64 / 256, "child {n}");
    }
}

#[test]
fn a_folder_of_one_page_is_read_once_even_with_progress() {
    let mut source = Wide::new(256, true);
    export(&mut source, "one-page", true);
    assert_eq!((source.page_reads, source.listings), (1, 0));
}

#[test]
fn a_folder_that_cannot_be_listed_to_its_end_fails_and_copies_no_child() {
    for progress in [false, true] {
        let mut source = Wide::new(700, true);
        source.unreadable = Some((600, 0));
        let outcome = export(&mut source, "unlistable", progress);
        assert_ne!(outcome.code, 0);
        assert!(source.visited.is_empty());
        assert_eq!(items(&outcome).len(), 1);
        assert_eq!(text(&items(&outcome)[0], "status"), "failed");
        assert_eq!(
            text(&items(&outcome)[0], "reason"),
            "unreadable folder block"
        );
    }
}

/// Makes a source misbehave.
type Break = fn(&mut Wide);

#[test]
fn a_folder_that_fails_or_changes_while_it_is_copied_is_reported_as_failed() {
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    // The names are checked in pages 1 to 3, and the children copied from 4 on.
    // The last folder ends with its second page, which is as it was but for that.
    let failing: [(u64, usize, &str, Break); 4] = [
        (700, 512, "unreadable folder block", |s| {
            s.unreadable = Some((600, 6))
        }),
        (700, 512, "listing changed", |s| s.shrinks = Some(6)),
        (700, 512, "listing changed", |s| s.shrinks = Some(4)),
        (513, 256, "listing changed", |s| s.shrinks = Some(4)),
    ];
    for (n, (files, copied, why, break_it)) in failing.into_iter().enumerate() {
        let mut source = Wide::new(files, true);
        source.modified = Some(modified);
        break_it(&mut source);
        let outcome = export(&mut source, &format!("changes-{n}"), false);
        assert_ne!(outcome.code, 0);
        assert_eq!(count(&outcome, "failed"), 1, "case {n}");
        assert_eq!(count(&outcome, "completed"), 0);
        // The pages before the bad one, each child once.
        assert_eq!(source.visited.len(), copied);
        assert_eq!(items(&outcome).len(), copied + 1);
        let folder = &items(&outcome)[0];
        assert_eq!(text(folder, "status"), "failed");
        assert!(
            text(folder, "reason").contains(why),
            "{}",
            folder.to_compact()
        );
        assert_ne!(source.copied_modified, Some(modified), "its times are set");
    }
    // A folder copied to its end does get its times.
    let mut source = Wide::new(257, true);
    source.modified = Some(modified);
    let outcome = export(&mut source, "changes-not", false);
    assert_eq!(count(&outcome, "completed"), 1);
    assert_eq!(source.copied_modified, Some(modified));
}

/// The refused name is not copied in the place of the one that moved into its
/// position: nothing of a page that differs is.
#[test]
fn a_refused_name_stays_refused_when_the_folder_changes() {
    let mut source = Wide::new(700, true);
    source.folders = vec![2, 300];
    source.renamed = vec![(300, "child-00000002")];
    // Pages 1 to 3 check the names, 4 copies, 5 is the folder in it.
    source.altered = Some((5, Alter::Swap(299, 300)));
    let outcome = export(&mut source, "refused-moves", false);
    assert_eq!(count(&outcome, "refused"), 1);
    assert_eq!(count(&outcome, "merged_directories"), 0);
    assert_eq!(count(&outcome, "failed"), 1);
    assert_eq!(source.visited.len(), 255, "a child of the changed page");
    assert_eq!(source.page_reads, 6);
    let folder = items(&outcome)
        .iter()
        .find(|item| item.get("path").is_some_and(|p| *p == Json::from("")))
        .unwrap();
    assert_eq!(text(folder, "status"), "failed");
    assert!(text(folder, "reason").contains("listing changed"));
}

#[test]
fn a_page_that_differs_with_as_many_children_is_not_copied() {
    for (copied, child) in [(0, 10), (256, 300), (512, 512)] {
        for alter in [
            Alter::Swap(child, child + 1),
            Alter::Rename(child),
            Alter::Kind(child),
            Alter::Inode(child),
        ] {
            if matches!(alter, Alter::Swap(_, 513)) {
                continue; // the last page has one child
            }
            let mut source = Wide::new(513, true);
            source.altered = Some((4, alter));
            let outcome = export(&mut source, &format!("differs-{alter:?}"), false);
            assert_eq!(count(&outcome, "failed"), 1, "{alter:?}");
            assert_eq!(count(&outcome, "completed"), 0, "{alter:?}");
            assert_eq!(source.visited.len(), copied, "{alter:?}");
            assert!(text(&items(&outcome)[0], "reason").contains("listing changed"));
        }
    }
}

/// Heap on this thread, which is anonymous memory: the same for a thousand
/// children and a hundred thousand.
#[test]
fn a_wide_folder_is_visited_in_a_fixed_amount_of_memory() {
    const BOUND: usize = 64 << 10;
    let visit = |files: u64, paged: bool| {
        let mut source = Wide::new(files, paged);
        let mut seen = 0;
        let peak = heap_peak(|| {
            source
                .visit_dir(Path::new(""), limit(64), &mut |_| {
                    seen += 1;
                    Ok(ControlFlow::Continue(()))
                })
                .unwrap();
        });
        assert_eq!(seen, files);
        peak
    };
    let narrow = visit(1_000, true);
    let wide = visit(100_000, true);
    assert_eq!(narrow, wide);
    assert!(wide < BOUND, "{wide} bytes held, bound {BOUND}");
    // The measurement sees a listing that is not bounded.
    let whole = visit(10_000, false);
    assert!(whole > BOUND, "{whole} bytes held");
}

/// Counting a tree for progress, then failing to list it: only the folder's own
/// item is reported, so what is measured is the count.
#[test]
fn progress_counts_a_wide_folder_in_a_fixed_amount_of_memory() {
    const BOUND: usize = 512 << 10;
    let run = |files: u64| {
        let mut source = Wide::new(files, true);
        // After the count, the first page of the export itself fails.
        source.unreadable = Some((0, files.div_ceil(256) + 1));
        held(&mut source, &format!("count-{files}"), true)
    };
    let (narrow, wide) = (run(1_000), run(100_000));
    assert!(wide < BOUND, "{wide} bytes held, bound {BOUND}");
    assert!(wide < narrow + (4 << 10), "{narrow} then {wide} bytes held");
}

/// The last page of the first reading fails, so every name before it was
/// checked and only the folder's own item is reported. Each name is a marker
/// file for as long as the check takes, hence so few.
#[test]
fn an_export_checks_names_in_a_fixed_amount_of_memory() {
    const BOUND: usize = 256 << 10;
    let run = |files: u64| {
        let mut source = Wide::new(files, true);
        source.unreadable = Some((files - 1, 0));
        held(&mut source, &format!("names-{files}"), false)
    };
    let (narrow, wide) = (run(512), run(1_536));
    assert!(wide < BOUND, "{wide} bytes held, bound {BOUND}");
    assert!(wide < narrow + (4 << 10), "{narrow} then {wide} bytes held");
}

/// The most heap an export that reports only its folder held.
fn held(source: &mut Wide, tag: &str, progress: bool) -> usize {
    let mut reported = 0;
    let peak = heap_peak(|| reported = items(&export(source, tag, progress)).len());
    assert_eq!(reported, 1);
    let pages = source.files.div_ceil(256);
    assert_eq!(source.page_reads, pages + u64::from(progress));
    peak
}

#[cfg(unix)]
const CHILD: &str = "TREE_PAGES_CANCEL_CHILD";

/// Runs the calling test again in its own process, because a signal would
/// cancel the other tests' exports too.
#[cfg(unix)]
fn in_its_own_process() {
    let name = std::thread::current().name().unwrap().to_owned();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
}

#[cfg(unix)]
fn pending(outcome: &Outcome) -> &[Json] {
    match outcome.report.as_ref().unwrap().get("pending").unwrap() {
        Json::Arr(pending) => pending,
        _ => panic!("pending"),
    }
}

/// A cancelled export names the folder whose children it did not all list, and
/// the children it did.
#[cfg(unix)]
#[test]
fn a_cancelled_export_names_the_folder_it_had_not_listed_to_its_end() {
    if std::env::var_os(CHILD).is_none() {
        return in_its_own_process();
    }
    let mut source = Wide::new(700, true);
    source.cancels = Some(9);
    let outcome = export(&mut source, "cancelled", false);
    assert_eq!(source.visited.len(), 10);
    assert_eq!(outcome.code, 143);
    let pending = pending(&outcome);
    // Child 10 was in flight, 11 to 255 were listed, the rest were not.
    assert_eq!(pending.len(), 246);
    let (rest, listed) = pending.split_last().unwrap();
    assert_eq!(text(rest, "path"), "");
    assert!(matches!(rest.get("remaining"), Some(Json::Bool(true))));
    assert!(listed.iter().all(|item| item.get("remaining").is_none()));
    assert_eq!(text(&listed[244], "path"), "child-00000255");
}

#[cfg(unix)]
#[test]
fn an_export_cancelled_while_it_checks_names_reads_no_further_page() {
    if std::env::var_os(CHILD).is_none() {
        return in_its_own_process();
    }
    let mut source = Wide::new(700, true);
    source.cancels_page = Some(2);
    let outcome = export(&mut source, "cancelled-checking", false);
    assert_eq!(source.page_reads, 2);
    assert!(source.visited.is_empty());
    assert_eq!(outcome.code, 143);
    let in_flight = outcome.report.as_ref().unwrap().get("in_flight").unwrap();
    assert_eq!(text(in_flight, "path"), "");
    assert_eq!(text(in_flight, "status"), "cancelled");
    assert!(pending(&outcome).is_empty());
}

#[cfg(unix)]
#[test]
fn an_export_cancelled_between_pages_reads_no_further_one() {
    if std::env::var_os(CHILD).is_none() {
        return in_its_own_process();
    }
    let mut source = Wide::new(700, true);
    // The last child of the first page copied.
    source.cancels = Some(255);
    let outcome = export(&mut source, "cancelled-between", false);
    assert_eq!(source.page_reads, 4);
    assert_eq!(source.visited.len(), 256);
    assert_eq!(outcome.code, 143);
    let report = outcome.report.as_ref().unwrap();
    assert!(matches!(report.get("cancelled"), Some(Json::Bool(true))));
    assert!(matches!(report.get("in_flight"), Some(Json::Null)));
    let pending = pending(&outcome);
    assert_eq!(pending.len(), 1);
    assert_eq!(text(&pending[0], "path"), "");
    assert!(matches!(
        pending[0].get("remaining"),
        Some(Json::Bool(true))
    ));
}

/// An on-disk JSON Lines item report matches the in-memory items, and a wide
/// export that reports every item to disk holds a fixed amount of heap.
#[test]
fn a_wide_export_streams_items_to_disk_in_a_fixed_amount_of_memory() {
    // Small equivalence: streamed lines parse to exactly the in-memory items,
    // in the same order and with the same fields.
    let dir = scratch("items-equivalent");
    let items_path = dir.join("items.jsonl");
    let mut source = Wide::new(8, true);
    source.folders.push(3);
    let request = ExportRequest {
        path: OsString::new(),
        output: Output::File(dir.join("dest")),
        replace: false,
    };
    let options = TreeOptions {
        recursive: true,
        ..TreeOptions::default()
    };
    let mut lines = Vec::new();
    let mut progress = Progress::new(&mut lines, false, ProgressOptions { progress: false });
    let streamed = transfer::export_tree_with_items_report(
        &request,
        &mut source,
        options,
        LinkOptions::default(),
        TimeOptions {
            preserve_times: true,
        },
        TreeReportOptions {
            items_file: Some(items_path.clone()),
        },
        &mut progress,
    )
    .unwrap();
    assert!(streamed.report.as_ref().unwrap().get("items").is_none());
    assert_eq!(count(&streamed, "items_count"), 9);
    let streamed_items: Vec<String> = fs::read_to_string(&items_path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        count(&streamed, "completed")
            + count(&streamed, "refused")
            + count(&streamed, "skipped")
            + count(&streamed, "failed"),
        9
    );
    fs::remove_dir_all(&dir).unwrap();
    let memory = {
        let mut source = Wide::new(8, true);
        source.folders.push(3);
        let dir = scratch("items-equivalent");
        let request = ExportRequest {
            path: OsString::new(),
            output: Output::File(dir.join("dest")),
            replace: false,
        };
        let mut lines = Vec::new();
        let mut progress = Progress::new(&mut lines, false, ProgressOptions { progress: false });
        let outcome = transfer::export_tree_with_progress(
            &request,
            &mut source,
            options,
            LinkOptions::default(),
            TimeOptions {
                preserve_times: true,
            },
            &mut progress,
        )
        .unwrap();
        let items: Vec<String> = items(&outcome).iter().map(Json::to_compact).collect();
        fs::remove_dir_all(&dir).unwrap();
        items
    };
    assert_eq!(streamed_items, memory);

    const BOUND: usize = 256 << 10;
    let run = |files: u64| {
        let mut source = Wide::new(files, true);
        source.record_visited = false;
        let dir = scratch(&format!("items-wide-{files}"));
        let items_path = dir.join("items.jsonl");
        let request = ExportRequest {
            path: OsString::new(),
            output: Output::File(dir.join("dest")),
            replace: false,
        };
        let mut lines = Vec::new();
        let mut progress = Progress::new(&mut lines, false, ProgressOptions { progress: false });
        let peak = heap_peak(|| {
            let outcome = transfer::export_tree_with_items_report(
                &request,
                &mut source,
                options,
                LinkOptions::default(),
                TimeOptions {
                    preserve_times: true,
                },
                TreeReportOptions {
                    items_file: Some(items_path.clone()),
                },
                &mut progress,
            )
            .unwrap();
            assert!(outcome.report.as_ref().unwrap().get("items").is_none());
            assert_eq!(count(&outcome, "items_count"), files + 1);
        });
        let count_lines = fs::read_to_string(&items_path).unwrap().lines().count();
        assert_eq!(count_lines as u64, files + 1);
        fs::remove_dir_all(&dir).unwrap();
        peak
    };
    let narrow = run(1_000);
    let wide = run(100_000);
    assert!(wide < BOUND, "wide export held {wide} bytes, bound {BOUND}");
    // The paged listing keeps 16 bytes per 256 entries while it checks a
    // directory before copying it; every per-item report record is on disk.
    assert!(
        wide < narrow + (16 << 10),
        "narrow export held {narrow} bytes, wide held {wide}"
    );
}
