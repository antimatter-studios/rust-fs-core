//! Import publication is transactional; the standard SHA-256 vector grades bytes.
#![cfg(feature = "cli")]

use fs_core::cli::clap::Command;
use fs_core::cli::transfer::{
    self, FileSink, ImportRequest, Input, SpoolLimits, StagedSource, CHUNK,
};
use fs_core::cli::CliError;
use sha2::{Digest, Sha256};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

struct Counted;
thread_local! {
    static HEAP: Cell<(bool, usize, usize)> = const { Cell::new((false, 0, 0)) };
}
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = System.alloc(layout);
        if !p.is_null() {
            let _ = HEAP.try_with(|h| {
                let (on, live, peak) = h.get();
                if on {
                    h.set((on, live + layout.size(), peak.max(live + layout.size())));
                }
            });
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        let _ = HEAP.try_with(|h| {
            let (on, live, peak) = h.get();
            if on {
                h.set((on, live.saturating_sub(layout.size()), peak));
            }
        });
        System.dealloc(p, layout);
    }
}
#[global_allocator]
static ALLOCATOR: Counted = Counted;

/// The most bytes `work` held at once on this thread.
pub(crate) fn heap_peak(work: impl FnOnce()) -> usize {
    HEAP.with(|h| h.set((true, 0, 0)));
    work();
    let (_, _, peak) = HEAP.with(|h| h.replace((false, 0, 0)));
    peak
}

