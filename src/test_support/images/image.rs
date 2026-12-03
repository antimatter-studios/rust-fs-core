use super::SaveRequests;
use crate::{BlockDevice, BlockRead, FileDevice, Result};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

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

    /// The image path. Keep a volume or device alive while external tools use
    /// it. Preserve its length when writing through the path. External
    /// writers must close before calling `fork` and leave the image
    /// untouched until every fork closes.
    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// Open a read-only device and retain the image for its lifetime.
    pub fn open_read(&self) -> Result<ImageDevice> {
        self.open(None, false)
    }

    /// Open a writable device. Flush requests are counted without forcing saves.
    pub fn open_device(&self) -> Result<ImageDevice> {
        self.open(Some(AccessKind::Writer), false)
    }

    /// Open a writable device with real saves for durability tests.
    pub fn open_durable_device(&self) -> Result<ImageDevice> {
        self.open(Some(AccessKind::Writer), true)
    }

    pub(super) fn open_frozen(&self) -> Result<ImageDevice> {
        self.open(Some(AccessKind::Fork), false)
    }

    fn open(&self, kind: Option<AccessKind>, durable: bool) -> Result<ImageDevice> {
        let lease = self.acquire(kind)?;
        let device = if kind == Some(AccessKind::Writer) {
            FileDevice::open_rw(self.path())?
        } else {
            FileDevice::open(self.path())?
        };
        Ok(ImageDevice {
            device,
            saves: SaveRequests::default(),
            durable,
            _lease: lease,
        })
    }

    fn acquire(&self, kind: Option<AccessKind>) -> io::Result<Lease> {
        if let Some(kind) = kind {
            let mut access = self.0.access.lock().unwrap();
            match kind {
                AccessKind::Fork if access.writers != 0 => {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "image still has an open writer",
                    ));
                }
                AccessKind::Writer if access.forks != 0 => {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "image is frozen by an open fork",
                    ));
                }
                AccessKind::Writer => access.writers += 1,
                AccessKind::Fork => access.forks += 1,
            }
        }
        Ok(Lease {
            volume: self.clone(),
            kind,
        })
    }

    pub(super) fn reserve(root: &Path) -> io::Result<Self> {
        Ok(Self(Arc::new(Scratch::new(root)?)))
    }

    pub(super) fn root(&self) -> &Path {
        &self.0.root
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AccessKind {
    Writer,
    Fork,
}

#[derive(Debug, Default)]
struct Access {
    writers: usize,
    forks: usize,
}

struct Lease {
    volume: FileVolume,
    kind: Option<AccessKind>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(kind) = self.kind {
            let mut access = self.volume.0.access.lock().unwrap();
            match kind {
                AccessKind::Writer => access.writers -= 1,
                AccessKind::Fork => access.forks -= 1,
            }
        }
    }
}

pub(super) fn verified_root(root: &Path) -> io::Result<PathBuf> {
    let root = root.canonicalize()?;
    verify_root(&root)?;
    Ok(root)
}

#[derive(Debug)]
struct Scratch {
    root: PathBuf,
    path: PathBuf,
    access: Mutex<Access>,
}

