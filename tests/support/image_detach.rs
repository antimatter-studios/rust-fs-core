//! Support for DiskImages tests: detach by node, and an owned attachment
//! that detaches on drop. Each test crate includes this file and uses a subset.
#![allow(dead_code)]
use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// Detach attempts before a busy node is reported as still attached.
// A freshly mounted volume can stay busy for seconds, not milliseconds. The
// six attempts this used to make waited about 3 s in all (1.2 s of it before
// `-force`), and on the macOS merge queue a passing test then failed in its
// own cleanup with `hdiutil: couldn't eject "disk5" - Resource busy` (#625,
// run 48852462399, which ran that six-attempt helper). Twelve attempts with
// the same growing backoff wait about 15 s, and `-force` still starts at the
// fourth. Spotlight indexing the new volume is the likely holder but was
// never observed; a detach still busy after the last attempt now names its
// holder (`HOLDER_PROBES`), so the next failure says, rather than this guess.
const ATTEMPTS: u32 = 12;
const PLAIN_ATTEMPTS: u32 = 3;
const INFO_RECHECKS: u32 = 2;
const CLEANUP_RECHECKS: u32 = 3;
const RECHECK_DELAY: Duration = Duration::from_millis(100);

/// What asks who holds a volume that stays busy: each command runs with the
/// volume's mount points appended, and its output goes into the failure. The
/// last busy attempt runs them, so a failed detach names its holder (#625)
/// instead of leaving the cause to a guess. `lsof` runs through `sudo -n`
/// because Spotlight's `mds`/`mds_stores` are root processes that a plain
/// `lsof` does not show; where `sudo` needs a password, that is reported too.
/// Off macOS there is no real `hdiutil`, and the stand-in tests pass their own.
#[cfg(target_os = "macos")]
pub const HOLDER_PROBES: &[&[&str]] = &[
    &[
        "/usr/bin/sudo",
        "-n",
        "/usr/sbin/lsof",
        "-w",
        "+c",
        "0",
        "--",
    ],
    &["/usr/bin/mdutil", "-s"],
];
#[cfg(not(target_os = "macos"))]
pub const HOLDER_PROBES: &[&[&str]] = &[];

/// Detach when the listing confirms ownership of the target.
pub fn detach(program: &OsStr, image: &Path, target: &OsStr) -> Result<(), String> {
    detach_checked(program, image, target, None, HOLDER_PROBES)
}

/// [`detach`], asking `probes` who holds the volume when it stays busy.
pub fn detach_probed(
    program: &OsStr,
    image: &Path,
    target: &OsStr,
    probes: &[&[&str]],
) -> Result<(), String> {
    detach_checked(program, image, target, None, probes)
}

/// When a recent attach returned the node, allow for a delayed listing.
fn detach_checked(
    program: &OsStr,
    image: &Path,
    target: &OsStr,
    mut unconfirmed_node: Option<&str>,
    probes: &[&[&str]],
) -> Result<(), String> {
    let started = Instant::now();
    let mut info_rechecks = INFO_RECHECKS;
    for attempt in 1..=ATTEMPTS {
        // The mount points the last listing named for this image, for the probes.
        let mut mounts;
        loop {
            let listing = info(program)?;
            mounts = mounts_of(&listing, image);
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
        let busy = stderr.to_ascii_lowercase().contains("resource busy");
        if !busy {
            return Err(stderr);
        }
        if attempt == ATTEMPTS {
            // Still busy after every attempt: say how long that was and who
            // holds the volume now, while it is still held.
            return Err(format!(
                "{}\nstill busy after {ATTEMPTS} attempts over {:.1} s \
                 (-force from attempt {}); holders of {}:\n{}",
                stderr.trim_end(),
                started.elapsed().as_secs_f64(),
                PLAIN_ATTEMPTS + 1,
                Path::new(target).display(),
                holders(probes, &mounts),
            ));
        }
        std::thread::sleep(Duration::from_millis(200 * u64::from(attempt)));
    }
    unreachable!("the loop returns on its last attempt")
}

/// The mount points `listing` names for `image`, in listing order.
fn mounts_of(listing: &str, image: &Path) -> Vec<String> {
    listing
        .split("================================================")
        .find(|section| {
            section.lines().any(|line| {
                line.strip_prefix("image-path")
                    .and_then(|field| field.split_once(": "))
                    .is_some_and(|(_, path)| Path::new(path.trim()) == image)
            })
        })
        .into_iter()
        .flat_map(|section| section.lines())
        .filter(|line| line.starts_with("/dev/disk"))
        .filter_map(|line| line.split('\t').nth(2))
        .map(str::trim)
        .filter(|mount| !mount.is_empty())
        .map(str::to_owned)
        .collect()
}

/// What each probe says about `mounts`, one block per probe. A probe that
/// cannot run, or exits non-zero, is reported with what it printed: `lsof`
/// exits 1 when nothing has a file open there, and that is an answer too.
fn holders(probes: &[&[&str]], mounts: &[String]) -> String {
    if probes.is_empty() {
        return "  (no holder probes on this platform)".to_owned();
    }
    if mounts.is_empty() {
        return "  (the listing named no mount point to probe)".to_owned();
    }
    let mut report = String::new();
    for probe in probes {
        let Some((program, args)) = probe.split_first() else {
            continue;
        };
        let line = format!("$ {} {}", probe.join(" "), mounts.join(" "));
        let text = match Command::new(program).args(args).args(mounts).output() {
            Ok(output) => format!(
                "{line} (exit {})\n{}{}",
                output
                    .status
                    .code()
                    .map_or_else(|| "signal".to_owned(), |code| code.to_string()),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            ),
            Err(error) => format!("{line}: could not run: {error}\n"),
        };
        report.push_str(&text);
        if !report.ends_with('\n') {
            report.push('\n');
        }
    }
    report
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
    detach_attached_probed(program, image, device, mount, HOLDER_PROBES)
}

/// [`detach_attached`], asking `probes` who holds the volume when it stays busy.
pub fn detach_attached_probed(
    program: &OsStr,
    image: &Path,
    device: Option<&str>,
    mount: &OsStr,
    probes: &[&[&str]],
) -> Result<(), String> {
    let Some(node) = device else {
        return detach_checked(program, image, mount, None, probes);
    };
    if !node.strip_prefix("/dev/disk").is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    }) {
        return Err(format!("invalid whole-disk device from attach: {node}"));
    }
    detach_checked(program, image, OsStr::new(node), Some(node), probes)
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
