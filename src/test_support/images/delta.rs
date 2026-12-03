use super::{image::verified_root, FileVolume, ImageDevice, SaveRequests};
use crate::{BlockDevice, BlockRead, Error, FileDevice, Result};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const PAGE: usize = 4096;
const PAGES_PER_CASE: usize = 16;
const PAGES_PER_PROCESS: usize = 256;
static RESIDENT_PAGES: AtomicUsize = AtomicUsize::new(0);

/// A writable, fixed-length case over a read-only disk image. Changed pages
/// occupy at most 64 KiB of payload per case and 1 MiB per process, plus one
/// small descriptor per resident page. Both the excess pages and their
/// index live in a single sparse file, created only when needed.
pub struct ImageFork {
    base: Box<dyn BlockRead>,
    root: PathBuf,
    spill_index: u64,
    state: Mutex<Delta>,
    saves: SaveRequests,
}

#[derive(Default)]
struct Delta {
    pages: Vec<MemoryPage>,
    spill: Option<ImageDevice>,
}

struct MemoryPage {
    number: u64,
    bytes: Box<[u8; PAGE]>,
    _slot: ResidentSlot,
}

// Release the reservation after dropping the payload.
struct ResidentSlot;

impl MemoryPage {
    fn try_new(number: u64, bytes: [u8; PAGE]) -> Option<Self> {
        let mut pages = RESIDENT_PAGES.load(Ordering::Relaxed);
        loop {
            if pages >= PAGES_PER_PROCESS {
                return None;
            }
            match RESIDENT_PAGES.compare_exchange_weak(
                pages,
                pages + 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => pages = actual,
            }
        }
        Some(Self {
            number,
            bytes: Box::new(bytes),
            _slot: ResidentSlot,
        })
    }
}

impl Drop for ResidentSlot {
    fn drop(&mut self) {
        RESIDENT_PAGES.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy)]
enum Location {
    Base,
    Memory(usize),
    Spill,
    Zero,
}

impl FileVolume {
    /// Start an independent case. Managed writers must close before a fork
    /// opens. This image rejects new managed writers until the last fork closes.
    /// Keep external writers off the image for the same period.
    pub fn fork(&self) -> Result<ImageFork> {
        ImageFork::new(self.root().to_owned(), self.open_frozen()?)
    }
}

fn spill_len(index: u64) -> Result<u64> {
    index
        .checked_add(index / PAGE as u64)
        .filter(|&len| i64::try_from(len).is_ok())
        .ok_or_else(oversized)
}

fn oversized() -> Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "image too large for a sparse delta index",
    )
    .into()
}

