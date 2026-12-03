//! Test helpers for filesystem drivers.

pub mod saves;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod images;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub use images::{digest, first_difference, FileVolume, ImageDevice, ImageFork};
