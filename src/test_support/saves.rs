//! Forced saves that a test counts and does not make.
//!
//! A test cannot see whether bytes reached the disk: that takes a power cut. A killed
//! process loses nothing, as the kernel keeps what it wrote. So a forced save only costs
//! time there, and wears the disk.
//!
//! [`count_saves!`](crate::count_saves) at the root of a test program gives it its own
//! `fsync` and `fdatasync`. They pass every call on to the next function in line, so
//! **every save is made, until a test starts [`Saves`] for a folder of its own**. From
//! then on, a save of something in that folder, by any thread, is noted and not made. Two
//! tests with different folders do not see each other.
//!
//! Counted on Linux, on x86-64 and ARM64. Elsewhere every save is made and nothing is
//! checked.
//!
//! Not for a test about a power cut or a crash. A program that a test starts makes its
//! saves.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

/// Give this test program the `fsync` and `fdatasync` that [`Saves`] needs.
///
/// Once, at the root of a test program. A path names this module where it is not
/// `fs_core::test_support::saves`. Expands to nothing where saves are not counted.
///
/// [`Saves`]: crate::test_support::saves::Saves
#[macro_export]
macro_rules! count_saves {
    () => {
        $crate::count_saves!($crate::test_support::saves);
    };
    ($($module:tt)+) => {
        #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
        mod counted_saves {
            use ::std::ffi::c_int;

            #[no_mangle]
            extern "C" fn fsync(fd: c_int) -> c_int {
                $($module)+::save(c"fsync", fd)
            }

            #[no_mangle]
            extern "C" fn fdatasync(fd: c_int) -> c_int {
                $($module)+::save(c"fdatasync", fd)
            }
        }
    };
}

/// A folder whose saves are counted, and what was asked for since the last check.
struct Folder {
    path: PathBuf,
    asked: Vec<PathBuf>,
}

static FOLDERS: Mutex<Vec<Folder>> = Mutex::new(Vec::new());
/// How many folders there are, so that a save elsewhere takes no lock.
static COUNTED: AtomicUsize = AtomicUsize::new(0);

fn folders() -> MutexGuard<'static, Vec<Folder>> {
    FOLDERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// While this lives, the saves of one folder are counted and not made.
///
/// Dropping it fails the test when a save was asked for that no
/// [`expect`](Self::expect) named.
#[derive(Debug)]
pub struct Saves {
    folder: PathBuf,
}

impl Saves {
    /// Start counting in `folder` and everything below it.
    ///
    /// # Panics
    ///
    /// When the folder is not there, when it is inside one that is counted or around it,
    /// or when this program has no [`count_saves!`](crate::count_saves).
    pub fn in_folder(folder: &Path) -> Self {
        let folder = folder
            .canonicalize()
            .unwrap_or_else(|e| panic!("{}: {e}", folder.display()));
        {
            let mut all = folders();
            let shared = all
                .iter()
                .find(|f| f.path.starts_with(&folder) || folder.starts_with(&f.path));
            if let Some(shared) = shared {
                let other = shared.path.clone();
                drop(all);
                panic!(
                    "{} and {} are counted by two tests",
                    folder.display(),
                    other.display()
                );
            }
            all.push(Folder {
                path: folder.clone(),
                asked: Vec::new(),
            });
        }
        COUNTED.fetch_add(1, Ordering::SeqCst);
        let saves = Saves { folder };
        if COUNTS {
            let opened = std::fs::File::open(&saves.folder).and_then(|f| f.sync_all());
            opened.unwrap_or_else(|e| panic!("{}: {e}", saves.folder.display()));
            assert_eq!(
                saves.take(),
                [PathBuf::new()],
                "this test program makes real saves: it needs count_saves!()"
            );
        }
        saves
    }

    /// Check what was asked to be saved since the start or the last check: these names,
    /// in this order, below the folder. The folder itself is the empty name. A number in
    /// a temporary name differs from run to run, so digits in a name that ends in
    /// `.partial` are read as one `#`.
    ///
    /// Join the threads that save before the last check.
    ///
    /// # Panics
    ///
    /// When it was anything else. Checks nothing where saves are not counted.
    #[track_caller]
    pub fn expect<N: AsRef<Path>>(&self, names: &[N]) {
        if COUNTS {
            let asked: Vec<PathBuf> = self.take().iter().map(|p| readable(p)).collect();
            let names: Vec<&Path> = names.iter().map(AsRef::as_ref).collect();
            assert_eq!(asked, names, "what was asked to be saved");
        }
    }

