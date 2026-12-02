//! Volumes on disk for the family's tests (feature `test-support`).
//!
//! A test that needs a volume keeps it in a file, never in memory. On disk its
//! bytes are the operating system's page cache, which the kernel gives back
//! under pressure; in memory they are the test process's own, held for as long
//! as the test runs and multiplied by every test libtest runs at once. A
//! 300 MiB volume held as a sector map was 923 MB in one test process on the
//! Windows runner (rust-fs-xfs, 2026-11-30).
//!
//! [`FileVolume`] is a sparse file of a fixed length in the temporary
//! directory, opened as a [`FileDevice`]. A snapshot is a sparse copy on disk,
//! and comparisons read both files a mebibyte at a time, so no test holds a
//! whole image however large it is.
//!
//! ```no_run
//! use fs_core::test_support::FileVolume;
//! use fs_core::BlockDevice;
//!
//! let volume = FileVolume::new("example", 64 << 20);
//! let device = volume.device();
//! device.write_at(4096, b"written").unwrap();
//! let before = volume.snapshot();
//! device.write_at(8192, b"changed").unwrap();
//! assert_eq!(volume.differences(&before, 512), vec![16]);
//! ```

use crate::file_device::FileDevice;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// How much of a volume a snapshot or comparison holds at once.
pub const CHUNK: usize = 1 << 20;

/// The most [`FileVolume::read`] returns: a structure, never an image.
pub const READ_LIMIT: usize = 16 << 20;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A sparse image file of a fixed length, removed when dropped.
#[derive(Debug)]
pub struct FileVolume {
    path: PathBuf,
    len: u64,
}

impl FileVolume {
    /// A new volume of `len` bytes, reading as zeros, in a directory of this
    /// process's own under the system's temporary directory.
    ///
    /// # Panics
    ///
    /// When the file cannot be created, marked sparse or sized: a test has no
    /// volume to work on.
    pub fn new(tag: &str, len: u64) -> FileVolume {
        let dir = std::env::temp_dir().join(format!("fs-volumes-{}", std::process::id()));
        FileVolume::in_dir(&dir, tag, len)
    }