#[derive(Default)]
struct Sink {
    old: Option<Vec<u8>>,
    staged: Option<Vec<u8>>,
    atomic: bool,
    fail: &'static str,
    written: u64,
    persisted: bool,
    discard: bool,
    read_back: usize,
    corrupt_read: bool,
    after_write: Option<Box<dyn FnOnce()>>,
    during_persist: Option<Box<dyn FnOnce()>>,
    free: Option<u64>,
    asked: Option<u64>,
}
// The test sink's estimate of the metadata a staged file adds to its data.
const METADATA: u64 = 4096;
impl FileSink for Sink {
    fn supports_atomic_replace(&self) -> bool {
        self.atomic
    }
    fn space(&mut self, len: u64) -> Result<Option<transfer::Space>, CliError> {
        assert!(self.staged.is_some(), "space was asked before staging");
        self.asked = Some(len);
        Ok(self.free.map(|free| transfer::Space {
            free,
            needed: len + METADATA,
        }))
    }
    fn stage(&mut self, _: &Path, replace: bool) -> Result<(), CliError> {
        if !replace && self.old.is_some() {
            return Err(CliError::failed("exists"));
        }
        self.staged = Some(Vec::new());
        Ok(())
    }
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<(), CliError> {
        assert_eq!(offset, self.written);
        assert!(bytes.len() <= CHUNK);
        if self.fail == "write" && offset >= (2 * CHUNK) as u64 {
            return Err(CliError::failed(
                io::Error::from(io::ErrorKind::StorageFull).to_string(),
            ));
        }
        if !self.discard {
            self.staged.as_mut().unwrap().extend_from_slice(bytes);
        }
        self.written += bytes.len() as u64;
        if let Some(hook) = self.after_write.take() {
            hook();
        }
        Ok(())
    }
    fn persist(&mut self) -> Result<(), CliError> {
        // kill(1) exiting only proves SIGTERM was posted to the process: the
        // kernel may hand it to another thread, whose handler can still be
        // pending when persist returns (#349). raise(3) returns only after the
        // handler has run, so the signal is observed during persistence.
        if let Some(hook) = self.during_persist.take() {
            hook();
        }
        #[cfg(unix)]
        if self.fail == "signal" {
            signal_hook::low_level::raise(signal_hook::consts::SIGTERM).unwrap();
        }
        if self.fail == "persist" {
            return Err(CliError::failed("persist failed"));
        }
        self.persisted = true;
        Ok(())
    }
    fn read_at(&mut self, offset: u64, bytes: &mut [u8]) -> Result<usize, CliError> {
        assert!(self.persisted, "read-back preceded persistence");
        assert!(bytes.len() <= CHUNK);
        self.read_back += 1;
        let mut data = &self.staged.as_ref().unwrap()[offset as usize..];
        let n = data
            .read(bytes)
            .map_err(|e| CliError::failed(e.to_string()))?;
        if self.corrupt_read && offset == 0 && n > 0 {
            bytes[0] = b'x';
        }
        Ok(n)
    }
    fn publish(&mut self, _: bool) -> Result<bool, CliError> {
        assert!(self.persisted, "publication preceded persistence");
        if self.fail == "publish" {
            return Err(CliError::failed("name appeared"));
        }
        let replaced = self.old.is_some();
        self.old = self.staged.take();
        Ok(replaced)
    }
    fn abort(&mut self) -> Result<(), CliError> {
        self.staged = None;
        if self.fail == "abort" {
            return Err(CliError::failed("cleanup failed"));
        }
        Ok(())
    }
}
struct Producer {
    left: u64,
    fail: bool,
    reads: usize,
}
impl Read for Producer {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        assert!(buf.len() <= CHUNK);
        if self.fail && self.reads > 1 {
            return Err(io::Error::other("source failed"));
        }
        let n = buf.len().min(self.left as usize);
        buf[..n].fill(b'x');
        self.left -= n as u64;
        Ok(n)
    }
}
fn copy(
    source: &mut dyn Read,
    sink: Option<&mut dyn FileSink>,
    replace: bool,
) -> Result<transfer::Copied, CliError> {
    transfer::import_file(source, sink, Path::new("/target"), replace)
}
fn old_sink() -> Sink {
    Sink {
        old: Some(b"old".to_vec()),
        atomic: true,
        ..Sink::default()
    }
}
fn failed_copy(kind: &'static str) {
    let mut sink = old_sink();
    sink.fail = kind;
    let mut source = Producer {
        left: (4 * CHUNK) as u64,
        fail: kind == "source",
        reads: 0,
    };
    let error = copy(&mut source, Some(&mut sink), true).unwrap_err();
    assert_eq!(error.code, 1);
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
    assert!(sink.staged.is_none());
}
#[test]
fn a_missing_sink_refuses_before_reading_stdin() {
    let mut input = &b"unread"[..];
    assert_eq!(copy(&mut input, None, false).unwrap_err().code, 3);
    assert_eq!(input, b"unread");
}
#[test]
fn source_failure_aborts_without_changing_the_destination() {
    failed_copy("source");
}
#[test]
fn enospc_on_the_third_chunk_aborts_without_changing_the_destination() {
    failed_copy("write");
}
#[test]
fn persistence_failure_aborts_without_changing_the_destination() {
    failed_copy("persist");
}
#[test]
fn publication_failure_aborts_without_changing_the_destination() {
    failed_copy("publish");
}
#[test]
fn no_replace_refuses_an_existing_name_without_reading() {
    let mut input = &b"unread"[..];
    let mut sink = old_sink();
    assert_eq!(
        copy(&mut input, Some(&mut sink), false).unwrap_err().code,
        1
    );
    assert_eq!(input, b"unread");
    assert!(sink.staged.is_none());
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
}
#[test]
fn unsupported_atomic_replacement_refuses_before_reading() {
    let mut input = &b"unread"[..];
    let mut sink = Sink::default();
    assert_eq!(copy(&mut input, Some(&mut sink), true).unwrap_err().code, 3);
    assert_eq!(input, b"unread");
    assert!(sink.staged.is_none());
}
#[test]
fn created_and_replaced_files_report_the_standard_sha256_vector() {
    for mut sink in [Sink::default(), old_sink()] {
        let replaced = sink.old.is_some();
        let copied = copy(&mut &b"abc"[..], Some(&mut sink), replaced).unwrap();
        assert_eq!(copied.bytes, 3);
        assert_eq!(
            copied.sha256_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(copied.replaced, replaced);
        assert_eq!(sink.old.as_deref(), Some(b"abc".as_slice()));
        assert!(sink.staged.is_none());
    }
}
#[test]
fn an_empty_input_is_persisted_and_published() {
    let mut sink = Sink::default();
    let copied = copy(&mut io::empty(), Some(&mut sink), false).unwrap();
    assert_eq!(copied.bytes, 0);
    assert_eq!(
        copied.sha256_hex(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert!(sink.persisted);
    assert_eq!(sink.old, Some(Vec::new()));
}
#[test]
fn cleanup_failure_is_reported_with_the_original_failure() {
    let mut sink = Sink {
        fail: "abort",
        ..old_sink()
    };
    let mut source = Producer {
        left: (2 * CHUNK) as u64,
        fail: true,
        reads: 0,
    };
    let error = copy(&mut source, Some(&mut sink), true).unwrap_err();
    assert!(error.message.contains("source failed"));
    assert!(error.message.contains("cleanup failed"));
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
}
#[test]
fn importing_256_mib_holds_under_4_mib_of_heap() {
    let mut sink = Sink {
        discard: true,
        ..Sink::default()
    };
    let mut source = Producer {
        left: 256 << 20,
        fail: false,
        reads: 0,
    };
    HEAP.with(|h| h.set((true, 0, 0)));
    let result = copy(&mut source, Some(&mut sink), false);
    let peak = HEAP.with(|h| {
        let (_, _, peak) = h.replace((false, 0, 0));
        peak
    });
    assert_eq!(result.unwrap().bytes, 256 << 20);
    assert!(peak < 4 << 20, "peak heap growth was {peak}");
}
#[test]
fn import_arguments_accept_stdin_and_default_to_no_replace() {
    let matches = Command::new("import")
        .args(transfer::import_args())
        .try_get_matches_from(["import", "-", "/target"])
        .unwrap();
    let request = ImportRequest::from_matches(&matches).unwrap();
    assert_eq!(request.input, Input::Stdin);
    assert!(!request.replace);
    assert_eq!(request.path, Path::new("/target"));
    assert_eq!(transfer::import(&request, None).unwrap_err().code, 3);
}
#[test]
fn local_files_and_replace_produce_a_structured_report() {
    let local = std::env::temp_dir().join(format!("core-import-{}", std::process::id()));
    std::fs::write(&local, b"abc").unwrap();
    let mut sink = old_sink();
    let request = ImportRequest {
        input: Input::File(local.clone()),
        path: "/target".into(),
        replace: true,
    };
    let result = transfer::import(&request, Some(&mut sink));
    std::fs::remove_file(local).unwrap();
    let outcome = result.unwrap();
    let text = outcome.text.as_deref().unwrap();
    assert_eq!(text.contains("change time is unavailable"), !cfg!(unix));
    let report = outcome.report.unwrap().to_compact();
    assert!(report.contains("\"bytes\": 3"));
    assert!(report.contains("\"replaced\": true"));
    assert!(report.contains("\"created\": false"));
    assert_eq!(report.contains("change time is unavailable"), !cfg!(unix));
    assert_eq!(report.contains("\"limitations\": []"), cfg!(unix));
}

// A real host file is the identity oracle; the reader mutates it between chunks.
struct HookedLocal {
    file: std::fs::File,
    path: std::path::PathBuf,
    hook: Option<fn(&Path)>,
    reads: usize,
}
impl Read for HookedLocal {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.reads == 1 {
            if let Some(hook) = self.hook.take() {
                hook(&self.path);
            }
        }
        self.reads += 1;
        self.file.read(bytes)
    }
}
impl transfer::LocalSource for HookedLocal {
    fn file(&self) -> &std::fs::File {
        &self.file
    }
    fn local_path(&self) -> Option<&Path> {
        Some(&self.path)
    }
}
impl Drop for HookedLocal {
    fn drop(&mut self) {
        // The file may have been removed by the mutation under test.
        if self.path.exists() {
            std::fs::remove_file(&self.path).unwrap();
        }
    }
}
fn local_source(name: &str, hook: Option<fn(&Path)>) -> HookedLocal {
    let path = std::env::temp_dir().join(format!("core-import-{}-{name}", std::process::id()));
    std::fs::write(&path, vec![b'x'; 2 * CHUNK]).unwrap();
    HookedLocal {
        file: std::fs::File::open(&path).unwrap(),
        path,
        hook,
        reads: 0,
    }
}
// A replacement keeps the old file until publication, so the staged copy must
// fit in the free space the sink reports beside it.
#[test]
fn a_replacement_without_room_for_the_staged_copy_is_refused() {
    let mut source = local_source("no-space", None);
    let mut sink = old_sink();
    let needed = (2 * CHUNK) as u64 + METADATA;
    sink.free = Some(needed - 1);
    let error =
        transfer::import_local_file(&mut source, Some(&mut sink), Path::new("/target"), true)
            .unwrap_err();
    assert_eq!(error.code, 1);
    assert!(
        error.message.contains(&format!("needs {needed} bytes")),
        "{error:?}"
    );
    assert!(
        error
            .message
            .contains(&format!("{} bytes free", needed - 1)),
        "{error:?}"
    );
    assert_eq!(sink.asked, Some((2 * CHUNK) as u64));
    assert_eq!(sink.written, 0);
    assert_eq!(source.reads, 0);
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
    assert!(sink.staged.is_none());
}
#[test]
fn a_replacement_that_exactly_fits_is_published() {
    let mut source = local_source("exact-space", None);
    let mut sink = old_sink();
    sink.free = Some((2 * CHUNK) as u64 + METADATA);
    let copied =
        transfer::import_local_file(&mut source, Some(&mut sink), Path::new("/target"), true)
            .unwrap();
    assert_eq!(copied.bytes, (2 * CHUNK) as u64);
    assert!(copied.replaced);
    assert_eq!(sink.asked, Some((2 * CHUNK) as u64));
    assert_eq!(sink.old.as_ref().map(Vec::len), Some(2 * CHUNK));
}
// Stdin has no size to ask about up front, so the staged copy is checked at
// its new length before each chunk is written.
#[test]
fn a_stdin_replacement_that_outgrows_the_free_space_is_refused() {
    let mut source = Producer {
        left: (4 * CHUNK) as u64,
        fail: false,
        reads: 0,
    };
    let mut sink = old_sink();
    let free = (2 * CHUNK) as u64 + METADATA;
    sink.free = Some(free);
    let error = copy(&mut source, Some(&mut sink), true).unwrap_err();
    assert_eq!(error.code, 1);
    let needed = (3 * CHUNK) as u64 + METADATA;
    assert!(
        error.message.contains(&format!("needs {needed} bytes")),
        "{error:?}"
    );
    assert!(
        error.message.contains(&format!("{free} bytes free")),
        "{error:?}"
    );
    assert_eq!(sink.asked, Some((3 * CHUNK) as u64));
    assert_eq!(sink.written, (2 * CHUNK) as u64);
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
    assert!(sink.staged.is_none());
}
#[test]
fn a_stdin_replacement_that_fits_as_it_grows_is_published() {
    let mut source = Producer {
        left: (2 * CHUNK) as u64,
        fail: false,
        reads: 0,
    };
    let mut sink = old_sink();
    sink.free = Some((2 * CHUNK) as u64 + METADATA);
    let copied = copy(&mut source, Some(&mut sink), true).unwrap();
    assert_eq!(copied.bytes, (2 * CHUNK) as u64);
    assert!(copied.replaced);
    assert_eq!(sink.asked, Some((2 * CHUNK) as u64));
    assert_eq!(sink.old.as_ref().map(Vec::len), Some(2 * CHUNK));
}
fn changed_source(name: &str, hook: fn(&Path)) {
    let mut source = local_source(name, Some(hook));
    let mut sink = old_sink();
    let error =
        transfer::import_local_file(&mut source, Some(&mut sink), Path::new("/target"), true)
            .unwrap_err();
    assert_eq!(error.code, 1);
    assert!(
        error.message.contains("source changed during copy"),
        "{error:?}"
    );
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
    assert!(sink.staged.is_none());
}
#[test]
fn a_growing_local_source_is_not_published() {
    changed_source("growing", |path| {
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(b"new bytes")
            .unwrap();
    });
}
#[test]
fn a_shrinking_local_source_is_not_published() {
    changed_source("shrinking", |path| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(CHUNK as u64)
            .unwrap();
    });
}
#[test]
fn a_replaced_local_source_name_is_not_published() {
    changed_source("replaced", |path| {
        let previous = path.with_extension("previous");
        std::fs::rename(path, &previous).unwrap();
        std::fs::write(path, vec![b'x'; 2 * CHUNK]).unwrap();
        std::fs::remove_file(previous).unwrap();
    });
}
#[test]
fn a_removed_local_source_name_is_not_published() {
    changed_source("removed", |path| std::fs::remove_file(path).unwrap());
}
#[test]
fn an_unchanged_local_source_reports_the_digest_of_the_read_bytes() {
    let mut source = local_source("unchanged", None);
    let mut sink = Sink::default();
    let copied =
        transfer::import_local_file(&mut source, Some(&mut sink), Path::new("/target"), false)
            .unwrap();
    assert_eq!(copied.bytes, (2 * CHUNK) as u64);
    // Compare with an uninterrupted import of the bytes the host exposes.
    let mut host = std::fs::File::open(&source.path).unwrap();
    let expected = copy(&mut host, Some(&mut Sink::default()), false).unwrap();
    assert_eq!(copied.sha256, expected.sha256);
    crate::bounded::assert_holds(
        &source.path,
        sink.old.as_deref().expect("the sink holds the import"),
    );
}
#[test]
fn a_local_source_changed_during_persistence_is_not_published() {
    let mut source = local_source("persist-change", None);
    let path = source.path.clone();
    let mut sink = old_sink();
    sink.during_persist = Some(Box::new(move || {
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(b"changed during persistence")
            .unwrap();
    }));
    let error =
        transfer::import_local_file(&mut source, Some(&mut sink), Path::new("/target"), true)
            .unwrap_err();
    assert!(error.message.contains("source changed during copy"));
    assert!(sink.persisted);
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
    assert!(sink.staged.is_none());
}
#[test]
fn the_import_command_checks_the_local_source_before_publication() {
    let source = local_source("command-change", None);
    let path = source.path.clone();
    let mut sink = old_sink();
    sink.after_write = Some(Box::new(move || {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(CHUNK as u64)
            .unwrap();
    }));
    let request = ImportRequest {
        input: Input::File(source.path.clone()),
        path: "/target".into(),
        replace: true,
    };
    let error = transfer::import(&request, Some(&mut sink)).unwrap_err();
    assert!(error.message.contains("source changed during copy"));
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
    assert!(sink.staged.is_none());
}
#[test]
fn checked_local_import_refuses_unsupported_sinks_without_inspecting_input() {
    struct Unread;
    impl Read for Unread {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("unsupported sink consumed input")
        }
    }
    impl transfer::LocalSource for Unread {
        fn file(&self) -> &std::fs::File {
            panic!("unsupported sink inspected input")
        }
    }
    for sink in [None, Some(&mut Sink::default() as &mut dyn FileSink)] {
        let error =
            transfer::import_local_file(&mut Unread, sink, Path::new("/target"), true).unwrap_err();
        assert_eq!(error.code, 3);
    }
}
#[test]
fn an_empty_checked_local_source_is_persisted_and_published() {
    let mut source = local_source("empty-checked", None);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&source.path)
        .unwrap()
        .set_len(0)
        .unwrap();
    let mut sink = Sink::default();
    let copied =
        transfer::import_local_file(&mut source, Some(&mut sink), Path::new("/target"), false)
            .unwrap();
    assert_eq!(copied.bytes, 0);
    assert_eq!(
        copied.sha256_hex(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert!(sink.persisted);
    assert_eq!(sink.old, Some(Vec::new()));
}
#[cfg(unix)]
#[test]
fn a_same_size_rewrite_with_restored_mtime_is_not_published() {
    use std::os::unix::fs::{FileExt, MetadataExt};
    use std::time::{Duration, Instant};
    changed_source("restored-mtime", |path| {
        let before = std::fs::metadata(path).unwrap();
        let ctime = |metadata: &std::fs::Metadata| (metadata.ctime(), metadata.ctime_nsec());

        // Wait for a later ctime tick on the same filesystem without touching the source.
        let probe = local_source("restored-mtime-clock", None);
        let clock = std::fs::OpenOptions::new()
            .write(true)
            .open(&probe.path)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while ctime(&clock.metadata().unwrap()) <= ctime(&before) {
            assert!(
                Instant::now() < deadline,
                "the filesystem did not expose a later change time within 3 seconds"
            );
            clock.write_all_at(b"y", 0).unwrap();
            std::thread::yield_now();
        }

        std::fs::write(path, vec![b'y'; 2 * CHUNK]).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(before.modified().unwrap()))
            .unwrap();
        let after = std::fs::metadata(path).unwrap();
        assert_eq!(before.len(), after.len());
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
        assert_ne!(
            ctime(&before),
            ctime(&after),
            "the host must expose the rewrite through change time"
        );
    });
}

