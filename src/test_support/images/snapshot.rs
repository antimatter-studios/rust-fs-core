use super::{chunks, image::create_sparse, FileVolume, CHUNK};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

impl FileVolume {
    /// Take a private snapshot of a settled, regular fixture file in `root`.
    ///
    /// The caller must supply a fixture whose bytes are already settled on
    /// disk and stay stable during the copy. A native clone can force
    /// writeback of dirty source pages. For throw-away mutations of a fresh
    /// image, use [`FileVolume::fork`] or [`super::ImageFork::open`].
    pub fn snapshot_from(root: &Path, source: &Path) -> io::Result<Self> {
        let mut source = File::open(source)?;
        let metadata = source.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a regular image file",
            ));
        }
        let volume = Self::reserve(root)?;
        if !try_clone(&source, volume.path(), metadata.len())? {
            // A clone attempt can leave a partly populated destination.
            match fs::remove_file(volume.path()) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            let mut dest = create_sparse(volume.path(), metadata.len())?;
            sparse_copy(&mut source, &mut dest, metadata.len())?;
        }
        Ok(volume)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn clone_unavailable(error: rustix::io::Errno) -> bool {
    use rustix::io::Errno;
    matches!(
        error,
        Errno::XDEV | Errno::OPNOTSUPP | Errno::NOSYS | Errno::NOTTY | Errno::INVAL
    )
}

#[cfg(all(
    target_os = "linux",
    not(any(target_arch = "sparc", target_arch = "sparc64"))
))]
fn try_clone(source: &File, path: &Path, len: u64) -> io::Result<bool> {
    // Check the destination's sparse span even when an overlay hides its backing path.
    let dest = create_sparse(path, len)?;
    match rustix::fs::ioctl_ficlone(&dest, source) {
        Ok(()) => Ok(true),
        Err(error) if clone_unavailable(error) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(target_os = "macos")]
fn try_clone(source: &File, path: &Path, _len: u64) -> io::Result<bool> {
    use rustix::fs::{fclonefileat, CloneFlags, CWD};

    match fclonefileat(source, CWD, path, CloneFlags::NOOWNERCOPY) {
        Ok(()) => {
            restore_clone_access(path)?;
            Ok(true)
        }
        Err(error) if clone_unavailable(error) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn restore_clone_access(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)?.permissions();
    if permissions.mode() & 0o600 != 0o600 {
        permissions.set_mode(permissions.mode() | 0o600);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

#[cfg(not(any(
    all(
        target_os = "linux",
        not(any(target_arch = "sparc", target_arch = "sparc64"))
    ),
    target_os = "macos"
)))]
fn try_clone(_source: &File, _path: &Path, _len: u64) -> io::Result<bool> {
    Ok(false)
}