    /// As [`FileVolume::new`], in `dir` (created if missing).
    ///
    /// # Panics
    ///
    /// As [`FileVolume::new`].
    pub fn in_dir(dir: &Path, tag: &str, len: u64) -> FileVolume {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("create {}: {e}", dir.display()));
        let path = dir.join(format!(
            "{tag}-{}.img",
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let file = File::create(&path).unwrap_or_else(|e| panic!("create {}: {e}", path.display()));
        make_sparse(&file);
        file.set_len(len)
            .unwrap_or_else(|e| panic!("size {} to {len}: {e}", path.display()));
        FileVolume { path, len }
    }

    /// The volume's file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The volume's length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the volume has no bytes at all.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The volume as a read-write block device. Several may be open at once:
    /// they share the file, and the operating system's cache.
    ///
    /// # Panics
    ///
    /// When the file cannot be opened.
    pub fn device(&self) -> Arc<FileDevice> {
        Arc::new(
            FileDevice::open_rw(&self.path)
                .unwrap_or_else(|e| panic!("open {}: {e}", self.path.display())),
        )
    }

    /// The volume as a read-only block device.
    ///
    /// # Panics
    ///
    /// When the file cannot be opened.
    pub fn read_only(&self) -> Arc<FileDevice> {
        Arc::new(
            FileDevice::open(&self.path)
                .unwrap_or_else(|e| panic!("open {}: {e}", self.path.display())),
        )
    }

    /// The `len` bytes at `offset`: a structure to inspect, at most
    /// [`READ_LIMIT`].
    ///
    /// # Panics
    ///
    /// Past [`READ_LIMIT`], or past the end of the volume.
    pub fn read(&self, offset: u64, len: usize) -> Vec<u8> {
        assert!(
            len <= READ_LIMIT,
            "read {len} bytes: a test reads structures, never an image"
        );
        let mut file = File::open(&self.path).expect("open the volume");
        file.seek(SeekFrom::Start(offset)).expect("seek the volume");
        let mut buf = vec![0u8; len];
        file.read_exact(&mut buf)
            .unwrap_or_else(|e| panic!("read {len} bytes at {offset}: {e}"));
        buf
    }

    /// Write `bytes` at `offset`, outside any device: damage, a planted
    /// record, a fixture's bytes.
    ///
    /// # Panics
    ///
    /// When the write fails.
    pub fn write(&self, offset: u64, bytes: &[u8]) {
        let mut file = OpenOptions::new()
            .write(true)
            .open(&self.path)
            .expect("open the volume");
        file.seek(SeekFrom::Start(offset)).expect("seek the volume");
        file.write_all(bytes)
            .unwrap_or_else(|e| panic!("write {} bytes at {offset}: {e}", bytes.len()));
    }

    /// A copy of the volume as it is now, as sparse as the volume: a chunk of
    /// zeros is not written. Flush every device writing to the volume first.
    pub fn snapshot(&self) -> FileVolume {
        let copy = FileVolume::new("snapshot", self.len);
        let mut from = File::open(&self.path).expect("open the volume");
        let mut to = OpenOptions::new()
            .write(true)
            .open(&copy.path)
            .expect("open the snapshot");
        let mut chunk = vec![0u8; CHUNK];
        let mut at = 0u64;
        while at < self.len {
            let want = CHUNK.min((self.len - at) as usize);
            from.read_exact(&mut chunk[..want])
                .expect("read the volume");
            if chunk[..want].iter().any(|&b| b != 0) {
                to.seek(SeekFrom::Start(at)).expect("seek the snapshot");
                to.write_all(&chunk[..want]).expect("write the snapshot");
            }
            at += want as u64;
        }
        copy
    }

    /// Every `unit`-sized piece, by index, in which this volume and `other`
    /// differ. A mebibyte of each is held at a time.
    ///
    /// # Panics
    ///
    /// When the volumes' lengths differ, or `unit` does not divide
    /// [`CHUNK`].
    pub fn differences(&self, other: &FileVolume, unit: usize) -> Vec<u64> {
        assert_eq!(self.len, other.len, "volumes of different lengths");
        assert!(
            unit > 0 && CHUNK.is_multiple_of(unit),
            "a unit must divide a mebibyte"
        );
        let mut left = File::open(&self.path).expect("open the volume");
        let mut right = File::open(&other.path).expect("open the other volume");
        let (mut a, mut b) = (vec![0u8; CHUNK], vec![0u8; CHUNK]);
        let mut found = Vec::new();
        let mut at = 0u64;
        while at < self.len {
            let want = CHUNK.min((self.len - at) as usize);
            left.read_exact(&mut a[..want]).expect("read the volume");
            right
                .read_exact(&mut b[..want])
                .expect("read the other volume");
            if a[..want] != b[..want] {
                let pieces = a[..want].chunks(unit).zip(b[..want].chunks(unit));
                for (i, (x, y)) in pieces.enumerate() {
                    if x != y {
                        found.push(at / unit as u64 + i as u64);
                    }
                }
            }
            at += want as u64;
        }
        found
    }

    /// Whether this volume holds exactly what `other` does.
    pub fn same_as(&self, other: &FileVolume) -> bool {
        self.differences(other, CHUNK).is_empty()
    }
}

impl Drop for FileVolume {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Unix files are sparse wherever nothing was written. An NTFS file is
/// allocated, and zero-filled up to every write, unless it is marked sparse
/// first, which std cannot do.
#[cfg(windows)]
fn make_sparse(file: &File) {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(
            device: *mut c_void,
            code: u32,
            input: *mut c_void,
            input_len: u32,
            output: *mut c_void,
            output_len: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }
    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    let mut returned = 0u32;
    // SAFETY: a valid handle from a live File, no buffers, a synchronous call.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    assert!(
        ok != 0,
        "mark the volume sparse: {}",
        std::io::Error::last_os_error()
    );
}

#[cfg(not(windows))]
fn make_sparse(_file: &File) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::{BlockDevice, BlockRead};

    #[test]
    fn a_new_volume_reads_as_zeros_and_is_removed_when_dropped() {
        let volume = FileVolume::new("zeros", 3 << 20);
        let path = volume.path().to_path_buf();
        assert_eq!(volume.len(), 3 << 20);
        assert_eq!(volume.read((3 << 20) - 4096, 4096), vec![0u8; 4096]);
        drop(volume);
        assert!(!path.exists(), "{} was left behind", path.display());
    }

    #[test]
    fn a_snapshot_keeps_the_bytes_and_a_comparison_names_the_changed_pieces() {
        let volume = FileVolume::new("compare", 4 << 20);
        let device = volume.device();
        device.write_at(5000, b"before").unwrap();
        device.flush().unwrap();
        let before = volume.snapshot();
        assert!(volume.same_as(&before));
        device.write_at(5000, b"after!").unwrap();
        device.write_at((3 << 20) + 1, &[1]).unwrap();
        device.flush().unwrap();
        assert_eq!(
            volume.differences(&before, 512),
            vec![9, ((3 << 20) + 1) / 512]
        );
        assert_eq!(&before.read(5000, 6), b"before");
        assert!(!volume.same_as(&before));
    }

    #[test]
    fn writes_outside_a_device_reach_every_device() {
        let volume = FileVolume::new("planted", 1 << 20);
        volume.write(100, b"planted");
        let mut got = [0u8; 7];
        volume.read_only().read_at(100, &mut got).unwrap();
        assert_eq!(&got, b"planted");
    }

    #[test]
    #[should_panic(expected = "never an image")]
    fn a_whole_image_read_is_refused() {
        FileVolume::new("refused", 64 << 20).read(0, 64 << 20);
    }
}
