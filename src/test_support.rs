//! Disk-backed images and helpers for testing filesystem drivers.

mod delta;
mod image;
mod snapshot;

pub mod saves;

pub use delta::ImageFork;
pub use image::{FileVolume, ImageDevice};

use crate::{BlockRead, Result};
use std::sync::atomic::{AtomicUsize, Ordering};

const CHUNK: usize = 64 * 1024;

/// Compare two sources and return the first differing byte offset. When one
/// is an exact prefix of the other, returns the length of the shorter source.
pub fn first_difference(left: &dyn BlockRead, right: &dyn BlockRead) -> Result<Option<u64>> {
    let (mut a, mut b) = (vec![0; CHUNK], vec![0; CHUNK]);
    let (left_len, right_len) = (left.size_bytes(), right.size_bytes());
    let mut at = 0;
    for len in chunks(left_len.min(right_len)) {
        left.read_at(at, &mut a[..len])?;
        right.read_at(at, &mut b[..len])?;
        if let Some(i) = a[..len].iter().zip(&b[..len]).position(|(a, b)| a != b) {
            return Ok(Some(at + i as u64));
        }
        at += len as u64;
    }
    Ok((left_len != right_len).then_some(at))
}

/// SHA-256 of every logical byte in a source, including its holes.
pub fn digest(source: &dyn BlockRead) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};

    let mut hash = Sha256::new();
    let mut buf = vec![0; CHUNK];
    let mut at = 0;
    for len in chunks(source.size_bytes()) {
        source.read_at(at, &mut buf[..len])?;
        hash.update(&buf[..len]);
        at += len as u64;
    }
    Ok(hash.finalize().into())
}

pub(super) fn chunks(mut len: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let count = len.min(CHUNK as u64);
        len -= count;
        (count != 0).then_some(count as usize)
    })
}

/// Save requests made through one test device. Direct device counting works
/// on every platform and does not require the folder interposition macro.
#[derive(Debug, Default)]
struct SaveRequests(AtomicUsize);

impl SaveRequests {
    fn record(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn count(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests;