    /// Stop counting, and what was asked for since the last check.
    fn close(&self) -> Vec<PathBuf> {
        // One lock for both: a save in between would be noted where nobody looks.
        let mut all = folders();
        let mine = all.iter().position(|f| f.path == self.folder);
        let left = mine.map(|at| all.swap_remove(at).asked);
        drop(all);
        COUNTED.fetch_sub(1, Ordering::SeqCst);
        left.unwrap_or_default()
    }

    /// What was asked to be saved since the start or the last check, in order.
    fn take(&self) -> Vec<PathBuf> {
        let mut all = folders();
        let mine = all.iter_mut().find(|f| f.path == self.folder);
        mine.map(|f| std::mem::take(&mut f.asked))
            .unwrap_or_default()
    }
}

impl Drop for Saves {
    fn drop(&mut self) {
        let left = self.close();
        // A second panic while the first unwinds would abort the whole program.
        if !std::thread::panicking() {
            assert!(left.is_empty(), "saves nobody expected: {left:?}");
        }
    }
}

/// `path` with the numbers of a temporary name read as `#`.
fn readable(path: &Path) -> PathBuf {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !name.ends_with(".partial") {
        return path.to_path_buf();
    }
    let mut short = String::new();
    for c in name.chars() {
        if !c.is_ascii_digit() {
            short.push(c);
        } else if !short.ends_with('#') {
            short.push('#');
        }
    }
    path.with_file_name(short)
}