impl ImageFork {
    /// Fork an existing disk-backed regular file using `root` for spill.
    ///
    /// The caller must keep the fixture immutable for the life of every
    /// fork. Close writers beforehand and prevent native tools and other
    /// handles from writing, growing or truncating the fixture.
    pub fn open(root: &Path, fixture: &Path) -> Result<Self> {
        let root = verified_root(root)?;
        if !std::fs::metadata(fixture)?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a regular fixture file",
            )
            .into());
        }
        Self::new(root, FileDevice::open(fixture)?)
    }

    fn new(root: PathBuf, base: impl BlockRead + 'static) -> Result<Self> {
        let spill_index = base
            .size_bytes()
            .checked_next_multiple_of(PAGE as u64)
            .ok_or_else(oversized)?;
        spill_len(spill_index)?;
        Ok(Self {
            base: Box::new(base),
            root,
            spill_index,
            state: Mutex::default(),
            saves: SaveRequests::default(),
        })
    }

    /// Number of flush requests recorded by this case.
    pub fn save_requests(&self) -> usize {
        self.saves.count()
    }

    fn location(&self, state: &Delta, number: u64) -> Result<Location> {
        if let Some(slot) = state.pages.iter().position(|page| page.number == number) {
            return Ok(Location::Memory(slot));
        }
        let Some(spill) = &state.spill else {
            return Ok(Location::Base);
        };
        let mut marker = [0];
        spill.read_at(self.spill_index + number, &mut marker)?;
        match marker[0] {
            0 => Ok(Location::Base),
            1 => Ok(Location::Spill),
            2 => Ok(Location::Zero),
            _ => {
                Err(io::Error::new(io::ErrorKind::InvalidData, "invalid image delta index").into())
            }
        }
    }

    fn read_part(&self, state: &Delta, location: Location, at: u64, buf: &mut [u8]) -> Result<()> {
        match location {
            Location::Base => self.base.read_at(at, buf),
            Location::Spill => state.spill.as_ref().unwrap().read_at(at, buf),
            Location::Zero => {
                buf.fill(0);
                Ok(())
            }
            Location::Memory(slot) => {
                let start = (at % PAGE as u64) as usize;
                buf.copy_from_slice(&state.pages[slot].bytes[start..start + buf.len()]);
                Ok(())
            }
        }
    }

    fn write_part(&self, state: &mut Delta, at: u64, buf: &[u8]) -> Result<()> {
        let number = at / PAGE as u64;
        let start = number * PAGE as u64;
        let within = (at - start) as usize;
        let page_len = (self.size_bytes() - start).min(PAGE as u64) as usize;
        let location = self.location(state, number)?;
        if let Location::Memory(slot) = location {
            let page = &mut state.pages[slot].bytes[..page_len];
            if page[within..within + buf.len()] != *buf {
                let mut original = [0; PAGE];
                self.base.read_at(start, &mut original[..page_len])?;
                page[within..within + buf.len()].copy_from_slice(buf);
                if page == &original[..page_len] {
                    state.pages.swap_remove(slot);
                    if state.pages.is_empty() {
                        state.pages = Vec::new();
                    }
                }
            }
            return Ok(());
        }

        let mut page = [0; PAGE];
        self.read_part(state, location, start, &mut page[..page_len])?;
        let patch = &mut page[within..within + buf.len()];
        if patch == buf {
            return Ok(());
        }
        patch.copy_from_slice(buf);
        if matches!(location, Location::Base) && state.pages.len() < PAGES_PER_CASE {
            if let Some(page) = MemoryPage::try_new(number, page) {
                state.pages.push(page);
                return Ok(());
            }
        }

        if state.spill.is_none() {
            let spill = FileVolume::new_sparse(&self.root, spill_len(self.spill_index)?)?;
            state.spill = Some(spill.open_device()?);
        }
        let spill = state.spill.as_ref().unwrap();
        let marker = self.spill_index + number;
        if page[..page_len].iter().all(|&b| b == 0) {
            // Discard the old payload logically, including nonzero base bytes.
            spill.write_at(marker, &[2])?;
        } else if matches!(location, Location::Spill) {
            // The marker is already set. Touch only the bytes the caller changed.
            spill.write_at(at, buf)?;
        } else {
            // A new page becomes visible only after its payload was written.
            spill.write_at(start, &page[..page_len])?;
            spill.write_at(marker, &[1])?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn assert_storage_bounds(&self, written_pages: u64) {
        let state = self.state.lock().unwrap();
        assert!(state.pages.len() <= PAGES_PER_CASE);
        assert!(RESIDENT_PAGES.load(Ordering::Relaxed) <= PAGES_PER_PROCESS);
        let spill = state.spill.as_ref().expect("a delta was spilled");
        #[cfg(any(unix, windows))]
        {
            let allocated = super::image::allocated_bytes(spill.volume().path()).unwrap();
            // The first writes share one index block. The far-away tail uses
            // another, and can write one partial payload block.
            let overhead = if cfg!(windows) {
                4 * 65536
            } else {
                3 * PAGE as u64
            };
            assert!(
                allocated <= written_pages * PAGE as u64 + overhead,
                "{allocated} bytes"
            );
        }
        #[cfg(not(any(unix, windows)))]
        let _ = (spill, written_pages);
    }
}

impl BlockRead for ImageFork {
    fn read_at(&self, mut offset: u64, mut buf: &mut [u8]) -> Result<()> {
        let size = self.size_bytes();
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > size)
        {
            return Err(Error::ShortRead {
                offset,
                want: buf.len(),
                got: 0,
            });
        }
        let state = self.state.lock().unwrap();
        if state.pages.is_empty() && state.spill.is_none() {
            return self.base.read_at(offset, buf);
        }
        while !buf.is_empty() {
            let count = buf.len().min(PAGE - (offset % PAGE as u64) as usize);
            let location = self.location(&state, offset / PAGE as u64)?;
            self.read_part(&state, location, offset, &mut buf[..count])?;
            offset += count as u64;
            buf = &mut buf[count..];
        }
        Ok(())
    }

    fn size_bytes(&self) -> u64 {
        self.base.size_bytes()
    }
}