enum Extent {
    Data { start: u64, end: u64 },
    End,
    Scan,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn next_extent(file: &File, at: u64, end: u64) -> io::Result<Extent> {
    use rustix::fs::{seek, SeekFrom};
    use rustix::io::Errno;

    let start = match seek(file, SeekFrom::Data(at)) {
        Ok(start) => start,
        Err(Errno::NXIO) => return Ok(Extent::End),
        Err(Errno::INVAL | Errno::OPNOTSUPP | Errno::NOSYS) => return Ok(Extent::Scan),
        Err(error) => return Err(error.into()),
    };
    match seek(file, SeekFrom::Hole(start)) {
        Ok(stop) => Ok(Extent::Data {
            start,
            end: stop.min(end),
        }),
        Err(Errno::INVAL | Errno::OPNOTSUPP | Errno::NOSYS) => Ok(Extent::Scan),
        Err(error) => Err(error.into()),
    }
}

#[cfg(windows)]
use windows::next_extent;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn next_extent(_file: &File, _at: u64, _end: u64) -> io::Result<Extent> {
    Ok(Extent::Scan)
}

fn sparse_copy(source: &mut File, dest: &mut File, len: u64) -> io::Result<()> {
    let mut buf = vec![0; CHUNK];
    let unit = sparse_unit(dest)?;
    let mut at = 0;
    while at < len {
        let (start, end) = match next_extent(source, at, len)? {
            Extent::Data { start, end } if at <= start && start < end => (start, end),
            Extent::Data { .. } => return Err(io::Error::other("invalid image extent")),
            Extent::End => break,
            Extent::Scan => (at, len),
        };
        copy_nonzero(source, dest, start, end, unit, &mut buf)?;
        at = end;
    }
    Ok(())
}

#[cfg(unix)]
fn sparse_unit(file: &File) -> io::Result<usize> {
    let size = rustix::fs::fstatvfs(file)?.f_frsize;
    // Keep chunk and block boundaries aligned even on unusual filesystems.
    let size = size.min(CHUNK as u64) as usize;
    Ok(if size.is_power_of_two() { size } else { 512 })
}

#[cfg(not(unix))]
fn sparse_unit(_file: &File) -> io::Result<usize> {
    Ok(4096)
}

fn copy_nonzero(
    source: &mut File,
    dest: &mut File,
    start: u64,
    end: u64,
    unit: usize,
    buf: &mut [u8],
) -> io::Result<()> {
    source.seek(SeekFrom::Start(start))?;
    let mut at = start;
    for len in chunks(end - start) {
        source.read_exact(&mut buf[..len])?;
        // Combine adjacent nonzero blocks into one write.
        let mut run = None;
        let mut offset = 0;
        let leading = (unit - (at % unit as u64) as usize) % unit;
        let (prefix, aligned) = buf[..len].split_at(leading.min(len));
        let blocks = std::iter::once(prefix).chain(aligned.chunks(unit));
        for block in blocks {
            if block.iter().any(|&byte| byte != 0) {
                run.get_or_insert(offset);
            } else if let Some(first) = run.take() {
                dest.seek(SeekFrom::Start(at + first as u64))?;
                dest.write_all(&buf[first..offset])?;
            }
            offset += block.len();
        }
        if let Some(first) = run {
            dest.seek(SeekFrom::Start(at + first as u64))?;
            dest.write_all(&buf[first..len])?;
        }
        at += len as u64;
    }
    Ok(())
}

#[cfg(windows)]
pub(super) mod windows {
    use super::*;
    use std::mem::size_of;
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::{
            GetLastError, SetLastError, ERROR_INVALID_FUNCTION, ERROR_MORE_DATA,
            ERROR_NOT_SUPPORTED,
        },
        Storage::FileSystem::{GetCompressedFileSizeW, GetDriveTypeW, GetVolumePathNameW},
        System::{
            Ioctl::{FILE_ALLOCATED_RANGE_BUFFER, FSCTL_QUERY_ALLOCATED_RANGES, FSCTL_SET_SPARSE},
            WindowsProgramming::DRIVE_FIXED,
            IO::DeviceIoControl,
        },
    };

    pub(in crate::test_support) fn verify_root(path: &Path) -> io::Result<()> {
        let input: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut volume = vec![0u16; 32768];
        // SAFETY: input is NUL-terminated and the output buffer holds its declared length.
        unsafe {
            if GetVolumePathNameW(input.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) == 0 {
                return Err(io::Error::last_os_error());
            }
            if GetDriveTypeW(volume.as_ptr()) != DRIVE_FIXED {
                return Err(super::super::image::unsupported_root(
                    path,
                    "expected a fixed drive",
                ));
            }
        }
        Ok(())
    }

    pub(in crate::test_support) fn allocated_bytes(path: &Path) -> io::Result<u64> {
        let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut high = 0;
        // SAFETY: NUL-terminated input and a valid pointer for the high word.
        unsafe {
            SetLastError(0);
            let low = GetCompressedFileSizeW(path.as_ptr(), &mut high);
            if low == u32::MAX && GetLastError() != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok((u64::from(high) << 32) | u64::from(low))
        }
    }