#[cfg(unix)]
#[test]
fn cancellation_during_persistence_aborts_before_publication() {
    if std::env::var_os("CORE_IMPORT_SIGNAL_CHILD").is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "transfer_import::cancellation_during_persistence_aborts_before_publication",
            ])
            .env("CORE_IMPORT_SIGNAL_CHILD", "1")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        return;
    }
    let mut sink = Sink {
        fail: "signal",
        ..old_sink()
    };
    let error = copy(&mut &b"abc"[..], Some(&mut sink), true).unwrap_err();
    assert_eq!(error.code, 143);
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
    assert!(sink.staged.is_none());
}

fn verified_import(sink: &mut Sink, verify: bool) -> Result<fs_core::cli::Outcome, CliError> {
    let local = std::env::temp_dir().join(format!(
        "core-import-verify-{}-{verify}-{}",
        std::process::id(),
        sink.corrupt_read
    ));
    std::fs::write(&local, b"abc").unwrap();
    let request = ImportRequest {
        input: Input::File(local.clone()),
        path: "/target".into(),
        replace: true,
    };
    let options = transfer::ImportOptions { verify };
    let result = transfer::import_with_options(&request, options, Some(sink));
    std::fs::remove_file(local).unwrap();
    result
}
#[test]
fn a_verified_import_reads_the_persisted_file_back_before_publication() {
    let mut sink = old_sink();
    let report = verified_import(&mut sink, true)
        .unwrap()
        .report
        .unwrap()
        .to_compact();
    assert!(sink.read_back > 0, "the staged file was not read back");
    assert!(report.contains("\"verified\": true"), "{report}");
    assert_eq!(sink.old.as_deref(), Some(b"abc".as_slice()));
    let mut unverified = old_sink();
    let report = verified_import(&mut unverified, false)
        .unwrap()
        .report
        .unwrap()
        .to_compact();
    assert_eq!(unverified.read_back, 0);
    assert!(report.contains("\"verified\": false"), "{report}");
}
#[test]
fn a_changed_byte_on_read_back_is_not_published() {
    // FIPS 180-2's published "abc" digest; the corrupted read-back is "xbc".
    const SENT: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    // Independently computed with `printf xbc | shasum -a 256`.
    const READ_BACK: &str = "11f995635483d63d73611c514dba734e51e45a04ab45b7f29cbb1ee03127748f";
    let mut sink = Sink {
        corrupt_read: true,
        ..old_sink()
    };
    let error = verified_import(&mut sink, true).unwrap_err();
    assert_eq!(error.code, 1);
    assert!(error.message.contains(SENT), "{}", error.message);
    assert!(error.message.contains(READ_BACK), "{}", error.message);
    assert!(sink.read_back > 0);
    assert_eq!(sink.old.as_deref(), Some(b"old".as_slice()));
    assert!(sink.staged.is_none());
}
#[test]
fn verify_is_an_opt_in_import_argument() {
    let parse = |args: &[&str]| {
        let matches = Command::new("import")
            .args(transfer::import_args_with_verify())
            .try_get_matches_from(args)
            .unwrap();
        transfer::ImportOptions::from_matches(&matches)
            .unwrap()
            .verify
    };
    assert!(!parse(&["import", "-", "/target"]));
    assert!(parse(&["import", "-", "/target", "--verify"]));
    let plain = Command::new("import")
        .args(transfer::import_args())
        .try_get_matches_from(["import", "-", "/target"])
        .unwrap();
    assert!(
        !transfer::ImportOptions::from_matches(&plain)
            .unwrap()
            .verify
    );
}

