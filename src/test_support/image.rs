use super::SaveRequests;
use crate::{BlockDevice, BlockRead, FileDevice, Result};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Owns a private sparse image. Clones and opened devices keep its path alive.
#[derive(Clone, Debug)]
pub struct FileVolume(Arc<Scratch>);

impl FileVolume {
    /// Create a zero-filled image of exactly `len` logical bytes. The scratch
    /// root must exist on a supported, disk-backed filesystem.
    pub fn new_sparse(root: &Path, len: u64) -> io::Result<Self> {
        let volume = Self::reserve(root)?;
        create_sparse(volume.path(), len)?;
        Ok(volume)
    }

    /// The image path. Keep a volume or device alive while external tools use it.
    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// Open a read-only device and retain the image for its lifetime.
    pub fn open_read(&self) -> Result<ImageDevice> {
        Ok(self.open(FileDevice::open(self.path())?, false))
    }

    /// Open a writable device. Flush requests are counted without forcing saves.
    pub fn open_device(&self) -> Result<ImageDevice> {
        Ok(self.open(FileDevice::open_rw(self.path())?, false))
    }

    /// Open a writable device with real saves for durability tests.
    pub fn open_durable_device(&self) -> Result<ImageDevice> {
        Ok(self.open(FileDevice::open_rw(self.path())?, true))
    }

    fn open(&self, device: FileDevice, durable: bool) -> ImageDevice {
        ImageDevice {
            device,
            saves: SaveRequests::default(),
            durable,
            volume: self.clone(),
        }
    }

    pub(super) fn reserve(root: &Path) -> io::Result<Self> {
        Ok(Self(Arc::new(Scratch::new(root)?)))
    }

    pub(super) fn root(&self) -> &Path {
        &self.0.root
    }
}

#[derive(Debug)]
struct Scratch {
    root: PathBuf,
    path: PathBuf,
}

impl Scratch {
    fn new(root: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = root.canonicalize()?;
        verify_root(&root)?;
        loop {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = root.join(format!("fs-test-image-{}-{number}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => {
                    return Ok(Self {
                        root,
                        path: dir.join("disk.img"),
                    })
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.path.parent().expect("private scratch directory"));
    }
}

/// A leased image handle implementing Core's regular block device contract.
pub struct ImageDevice {
    // Drop the OS handle before trying to remove its directory on Windows.
    device: FileDevice,
    saves: SaveRequests,
    durable: bool,
    volume: FileVolume,
}

impl ImageDevice {
    pub(super) fn volume(&self) -> &FileVolume {
        &self.volume
    }

    /// Number of flush requests to this writable handle.
    pub fn save_requests(&self) -> usize {
        self.saves.count()
    }
}

impl BlockRead for ImageDevice {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.device.read_at(offset, buf)
    }

    fn size_bytes(&self) -> u64 {
        self.device.size_bytes()
    }
}

impl BlockDevice for ImageDevice {
    fn write_at(&self, offset: u64, buf: &[u8]) -> Result<()> {
        self.device.write_at(offset, buf)
    }

    fn flush(&self) -> Result<()> {
        if self.is_writable() {
            self.saves.record();
            if self.durable {
                self.device.flush()?;
            }
        }
        Ok(())
    }

    fn is_writable(&self) -> bool {
        self.device.is_writable()
    }

    fn set_len(&self, len: u64) -> Result<()> {
        self.device.set_len(len)
    }

    fn can_grow(&self) -> bool {
        self.device.can_grow()
    }
}

pub(super) fn create_sparse(path: &Path, len: u64) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)?;
    #[cfg(windows)]
    super::snapshot::windows::mark_sparse(&file)?;
    file.set_len(len)?;
    #[cfg(any(unix, windows))]
    verify_sparse(path)?;
    Ok(file)
}

#[cfg(any(unix, windows))]
fn verify_sparse(path: &Path) -> io::Result<()> {
    // A newly extended file should consume no image blocks. Check the
    // actual span so an eager allocation cannot silently enter the suite.
    if allocated_bytes(path)? != 0 {
        return Err(io::Error::other(format!(
            "{} did not extend sparsely",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn allocated_bytes(path: &Path) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(fs::metadata(path)?.blocks() * 512)
}

#[cfg(windows)]
pub(super) use super::snapshot::windows::allocated_bytes;

#[cfg(target_os = "linux")]
fn verify_root(path: &Path) -> io::Result<()> {
    let fs = rustix::fs::fstatfs(File::open(path)?)?;
    // Require a known disk filesystem. A bind mount reports the underlying type.
    match fs.f_type as u32 {
        0xef53        // ext2/3/4
        | 0x58465342  // XFS
        | 0x9123683e  // Btrfs
        | 0x2fc12fc1  // ZFS
        | 0xf2f52010  // F2FS
        | 0x7366746e  // NTFS
        | 0xca451a4e => Ok(()), // Bcachefs
        0x01021994 => Err(unsupported_root(path, "tmpfs")),
        0x858458f6 => Err(unsupported_root(path, "ramfs")),
        magic => Err(unsupported_root(path, format_args!("filesystem magic {magic:#x}"))),
    }
}

#[cfg(target_os = "macos")]
fn verify_root(path: &Path) -> io::Result<()> {
    use std::ffi::CStr;
    let fs = rustix::fs::fstatfs(File::open(path)?)?;
    // SAFETY: statfs supplies a NUL-terminated filesystem type.
    let name = unsafe { CStr::from_ptr(fs.f_fstypename.as_ptr()) };
    if matches!(name.to_bytes(), b"apfs" | b"hfs") {
        Ok(())
    } else {
        Err(unsupported_root(path, name.to_string_lossy()))
    }
}

#[cfg(windows)]
use super::snapshot::windows::verify_root;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn verify_root(path: &Path) -> io::Result<()> {
    Err(unsupported_root(path, std::env::consts::OS))
}

pub(super) fn unsupported_root(path: &Path, reason: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "scratch directory {} must be on a supported disk-backed filesystem ({reason})",
            path.display()
        ),
    )
}