impl BlockDevice for ImageFork {
    fn write_at(&self, mut offset: u64, mut buf: &[u8]) -> Result<()> {
        let size = self.size_bytes();
        let end = offset.checked_add(buf.len() as u64);
        if end.is_none_or(|end| end > size) {
            return Err(Error::OutOfBounds {
                offset,
                len: buf.len() as u64,
                size,
            });
        }
        let mut state = self.state.lock().unwrap();
        while !buf.is_empty() {
            let count = buf.len().min(PAGE - (offset % PAGE as u64) as usize);
            self.write_part(&mut state, offset, &buf[..count])?;
            offset += count as u64;
            buf = &buf[count..];
        }
        Ok(())
    }

    fn flush(&self) -> Result<()> {
        let _state = self.state.lock().unwrap();
        self.saves.record();
        Ok(())
    }

    fn is_writable(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static RESIDENT_TEST: Mutex<()> = Mutex::new(());

    #[test]
    fn restoring_a_resident_page_releases_its_slot_immediately() {
        let _serial = RESIDENT_TEST.lock().unwrap();
        let volume = FileVolume::new_sparse(&super::super::tests::scratch(), 64 << 20).unwrap();
        let writer = volume.open_device().unwrap();
        writer.write_at(123, b"base").unwrap();
        drop(writer);
        let fork = volume.fork().unwrap();
        fork.write_at(122, b"Xtest").unwrap();
        assert_eq!(fork.state.lock().unwrap().pages.len(), 1);
        fork.write_at(124, b"ase").unwrap();
        assert_eq!(fork.state.lock().unwrap().pages.len(), 1);
        fork.write_at(122, b"\0b").unwrap();
        assert!(fork.state.lock().unwrap().pages.is_empty());
    }

    #[test]
    fn resident_pages_are_limited_across_forks_and_released_on_drop() {
        let _serial = RESIDENT_TEST.lock().unwrap();
        let volume = FileVolume::new_sparse(&super::super::tests::scratch(), 64 << 20).unwrap();
        let count = PAGES_PER_PROCESS / PAGES_PER_CASE + 1;
        let start = std::sync::Barrier::new(count);
        let forks = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..count)
                .map(|case| {
                    let volume = &volume;
                    let start = &start;
                    scope.spawn(move || {
                        start.wait();
                        let fork = volume.fork().unwrap();
                        let expected = [case as u8 + 1];
                        for page in 0..PAGES_PER_CASE {
                            fork.write_at((page * PAGE) as u64, &expected).unwrap();
                        }
                        let mut observed = [0];
                        fork.read_at(0, &mut observed).unwrap();
                        assert_eq!(observed, expected);
                        fork
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        let resident: usize = forks
            .iter()
            .map(|f| f.state.lock().unwrap().pages.len())
            .sum();
        assert!(resident <= PAGES_PER_PROCESS);
        assert!(forks
            .iter()
            .any(|f| f.state.lock().unwrap().spill.is_some()));
        drop(forks);
        let fresh = volume.fork().unwrap();
        fresh.write_at(0, &[1]).unwrap();
        assert_eq!(fresh.state.lock().unwrap().pages.len(), 1);
    }
}