    pub(in crate::test_support) fn mark_sparse(file: &File) -> io::Result<()> {
        let mut returned = 0;
        // SAFETY: live synchronous file handle, no input or output buffers.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_SPARSE,
                null(),
                0,
                null_mut(),
                0,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn next_extent(file: &File, at: u64, end: u64) -> io::Result<Extent> {
        let input = FILE_ALLOCATED_RANGE_BUFFER {
            FileOffset: at as i64,
            Length: (end - at) as i64,
        };
        let mut range = FILE_ALLOCATED_RANGE_BUFFER::default();
        let mut returned = 0;
        let size = size_of::<FILE_ALLOCATED_RANGE_BUFFER>() as u32;
        // SAFETY: synchronous handle and two live buffers of the declared size.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_QUERY_ALLOCATED_RANGES,
                (&raw const input).cast(),
                size,
                (&raw mut range).cast(),
                size,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error().map(|n| n as u32) {
                Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED) => return Ok(Extent::Scan),
                Some(ERROR_MORE_DATA) if returned == size => {}
                _ => return Err(error),
            }
        }
        if returned == 0 {
            return Ok(Extent::End);
        }
        // NTFS can round the returned range outward to cluster boundaries.
        let start = (range.FileOffset as u64).max(at);
        let stop = (range.FileOffset as u64).saturating_add(range.Length as u64);
        Ok(Extent::Data {
            start,
            end: stop.min(end),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn fallback_is_reserved_for_unavailable_clones() {
        use rustix::io::Errno;
        assert!(clone_unavailable(Errno::XDEV));
        assert!(clone_unavailable(Errno::OPNOTSUPP));
        assert!(!clone_unavailable(Errno::IO));
        assert!(!clone_unavailable(Errno::NOSPC));
        assert!(!clone_unavailable(Errno::ACCESS));
    }

    #[cfg(unix)]
    #[test]
    fn a_private_clone_grants_its_owner_read_and_write() {
        use std::os::unix::fs::PermissionsExt;

        let volume = FileVolume::new_sparse(&super::super::tests::scratch(), 4096).unwrap();
        fs::set_permissions(volume.path(), fs::Permissions::from_mode(0o040)).unwrap();
        restore_clone_access(volume.path()).unwrap();
        assert_eq!(
            fs::metadata(volume.path()).unwrap().permissions().mode() & 0o777,
            0o640
        );
        volume.open_read().unwrap();
        volume.open_device().unwrap();
    }

    #[test]
    fn fallback_writes_only_nonzero_blocks_and_keeps_the_tail() {
        let len = (128 << 20) + 1;
        let root = super::super::tests::scratch();
        let base = FileVolume::new_sparse(&root, len).unwrap();
        let copy = FileVolume::new_sparse(&root, len).unwrap();
        let writer = base.open_device().unwrap();
        use crate::BlockDevice;
        writer.write_at(4095, b"xy").unwrap();
        writer.write_at(len - 1, b"z").unwrap();
        let mut source = File::open(base.path()).unwrap();
        let mut dest = fs::OpenOptions::new()
            .write(true)
            .open(copy.path())
            .unwrap();
        // Force the last-resort block scan even on hosts that support reflinks.
        let unit = sparse_unit(&dest).unwrap();
        copy_nonzero(&mut source, &mut dest, 0, len, unit, &mut vec![0; CHUNK]).unwrap();
        #[cfg(any(unix, windows))]
        {
            let written = super::super::image::allocated_bytes(copy.path()).unwrap();
            assert!(written <= 3 * 64 * 1024, "{written} bytes allocated");
        }
        let reader = copy.open_read().unwrap();
        use crate::BlockRead;
        let mut bytes = [0; 4];
        reader.read_at(4094, &mut bytes).unwrap();
        assert_eq!(&bytes, b"\0xy\0");
        reader.read_at(len - 1, &mut bytes[..1]).unwrap();
        assert_eq!(bytes[0], b'z');
    }
}
