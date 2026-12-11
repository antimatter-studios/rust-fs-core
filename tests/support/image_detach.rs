//! Support for DiskImages tests: detach by node, and an owned attachment
//! that detaches on drop. Each test crate includes this file and uses a subset.
#![allow(dead_code)]
use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Detach attempts before a busy node is reported as still attached.
// A FRESHLY MOUNTED HFS+ VOLUME IS BUSY WHILE SPOTLIGHT INDEXES IT, which
// holds `hdiutil detach` for seconds, not milliseconds: the six attempts this
// used to make came to about 1.2 s before `-force`, and a passing test then
// failed in its own cleanup with `hdiutil: couldn't eject "disk5" - Resource
// busy` (measured on the macOS merge queue, 2026-12-11). Twelve attempts with
// the same growing backoff are about 15 s, and `-force` still starts at the
// fourth.
const ATTEMPTS: u32 = 12;
const PLAIN_ATTEMPTS: u32 = 3;
const INFO_RECHECKS: u32 = 2;
const CLEANUP_RECHECKS: u32 = 3;
const RECHECK_DELAY: Duration = Duration::from_millis(100);

/// Detach when the listing confirms ownership of the target.
pub fn detach(program: &OsStr, image: &Path, target: &OsStr) -> Result<(), String> {
    detach_checked(program, image, target, None)
}

/// When a recent attach returned the node, allow for a delayed listing.
fn detach_checked(
    program: &OsStr,
    image: &Path,
    target: &OsStr,
    mut unconfirmed_node: Option<&str>,
) -> Result<(), String> {
    let mut info_rechecks = INFO_RECHECKS;
    for attempt in 1..=ATTEMPTS {
        loop {
            let listing = info(program)?;
            if listed_on(&listing, image, target)? {
                // Now that info has shown this attachment, disappearance means
                // it has left the node. Never fall back to the receipt again.
                unconfirmed_node = None;
                break;
            }
            let Some(node) = unconfirmed_node else {
                return Ok(());
            };
            if lists_node(&listing, node) {
                // The image is absent and another entry claims this node.
                return Ok(());
            }
            if info_rechecks == 0 {
                // Attach succeeded on this node. Its listing can lag behind.
                break;
            }
            info_rechecks -= 1;
            std::thread::sleep(RECHECK_DELAY);
        }
        let mut command = Command::new(program);
        command.arg("detach");
        if attempt > PLAIN_ATTEMPTS {
            command.arg("-force");
        }
        let output = command
            .arg(target)
            .output()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if !stderr.to_ascii_lowercase().contains("resource busy") || attempt == ATTEMPTS {
            return Err(stderr);
        }
        std::thread::sleep(Duration::from_millis(200 * u64::from(attempt)));
    }
    unreachable!("the loop returns on its last attempt")
}

/// Whether any entry lists the whole node or one of its partitions.
fn lists_node(listing: &str, node: &str) -> bool {
    listing
        .lines()
        .filter(|line| line.starts_with("/dev/disk"))
        .filter_map(|line| line.split_whitespace().next())
        .filter_map(|entry| entry.strip_prefix(node))
        .any(|suffix| suffix.is_empty() || suffix.starts_with('s'))
}