impl Scratch {
    fn new(root: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = verified_root(root)?;
        loop {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = root.join(format!("fs-test-image-{}-{number}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => {
                    return Ok(Self {
                        root,
                        path: dir.join("disk.img"),
                        access: Mutex::default(),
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
        let dir = self.path.parent().expect("private scratch directory");
        if let Err(error) = fs::remove_dir_all(dir) {
            if error.kind() == io::ErrorKind::NotFound {
                return;
            }
            if std::thread::panicking() {
                let _ = std::io::Write::write_fmt(
                    &mut io::stderr(),
                    format_args!("remove test image directory {}: {error}\n", dir.display()),
                );
            } else {
                panic!("remove test image directory {}: {error}", dir.display());
            }
        }
    }
}

/// A leased handle to a fixed-length test image.
pub struct ImageDevice {
    // Drop the OS handle before trying to remove its directory on Windows.
    device: FileDevice,
    saves: SaveRequests,
    durable: bool,
    _lease: Lease,
}

impl ImageDevice {
    #[cfg(test)]
    pub(super) fn volume(&self) -> &FileVolume {
        &self._lease.volume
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
}

pub(super) fn create_sparse(path: &Path, len: u64) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)?;
    #[cfg(windows)]
    super::snapshot::windows::mark_sparse(&file)?;
    // Some filesystems (including ZFS) charge allocation for an empty
    // file's metadata. Measure the growth, rather than the absolute count.
    #[cfg(any(unix, windows))]
    let empty = allocated_bytes(path)?;
    file.set_len(len)?;
    #[cfg(any(unix, windows))]
    verify_sparse_growth(path, empty, allocated_bytes(path)?)?;
    Ok(file)
}

#[cfg(any(unix, windows))]
fn verify_sparse_growth(path: &Path, empty: u64, extended: u64) -> io::Result<()> {
    if extended > empty {
        return Err(io::Error::other(format!(
            "{} allocated {} payload bytes while extending",
            path.display(),
            extended - empty,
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
    verify_linux_root(path, &File::open(path)?, 8)
}

#[cfg(target_os = "linux")]
fn verify_linux_root(path: &Path, dir: &File, overlays_left: usize) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let fs = rustix::fs::fstatfs(dir)?;
    // A bind mount reports the underlying type. OverlayFS reports its own
    // type, so verify the upper directory which will receive the writes.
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
        0x794c7630 if overlays_left != 0 => {
            let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", dir.as_raw_fd()))?;
            let mounts = fs::read("/proc/self/mountinfo")?;
            let upper = info.lines()
                .find_map(|line| line.strip_prefix("mnt_id:"))
                .and_then(|id| overlay_upper(&mounts, id.trim().as_bytes()))
                .ok_or_else(|| unsupported_root(path, "overlay upper directory is unknown"))?;
            verify_overlay_upper(path, &upper, overlays_left - 1)
        }
        magic => Err(unsupported_root(path, format_args!("filesystem magic {magic:#x}"))),
    }
}

#[cfg(target_os = "linux")]
fn verify_overlay_upper(path: &Path, upper: &Path, overlays_left: usize) -> io::Result<()> {
    let result = match File::open(upper) {
        Ok(dir) => verify_linux_root(upper, &dir, overlays_left),
        // A container can see the mount's upperdir name without access to
        // the host path. In that case create_sparse checks the actual file.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    };
    result.map_err(|error| {
        unsupported_root(
            path,
            format_args!("overlay backing {}: {error}", upper.display()),
        )
    })
}

#[cfg(target_os = "linux")]
fn overlay_upper(mounts: &[u8], id: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    let line = mounts
        .split(|&b| b == b'\n')
        .find(|line| line.split(|&b| b == b' ').next() == Some(id))?;
    let separator = line.windows(3).position(|bytes| bytes == b" - ")?;
    let mut fields = line[separator + 3..].split(|&b| b == b' ');
    if fields.next()? != b"overlay" {
        return None;
    }
    let encoded = fields
        .nth(1)?
        .split(|&b| b == b',')
        .find_map(|field| field.strip_prefix(b"upperdir="))?;
    let mut decoded = Vec::new();
    let mut bytes = encoded.iter().copied();
    while let Some(byte) = bytes.next() {
        if byte == b'\\' {
            let octal = [bytes.next()?, bytes.next()?, bytes.next()?];
            if !(b'0'..=b'3').contains(&octal[0])
                || !octal[1..].iter().all(|b| (b'0'..=b'7').contains(b))
            {
                return None;
            }
            decoded.push((octal[0] - b'0') * 64 + (octal[1] - b'0') * 8 + octal[2] - b'0');
        } else {
            decoded.push(byte);
        }
    }
    let path = PathBuf::from(std::ffi::OsString::from_vec(decoded));
    path.is_absolute().then_some(path)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_growth_accepts_existing_metadata_but_rejects_new_allocation() {
        let path = Path::new("disk.img");
        assert!(verify_sparse_growth(path, 512, 512).is_ok());
        assert!(verify_sparse_growth(path, 512, 4096 + 512).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_overlay_backing_path_comes_from_the_open_mount_and_decodes_escapes() {
        let mounts = b"21 6 0:18 / /shared rw - overlay overlay rw,upperdir=/elsewhere\n22 6 0:18 / /scratch rw - overlay overlay rw,upperdir=/disk/space\\040here,workdir=/disk/work\n";
        assert_eq!(
            overlay_upper(mounts, b"22").unwrap(),
            Path::new("/disk/space here")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn overlay_upper_hidden_by_the_mount_namespace_defers_to_the_sparse_probe() {
        let volume = FileVolume::new_sparse(&super::super::tests::scratch(), 4096).unwrap();
        let hidden = volume.path().with_file_name("host-only-upper");
        verify_overlay_upper(volume.root(), &hidden, 7).unwrap();
        let probed = volume.path().with_file_name("sparse-probe");
        create_sparse(&probed, 64 << 20).unwrap();
        let error = verify_overlay_upper(volume.root(), Path::new("/dev/shm"), 7).unwrap_err();
        assert!(error.to_string().contains("tmpfs"));
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_failure_is_reported() {
        let volume = FileVolume::new_sparse(&super::super::tests::scratch(), 4096).unwrap();
        let directory = volume.path().parent().unwrap().to_owned();
        fs::remove_dir_all(&directory).unwrap();
        File::create(&directory).unwrap();
        let dropped = std::panic::catch_unwind(move || drop(volume));
        fs::remove_file(&directory).unwrap();
        assert!(dropped.is_err(), "cleanup failure disappeared");
    }
}