// --- #550: known-length staged streaming source and preflight -----------------

const STAGED_LEN: u64 = 64 << 20;

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("core-staged-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct ScratchGuard(PathBuf);
impl Drop for ScratchGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Bytes 0, 3*CHUNK+7 and len-1 are nonzero; every other byte is zero, so a
/// sparse spool and sparse fixture stay sparse while still checking offsets.
fn staged_byte(offset: u64, len: u64) -> u8 {
    if offset == 0 {
        0xA5
    } else if offset == 3 * CHUNK as u64 + 7 && offset < len {
        0x5A
    } else if offset + 1 == len && len > 0 {
        0x3C
    } else {
        0
    }
}

struct CountingPatternReader {
    len: u64,
    pos: u64,
    largest_read: usize,
    fail_at: Option<u64>,
}

impl CountingPatternReader {
    fn new(len: u64) -> Self {
        Self {
            len,
            pos: 0,
            largest_read: 0,
            fail_at: None,
        }
    }
    fn failing_at(len: u64, at: u64) -> Self {
        Self {
            fail_at: Some(at),
            ..Self::new(len)
        }
    }
}

impl Read for CountingPatternReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.largest_read = self.largest_read.max(buf.len());
        if let Some(at) = self.fail_at {
            if self.pos >= at {
                return Err(io::Error::other("source failed"));
            }
        }
        if self.pos >= self.len {
            return Ok(0);
        }
        let mut want = (self.len - self.pos).min(buf.len() as u64) as usize;
        if let Some(at) = self.fail_at {
            if self.pos < at && self.pos + want as u64 > at {
                want = (at - self.pos) as usize;
            }
        }
        for (i, byte) in buf[..want].iter_mut().enumerate() {
            *byte = staged_byte(self.pos + i as u64, self.len);
        }
        self.pos += want as u64;
        Ok(want)
    }
}