/// Whether saves are counted here at all.
const COUNTS: bool = cfg!(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
));

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub use real::save;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod real {
    use super::{folders, Ordering, PathBuf, COUNTED};
    use std::ffi::{c_char, c_int, c_void, CStr, OsStr};
    use std::fs::{File, Metadata};
    use std::mem::ManuallyDrop;
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    extern "C" {
        fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    /// For [`count_saves!`](crate::count_saves): a save of `fd` by the function `name`.
    #[doc(hidden)]
    pub fn save(name: &CStr, fd: c_int) -> c_int {
        save_or(fd, || next(name)(fd))
    }

    /// Note a save of `fd`, or make it with `real`.
    pub(super) fn save_or(fd: c_int, real: impl FnOnce() -> c_int) -> c_int {
        if COUNTED.load(Ordering::SeqCst) > 0 && noted(fd) {
            return 0;
        }
        real()
    }

    /// Whether `fd` is open on something in a counted folder; then it is noted. Only what
    /// the real call would save: not a descriptor that is not open, one opened for its
    /// name alone, or a pipe.
    fn noted(fd: c_int) -> bool {
        const F_GETFL: c_int = 3;
        const O_PATH: c_int = 0o10000000;
        // SAFETY: F_GETFL only reads the descriptor's flags, and fails on one not open.
        let flags = unsafe { fcntl(fd, F_GETFL) };
        if flags < 0 || flags & O_PATH != 0 {
            return false;
        }
        // SAFETY: `fd` is open, and it is not closed here: the file is not dropped.
        let file = ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
        let (Ok(open), Ok(path)) = (
            file.metadata(),
            std::fs::read_link(format!("/proc/self/fd/{fd}")),
        ) else {
            return false;
        };
        if !open.is_file() && !open.is_dir() {
            return false;
        }
        let path = without_mark(path, &open);
        for folder in folders().iter_mut() {
            if let Ok(name) = path.strip_prefix(&folder.path) {
                folder.asked.push(name.to_path_buf());
                return true;
            }
        }
        false
    }

    /// `path`, as the kernel gives it for the open file `open`, without the mark it puts
    /// behind a name that is gone. A name can end like that mark: then the file is there.
    fn without_mark(path: PathBuf, open: &Metadata) -> PathBuf {
        let Some(name) = path.as_os_str().as_bytes().strip_suffix(b" (deleted)") else {
            return path;
        };
        let there = std::fs::symlink_metadata(&path)
            .is_ok_and(|found| (found.dev(), found.ino()) == (open.dev(), open.ino()));
        if there {
            return path;
        }
        PathBuf::from(OsStr::from_bytes(name))
    }

    /// The function this program's own one hides: the C library's, or that of a library
    /// loaded in front of it.
    fn next(name: &CStr) -> extern "C" fn(c_int) -> c_int {
        const RTLD_NEXT: *mut c_void = -1isize as *mut c_void;
        // SAFETY: `name` is a C string, and what is found under it is a function of this
        // type.
        unsafe {
            let found = dlsym(RTLD_NEXT, name.as_ptr());
            assert!(!found.is_null(), "no {name:?} after this program's own");
            std::mem::transmute::<*mut c_void, extern "C" fn(c_int) -> c_int>(found)
        }
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod tests {
    use super::real::save_or;
    use super::{Folder, Ordering, Saves, COUNTED};
    use std::ffi::{c_int, OsStr};
    use std::fs::{File, OpenOptions};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    const REAL: c_int = 77;

    /// A folder of its own, and a counted one in it.
    struct Place {
        root: PathBuf,
        counted: PathBuf,
    }

    impl Place {
        fn new(name: &str) -> Place {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::SeqCst);
            let root = std::env::temp_dir();
            let root = root.join(format!("core-saves-unit-{name}-{}-{n}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let counted = root.join("counted");
            std::fs::create_dir(&counted).unwrap();
            Place { root, counted }
        }

        /// Count without the check that the program's own functions are in place: these
        /// tests call them themselves.
        fn count(&self) -> Saves {
            super::folders().push(Folder {
                path: self.counted.clone(),
                asked: Vec::new(),
            });
            COUNTED.fetch_add(1, Ordering::SeqCst);
            Saves {
                folder: self.counted.clone(),
            }
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn is_real(file: &File) -> bool {
        save_or(file.as_raw_fd(), || REAL) == REAL
    }

    #[test]
    fn a_folder_whose_name_ends_in_deleted_is_not_another_one() {
        let place = Place::new("literal");
        let sibling = place.root.join("counted (deleted)");
        std::fs::create_dir(&sibling).unwrap();
        let saves = place.count();
        assert!(is_real(&File::open(&sibling).unwrap()), "the sibling");
        saves.expect::<&str>(&[]);
        // A file with such a name keeps it, and one that is gone loses the mark.
        let literal = File::create(place.counted.join("x (deleted)")).unwrap();
        assert!(!is_real(&literal));
        saves.expect(&["x (deleted)"]);
        let gone = File::create(place.counted.join("y")).unwrap();
        std::fs::remove_file(place.counted.join("y")).unwrap();
        assert!(!is_real(&gone));
        saves.expect(&["y"]);
        // Gone, with another name left: still gone under the name it was opened by.
        let linked = File::create(place.counted.join("z")).unwrap();
        std::fs::hard_link(place.counted.join("z"), place.counted.join("other")).unwrap();
        std::fs::remove_file(place.counted.join("z")).unwrap();
        assert!(!is_real(&linked));
        saves.expect(&["z"]);
    }

    #[test]
    fn a_name_keeps_its_bytes() {
        let place = Place::new("bytes");
        let raw = OsStr::from_bytes(b"a\xff");
        let saves = place.count();
        assert!(!is_real(&File::create(place.counted.join(raw)).unwrap()));
        saves.expect(&[Path::new(raw)]);
    }

    /// The real call fails on both, so neither is noted.
    #[test]
    fn what_cannot_be_saved_is_not_noted() {
        const O_PATH: c_int = 0o10000000;
        const O_NONBLOCK: c_int = 0o4000;
        let place = Place::new("path");
        let name = place.counted.join("file");
        std::fs::write(&name, b"x").unwrap();
        let pipe = place.counted.join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let saves = place.count();
        let mut only_path = OpenOptions::new();
        only_path.read(true).custom_flags(O_PATH);
        assert!(is_real(&only_path.open(&name).unwrap()), "a file");
        assert!(
            is_real(&only_path.open(&place.counted).unwrap()),
            "a folder"
        );
        let mut waiting = OpenOptions::new();
        waiting.read(true).custom_flags(O_NONBLOCK);
        assert!(is_real(&waiting.open(&pipe).unwrap()), "a pipe");
        assert!(save_or(-1, || REAL) == REAL, "not open");
        saves.expect::<&str>(&[]);
    }

    /// While threads keep saving, counting stops: every save was noted or made.
    #[test]
    fn no_save_is_lost_when_counting_stops() {
        let place = Place::new("race");
        let file = File::create(place.counted.join("file")).unwrap();
        for round in 0..2000 {
            let saves = place.count();
            let stop = AtomicBool::new(false);
            let started = AtomicUsize::new(0);
            let (asked, made, noted) = std::thread::scope(|scope| {
                let work = || {
                    let (mut asked, mut made) = (0, 0);
                    while !stop.load(Ordering::SeqCst) {
                        asked += 1;
                        made += usize::from(is_real(&file));
                        started.fetch_add(1, Ordering::SeqCst);
                    }
                    (asked, made)
                };
                let workers: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
                while started.load(Ordering::SeqCst) < 8 {
                    std::hint::spin_loop();
                }
                let noted = saves.close().len();
                stop.store(true, Ordering::SeqCst);
                workers.into_iter().fold((0, 0, noted), |sum, worker| {
                    let (asked, made) = worker.join().unwrap();
                    (sum.0 + asked, sum.1 + made, noted)
                })
            });
            std::mem::forget(saves);
            assert_eq!(made + noted, asked, "round {round}: a save was lost");
        }
    }
}