/// Everything `program info` lists.
fn info(program: &OsStr) -> Result<String, String> {
    let output = Command::new(program)
        .arg("info")
        .output()
        .map_err(|error| format!("hdiutil info failed: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "hdiutil info failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| format!("hdiutil info failed: {error}"))
}

/// Whether `listing`, an `hdiutil info` text, lists `image`. `target` is what
/// the detach names: the image's whole-disk node, or a mount point of it. An
/// image listed without `target` is an error.
fn listed_on(listing: &str, image: &Path, target: &OsStr) -> Result<bool, String> {
    let Some(section) = listing
        .split("================================================")
        .find(|section| {
            section.lines().any(|line| {
                line.strip_prefix("image-path")
                    .and_then(|field| field.split_once(": "))
                    .is_some_and(|(_, path)| Path::new(path.trim()) == image)
            })
        })
    else {
        return Ok(false);
    };
    // One line per node, the whole disk first: node, content, mount point.
    let nodes: Vec<&str> = section
        .lines()
        .filter(|line| line.starts_with("/dev/disk"))
        .collect();
    let target = Path::new(target);
    let whole = nodes
        .first()
        .and_then(|line| line.split_whitespace().next());
    // `hdiutil info` may list a mount point with its symbolic links resolved.
    let resolved = std::fs::canonicalize(target).ok();
    let mounted = nodes
        .iter()
        .filter_map(|line| line.split('\t').nth(2))
        .map(|mount| Path::new(mount.trim()))
        .any(|mount| mount == target || Some(mount) == resolved.as_deref());
    if whole.map(Path::new) == Some(target) || mounted {
        return Ok(true);
    }
    Err(format!(
        "{} is no longer listed on {}; no detach run:\n{listing}",
        image.display(),
        target.display()
    ))
}

/// Detach what one attach reported: its whole-disk `device` node when attach
/// named one, otherwise the `mount` point, which detaches the same image.
/// With a known node, allow for a delayed listing before the first confirmation.
/// Recheck ownership before every retry and force only after plain attempts.
pub fn detach_attached(
    program: &OsStr,
    image: &Path,
    device: Option<&str>,
    mount: &OsStr,
) -> Result<(), String> {
    let Some(node) = device else {
        return detach(program, image, mount);
    };
    if !node.strip_prefix("/dev/disk").is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    }) {
        return Err(format!("invalid whole-disk device from attach: {node}"));
    }
    detach_checked(program, image, OsStr::new(node), Some(node))
}

/// One DiskImages attachment owned by one test. Dropping it detaches the
/// whole-disk node `hdiutil attach` reported, or the mount point when attach
/// named none, on every exit: a normal return, and a panic from an assertion.
/// Then it removes the scratch directory.
pub struct AttachedImage {
    program: std::ffi::OsString,
    root: std::path::PathBuf,
    // Set once attach has succeeded, so cleanup runs on every later exit.
    mount: Option<std::path::PathBuf>,
    image: std::path::PathBuf,
    device: Option<String>,
}

impl AttachedImage {
    /// An image that has not attached yet. Dropping it detaches nothing.
    pub fn new(program: impl Into<std::ffi::OsString>, root: std::path::PathBuf) -> Self {
        Self {
            program: program.into(),
            root,
            mount: None,
            image: Default::default(),
            device: None,
        }
    }

    /// Record a successful attach of `image`, before anything else can fail.
    /// `image` is the path `hdiutil info` lists it by.
    pub fn attached(
        &mut self,
        image: std::path::PathBuf,
        mount: std::path::PathBuf,
        device: Option<String>,
    ) {
        self.image = image;
        self.mount = Some(mount);
        self.device = device;
    }
}

impl Drop for AttachedImage {
    fn drop(&mut self) {
        if let Some(mount) = self.mount.take() {
            let device = self.device.take();
            if let Err(error) = detach_attached(
                self.program.as_os_str(),
                &self.image,
                device.as_deref(),
                mount.as_os_str(),
            ) {
                let target = device.unwrap_or_else(|| mount.display().to_string());
                let message =
                    format!("detach of {target} failed; the image stays attached: {error}");
                // A second panic during unwinding would abort before the
                // first failure reports, so report it and let that stand.
                if std::thread::panicking() {
                    eprintln!("{message}");
                    return;
                }
                panic!("{message}");
            }
        }
        for attempt in 0..=CLEANUP_RECHECKS {
            match std::fs::remove_dir_all(&self.root) {
                Ok(()) => return,
                Err(error)
                    if error.kind() == std::io::ErrorKind::ResourceBusy
                        && attempt < CLEANUP_RECHECKS =>
                {
                    std::thread::sleep(RECHECK_DELAY);
                }
                Err(error) => {
                    let message = format!("could not remove {}: {error}", self.root.display());
                    if std::thread::panicking() {
                        eprintln!("{message}");
                        return;
                    }
                    panic!("{message}");
                }
            }
        }
    }
}