fn file_sha256(path: &Path) -> [u8; 32] {
    let mut file = File::open(path).unwrap();
    let mut buffer = [0u8; 64 * 1024];
    let mut digest = Sha256::new();
    loop {
        let n = file.read(&mut buffer).unwrap();
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    digest.finalize().into()
}

fn sparse_fixture(path: &Path, len: u64) {
    let mut file = File::create(path).unwrap();
    file.set_len(len).unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(b"old-image-header").unwrap();
    file.seek(SeekFrom::Start(3 * CHUNK as u64 + 7)).unwrap();
    file.write_all(b"OLD").unwrap();
    file.sync_all().unwrap();
}

struct FixtureSink {
    image: PathBuf,
    staging: PathBuf,
    capacity: u64,
    staged: Option<File>,
    written: u64,
    calls: Vec<&'static str>,
    fail_write_at: Option<u64>,
    fail_persist: bool,
}

impl FixtureSink {
    fn new(image: &Path, capacity: u64, tag: &str) -> Self {
        Self {
            image: image.to_path_buf(),
            staging: image.with_extension(format!("staging-{tag}")),
            capacity,
            staged: None,
            written: 0,
            calls: Vec::new(),
            fail_write_at: None,
            fail_persist: false,
        }
    }
}

impl FileSink for FixtureSink {
    fn supports_atomic_replace(&self) -> bool {
        true
    }
    fn preflight(&mut self, _path: &Path, len: u64, _replace: bool) -> Result<(), CliError> {
        self.calls.push("preflight");
        if len > self.capacity {
            return Err(CliError::failed(format!(
                "file needs {len} bytes, only {} fit",
                self.capacity
            )));
        }
        Ok(())
    }
    fn stage(&mut self, _path: &Path, _replace: bool) -> Result<(), CliError> {
        self.calls.push("stage");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&self.staging)
            .unwrap();
        self.staged = Some(file);
        self.written = 0;
        Ok(())
    }
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<(), CliError> {
        self.calls.push("write_at");
        assert_eq!(offset, self.written);
        assert!(bytes.len() <= CHUNK);
        if self.fail_write_at == Some(offset) {
            return Err(CliError::failed("device write failed"));
        }
        if bytes.iter().any(|byte| *byte != 0) {
            let file = self.staged.as_mut().unwrap();
            file.seek(SeekFrom::Start(offset)).unwrap();
            file.write_all(bytes).unwrap();
        }
        self.written += bytes.len() as u64;
        Ok(())
    }
    fn persist(&mut self) -> Result<(), CliError> {
        self.calls.push("persist");
        if self.fail_persist {
            return Err(CliError::failed("device flush failed"));
        }
        let file = self.staged.as_mut().unwrap();
        file.set_len(self.written).unwrap();
        file.sync_all().unwrap();
        Ok(())
    }
    fn read_at(&mut self, _offset: u64, _bytes: &mut [u8]) -> Result<usize, CliError> {
        unreachable!()
    }
    fn publish(&mut self, replace: bool) -> Result<bool, CliError> {
        self.calls.push("publish");
        if !replace && self.image.exists() {
            return Err(CliError::failed("exists"));
        }
        self.staged.take();
        #[cfg(windows)]
        if self.image.exists() {
            fs::remove_file(&self.image).unwrap();
        }
        fs::rename(&self.staging, &self.image).unwrap();
        Ok(replace && self.image.exists())
    }
    fn abort(&mut self) -> Result<(), CliError> {
        self.calls.push("abort");
        self.staged.take();
        match fs::remove_file(&self.staging) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(CliError::failed(error.to_string())),
        }
    }
}

