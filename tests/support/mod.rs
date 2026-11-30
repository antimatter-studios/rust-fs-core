//! Helpers shared by multiple integration suites.

#[cfg(all(unix, feature = "cli"))]
pub mod fork_holder;
#[cfg(target_os = "macos")]
pub mod hdiutil_attachment;
#[cfg(unix)]
pub mod image_create;
#[cfg(unix)]
pub mod image_detach;
