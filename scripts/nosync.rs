//! Calls that force data to the disk, answered without doing it. TEST-ONLY.
//!
//! Loaded into a test program, and so into the programs it starts, by `nosync-run.sh` beside
//! this file. A test's files are gone in seconds, and a forced save writes them to the
//! disk anyway. What a test reads back through the operating system's cache is the same
//! either way. Only a power cut tells the two apart, so a test about one must not use
//! this.
//!
//! A save's own errors are hidden: a full or failing disk that a real save would report
//! is not reported. Only a descriptor that is not open, and arguments the kernel refuses,
//! are still errors. `msync` is left alone: it says which pages it was given.

use std::ffi::{c_int, c_uint};

extern "C" {
    fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
    fn __errno_location() -> *mut c_int;
}

/// 0 for an open descriptor; -1, with `errno` set, for one that is not.
fn open(fd: c_int) -> c_int {
    const F_GETFD: c_int = 1;
    // SAFETY: F_GETFD only reads the descriptor's flags.
    unsafe { fcntl(fd, F_GETFD) }.min(0)
}

#[no_mangle]
pub extern "C" fn fsync(fd: c_int) -> c_int {
    open(fd)
}

#[no_mangle]
pub extern "C" fn fdatasync(fd: c_int) -> c_int {
    open(fd)
}

#[no_mangle]
pub extern "C" fn syncfs(fd: c_int) -> c_int {
    open(fd)
}

#[no_mangle]
pub extern "C" fn sync() {}

/// As the kernel answers it: flags it does not know, or a range that is none, are errors.
#[no_mangle]
pub extern "C" fn sync_file_range(fd: c_int, at: i64, len: i64, flags: c_uint) -> c_int {
    const KNOWN: c_uint = 7;
    const EINVAL: c_int = 22;
    let opened = open(fd);
    if opened != 0 {
        return opened;
    }
    if flags & !KNOWN != 0 || at < 0 || len < 0 || at.checked_add(len).is_none() {
        // SAFETY: the calling thread's own errno.
        unsafe { *__errno_location() = EINVAL };
        return -1;
    }
    0
}