#[test]
fn staged_source_spools_a_large_counting_reader_in_bounded_memory() {
    let dir = scratch_dir("spool-memory");
    let _guard = ScratchGuard(dir.clone());
    let mut reader = CountingPatternReader::new(STAGED_LEN);
    let mut source = None;
    let peak = heap_peak(|| {
        source = Some(
            StagedSource::spool(
                &mut reader,
                SpoolLimits {
                    max_len: Some(STAGED_LEN),
                    dir: Some(dir.clone()),
                },
            )
            .unwrap(),
        );
    });
    let mut source = source.unwrap();
    assert_eq!(source.len(), STAGED_LEN);
    assert!(!source.is_empty());
    assert!(
        reader.largest_read <= CHUNK,
        "{} > {CHUNK}",
        reader.largest_read
    );
    assert!(peak < 4 << 20, "spooling peak heap was {peak}");
    // The spool is unlinked while it is in use.
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    let mut out = vec![0u8; 64 * 1024];
    let mut offset = 0u64;
    {
        let mut read = source.reader().unwrap();
        loop {
            let n = read.read(&mut out).unwrap();
            if n == 0 {
                break;
            }
            for (i, byte) in out[..n].iter().enumerate() {
                let at = offset + i as u64;
                if *byte != staged_byte(at, STAGED_LEN) {
                    panic!(
                        "spool byte at {at} was {byte:#x}, expected {:#x}",
                        staged_byte(at, STAGED_LEN)
                    );
                }
            }
            offset += n as u64;
        }
    }
    assert_eq!(offset, STAGED_LEN);
    drop(source);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn oversized_input_leaves_sparse_fixture_byte_identical() {
    let dir = scratch_dir("oversized");
    let _guard = ScratchGuard(dir.clone());
    let image = dir.join("image");
    let fixture_len = 4 * CHUNK as u64;
    sparse_fixture(&image, fixture_len);
    let before = file_sha256(&image);

    // Spool limit refuses before any image is opened, leaving no spool name.
    let mut reader = CountingPatternReader::new(3 * CHUNK as u64);
    let error = StagedSource::spool(
        &mut reader,
        SpoolLimits {
            max_len: Some(2 * CHUNK as u64),
            dir: Some(dir.clone()),
        },
    )
    .err()
    .unwrap();
    assert!(error.message.contains("over the"), "{}", error.message);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(file_sha256(&image), before);

    // A sink preflight refuses an oversized known length before stage/write.
    let big = dir.join("big-sparse-source");
    File::create(&big)
        .unwrap()
        .set_len(fixture_len + 1)
        .unwrap();
    let mut source = StagedSource::from_path(&big).unwrap();
    let mut sink = FixtureSink::new(&image, fixture_len, "oversized");
    let known_len = source.len();
    let mut input = source.reader().unwrap();
    let error = transfer::import_stream_known(
        &mut input,
        Some(&mut sink),
        Path::new("/big"),
        true,
        known_len,
    )
    .unwrap_err();
    assert_eq!(error.code, 1);
    assert!(error.message.contains("only"), "{}", error.message);
    assert_eq!(sink.calls, ["preflight", "abort"]);
    assert!(!sink.calls.contains(&"stage"));
    assert_eq!(file_sha256(&image), before);
}

#[test]
fn read_failure_leaves_sparse_fixture_byte_identical() {
    let dir = scratch_dir("read-failure");
    let _guard = ScratchGuard(dir.clone());
    let image = dir.join("image");
    let fixture_len = 4 * CHUNK as u64;
    sparse_fixture(&image, fixture_len);
    let before = file_sha256(&image);

    // Failure while spooling is reported before the sink exists.
    let mut reader = CountingPatternReader::failing_at(2 * CHUNK as u64, CHUNK as u64 + 1);
    let error = StagedSource::spool(
        &mut reader,
        SpoolLimits {
            max_len: Some(fixture_len),
            dir: Some(dir.clone()),
        },
    )
    .err()
    .unwrap();
    assert!(
        error.message.contains("input failed at byte"),
        "{}",
        error.message
    );
    assert_eq!(file_sha256(&image), before);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

    // Failure at every read boundary aborts staging and leaves the image alone.
    for fail_at in [
        0,
        CHUNK as u64 - 1,
        CHUNK as u64,
        CHUNK as u64 + 1,
        fixture_len,
    ] {
        let mut reader = CountingPatternReader::failing_at(fixture_len, fail_at);
        let mut sink = FixtureSink::new(&image, fixture_len + CHUNK as u64, "read-failure");
        let error = transfer::import_stream_known(
            &mut reader,
            Some(&mut sink),
            Path::new("/file"),
            true,
            fixture_len,
        )
        .unwrap_err();
        assert_eq!(error.code, 1);
        assert!(
            error.message.contains("input failed at byte"),
            "{fail_at}: {}",
            error.message
        );
        assert_eq!(
            sink.calls.last(),
            Some(&"abort"),
            "{fail_at}: {:?}",
            sink.calls
        );
        assert!(!sink.calls.contains(&"publish"));
        assert_eq!(file_sha256(&image), before, "fail_at {fail_at}");
    }
}

#[test]
fn staged_write_flush_and_resume_into_sparse_fixture() {
    let dir = scratch_dir("write-flush-resume");
    let _guard = ScratchGuard(dir.clone());
    let image = dir.join("image");
    let fixture_len = STAGED_LEN + 2 * CHUNK as u64;
    sparse_fixture(&image, fixture_len);
    let before = file_sha256(&image);

    let mut reader = CountingPatternReader::new(STAGED_LEN);
    let mut source = StagedSource::spool(
        &mut reader,
        SpoolLimits {
            max_len: Some(fixture_len),
            dir: Some(dir.clone()),
        },
    )
    .unwrap();

    // First attempt fails mid-write; abort leaves the old image byte-identical.
    let mut write_sink = FixtureSink::new(&image, fixture_len, "write");
    write_sink.fail_write_at = Some(CHUNK as u64);
    let peak = heap_peak(|| {
        let mut input = source.reader().unwrap();
        let error = transfer::import_stream_known(
            &mut input,
            Some(&mut write_sink),
            Path::new("/big"),
            true,
            STAGED_LEN,
        )
        .unwrap_err();
        assert_eq!(error.code, 1);
    });
    assert_eq!(
        write_sink.calls,
        ["preflight", "stage", "write_at", "write_at", "abort"]
    );
    assert_eq!(file_sha256(&image), before);
    assert!(peak < 4 << 20, "import peak heap was {peak}");

    // Second attempt writes everything, then flush (persist) fails.
    let mut flush_sink = FixtureSink::new(&image, fixture_len, "flush");
    flush_sink.fail_persist = true;
    {
        let mut input = source.reader().unwrap();
        let error = transfer::import_stream_known(
            &mut input,
            Some(&mut flush_sink),
            Path::new("/big"),
            true,
            STAGED_LEN,
        )
        .unwrap_err();
        assert_eq!(error.code, 1);
    }
    assert_eq!(flush_sink.calls.last(), Some(&"abort"));
    assert!(!flush_sink.calls.contains(&"publish"));
    assert_eq!(flush_sink.written, STAGED_LEN);
    assert_eq!(file_sha256(&image), before);

    // Third attempt resumes from offset zero and publishes atomically.
    let mut ok_sink = FixtureSink::new(&image, fixture_len, "ok");
    {
        let mut input = source.reader().unwrap();
        let copied = transfer::import_stream_known(
            &mut input,
            Some(&mut ok_sink),
            Path::new("/big"),
            true,
            STAGED_LEN,
        )
        .unwrap();
        assert_eq!(copied.bytes, STAGED_LEN);
        assert!(copied.replaced);
    }
    assert_eq!(ok_sink.calls.first(), Some(&"preflight"));
    assert_eq!(ok_sink.calls.last(), Some(&"publish"));
    assert!(!ok_sink.calls.contains(&"abort"));
    assert_eq!(fs::metadata(&image).unwrap().len(), STAGED_LEN);
    let mut found = File::open(&image).unwrap();
    let mut first = [0u8; 1];
    found.read_exact(&mut first).unwrap();
    assert_eq!(first[0], 0xA5);
    found.seek(SeekFrom::Start(3 * CHUNK as u64 + 7)).unwrap();
    let mut guard = [0u8; 3];
    found.read_exact(&mut guard).unwrap();
    assert_eq!(&guard, &[0x5A, 0, 0]);
    found.seek(SeekFrom::Start(STAGED_LEN - 1)).unwrap();
    let mut last = [0u8; 1];
    found.read_exact(&mut last).unwrap();
    assert_eq!(last[0], 0x3C);
    assert_ne!(file_sha256(&image), before);
}
