//! Windows mounts name volumes, not image files or physical drives. A
//! volume's disk extents place it on physical drives, and an attached
//! virtual disk exposes its backing file as one of those drives. This module
//! decides the mount state from that snapshot without calling any Windows
//! API, so every host compiles and tests it. Backing files compare by file
//! identity, not path spelling, as the Unix probes do.
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::time::Instant;

#[derive(Default, Debug, PartialEq)]
pub(super) struct MountState {
    pub mounted: bool,
    pub read_write: bool,
}

/// A transfer target named in the Windows device namespace.
#[derive(Debug, PartialEq)]
pub(super) enum Device {
    /// `\\.\PhysicalDriveN`: every volume with an extent on drive N.
    Drive(u32),
    /// `\\.\C:` or `\\?\Volume{GUID}`: that volume alone, as the root path
    /// the volume APIs take (`C:\` or `\\?\Volume{GUID}\`).
    Volume(String),
}

/// One volume of the host snapshot.
#[derive(Debug)]
pub(super) struct Volume {
    /// The `\\?\Volume{GUID}\` name.
    pub name: String,
    /// Physical drive numbers holding the volume's extents.
    pub drives: Vec<u32>,
    /// Drive letters and folder mount points; empty when unmounted.
    pub mount_points: Vec<String>,
    pub read_only: bool,
}

/// An attached virtual disk: the identity of its backing file and the
/// physical drive number it is exposed as.
#[derive(Debug)]
pub(super) struct Attached<I> {
    pub backing: I,
    pub drive: u32,
}

/// The target after classification: a file by identity, a drive, or a
/// volume by its `\\?\Volume{GUID}\` name.
#[derive(Debug)]
pub(super) enum Target<'a, I> {
    File(&'a I),
    Drive(u32),
    Volume(&'a str),
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// An error from a query of a volume, with the system's code that made it. `io::Error::new`
/// drops the code, and a caller that must tell a volume that has gone from one that
/// refuses needs it.
#[derive(Debug)]
pub(super) struct Query {
    code: Option<i32>,
    text: String,
}

impl std::fmt::Display for Query {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Query {}

/// `err` as the query that failed names it, keeping the code.
pub(super) fn query_error(query: String, err: io::Error) -> io::Error {
    let code = err.raw_os_error();
    io::Error::new(
        err.kind(),
        Query {
            code,
            text: format!("{query}: {err}"),
        },
    )
}

/// Whether `err` is what a volume answers when it has gone or is not ready to be asked:
/// `ERROR_NO_SUCH_DEVICE` (433), `ERROR_DEVICE_NOT_CONNECTED` (1167),
/// `ERROR_DEV_NOT_EXIST` (55), `ERROR_NOT_READY` (21), `ERROR_INVALID_PARAMETER` (87),
/// which a volume whose virtual disk is being attached or detached answers too, and
/// `ERROR_UNRECOGNIZED_VOLUME` (1005), which a new volume answers until it is formatted.
/// A drive with no disk in it is "not ready" too, and a volume can stay without a file
/// system, so the code alone decides nothing: [`snapshot`] leaves a volume out only if a
/// fresh listing no longer names it, and one still named and still failing is an error.
/// Not "file not found" or "path not found" (2, 3): the check stays closed on them.
pub(super) fn is_volume_gone(err: &io::Error) -> bool {
    matches!(system_code(err), Some(433 | 1167 | 55 | 21 | 87 | 1005))
}

/// The system's code in `err`, raw or kept by [`query_error`].
fn system_code(err: &io::Error) -> Option<i32> {
    err.raw_os_error().or_else(|| {
        err.get_ref()
            .and_then(|inner| inner.downcast_ref::<Query>())
            .and_then(|query| query.code)
    })
}

/// How often and for how long a volume that says it is gone was asked, so that its error
/// shows whether the wait was long enough (#666).
struct Asked {
    first: Instant,
    last: Instant,
    times: usize,
}

impl Asked {
    /// `err`, the volume's last answer, with its code kept and these figures added.
    fn report(&self, err: &io::Error) -> io::Error {
        let text = format!(
            "{err} (asked {} times over {} ms, and still listed {} ms after it was first asked)",
            self.times,
            self.last.duration_since(self.first).as_millis(),
            self.first.elapsed().as_millis(),
        );
        let code = system_code(err);
        io::Error::new(err.kind(), Query { code, text })
    }
}

/// How many times a volume that says it is gone is looked for again.
pub(super) const GONE_RETRIES: usize = 3;

/// The volumes of the host, listed by `list` and asked about one by one by `ask`.
///
/// A volume can go between the listing and the question (a virtual disk detached by
/// another process): a volume that is gone cannot hold the image. So when `ask` says a
/// volume is gone, wait for the volume list to catch up and list again. A volume missing
/// from two consecutive listings is left out. A volume that reappears is asked again.
/// A volume still listed is asked again up to [`GONE_RETRIES`] times before returning
/// its error, which says how often and for how long it was asked. Errors outside the
/// gone-volume cases are returned immediately.
pub(super) fn snapshot(
    mut list: impl FnMut() -> io::Result<Vec<String>>,
    mut ask: impl FnMut(String) -> io::Result<Volume>,
    mut wait_before_relisting: impl FnMut(),
) -> io::Result<Vec<Volume>> {
    use std::collections::BTreeMap;
    let mut volumes = Vec::new();
    let mut seen = BTreeSet::new();
    let mut pending = list()?;
    seen.extend(pending.iter().cloned());
    let mut tries: BTreeMap<String, usize> = BTreeMap::new();
    let mut asked: BTreeMap<String, Asked> = BTreeMap::new();
    // The last answer of each volume still to be asked again.
    let mut answers: BTreeMap<String, io::Error> = BTreeMap::new();
    // One round for each time the volumes are listed again, so a host that keeps
    // losing volumes cannot keep this going.
    for _ in 0..=GONE_RETRIES {
        let mut gone = Vec::new();
        for name in std::mem::take(&mut pending) {
            let start = Instant::now();
            match ask(name.clone()) {
                Ok(volume) => volumes.push(volume),
                Err(err) if is_volume_gone(&err) => {
                    let count = asked.entry(name.clone()).or_insert(Asked {
                        first: start,
                        last: start,
                        times: 0,
                    });
                    count.times += 1;
                    count.last = Instant::now();
                    gone.push((name, err));
                }
                Err(err) => return Err(err),
            }
        }
        if gone.is_empty() {
            return Ok(volumes);
        }
        answers.clear();
        wait_before_relisting();
        let mut listed = list()?;
        // Two listings in a row must lack a volume before it is left out: one can be
        // taken while the volume is between two states.
        if gone.iter().any(|(name, _)| !listed.contains(name)) {
            for name in list()? {
                if !listed.contains(&name) {
                    listed.push(name);
                }
            }
        }
        for (name, err) in gone {
            if !listed.contains(&name) {
                // A volume that is not there holds no image. Should a later listing name
                // it again, it is a new volume to ask about.
                seen.remove(&name);
                continue;
            }
            let tried = tries.entry(name.clone()).or_insert(0);
            *tried += 1;
            if *tried > GONE_RETRIES {
                return Err(asked[&name].report(&err));
            }
            answers.insert(name.clone(), err);
            pending.push(name);
        }
        // A volume that appeared since the first listing is asked about too: it may be
        // where the image is.
        for name in listed {
            if seen.insert(name.clone()) {
                pending.push(name);
            }
        }
        if pending.is_empty() {
            return Ok(volumes);
        }
    }
    // The rounds are spent and these volumes are listed: they still say they are gone, or
    // were listed too late to be asked. Each could hold the image, so each is named.
    let mut code = None;
    let texts: Vec<String> = pending
        .iter()
        .map(|name| match answers.get(name) {
            Some(err) => {
                code = code.or(system_code(err));
                asked[name].report(err).to_string()
            }
            None => format!("volume {name} was first listed after the last try and never asked"),
        })
        .collect();
    let text = texts.join("; ");
    Err(io::Error::other(Query { code, text }))
}

/// Classifies a target path. `Ok(None)` is a file path, including
/// `\\?\C:\...` and `\\?\UNC\...`; a device-namespace path that is neither a
/// drive nor a volume is an error, so the probe fails closed.
pub(super) fn device(path: &str) -> io::Result<Option<Device>> {
    let normal = path.replace('/', "\\");
    let (rest, verbatim) = if let Some(rest) = normal.strip_prefix(r"\\.\") {
        (rest, false)
    } else if let Some(rest) = normal.strip_prefix(r"\\?\") {
        (rest, true)
    } else {
        return Ok(None);
    };
    let unknown = || invalid(format!("unrecognised device path {path}"));
    if let Some(number) = strip_prefix_ignore_case(rest, "PhysicalDrive") {
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(unknown());
        }
        return number
            .parse()
            .map(|number| Some(Device::Drive(number)))
            .map_err(|_| unknown());
    }
    let bytes = rest.as_bytes();
    let (root, tail) = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        (format!(r"{}:\", rest[..1].to_ascii_uppercase()), &rest[2..])
    } else if let Some(guid) = strip_prefix_ignore_case(rest, "Volume{") {
        let (guid, tail) = guid.split_once('}').ok_or_else(unknown)?;
        (format!(r"\\?\Volume{{{guid}}}\"), tail)
    } else if verbatim && strip_prefix_ignore_case(rest, r"UNC\").is_some() {
        return Ok(None);
    } else {
        return Err(unknown());
    };
    if tail.is_empty() || tail == r"\" {
        Ok(Some(Device::Volume(root)))
    } else if verbatim {
        // A verbatim path below a volume root names a file on it.
        Ok(None)
    } else {
        Err(unknown())
    }
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// Decides the mount state of `target` from the attached virtual disks and
/// the volumes. A whole drive or image is mounted when any volume with an
/// extent on it has a mount point; a volume target only by its own.
pub(super) fn decide<I: PartialEq>(
    target: Target<'_, I>,
    attached: &[Attached<I>],
    volumes: &[Volume],
) -> io::Result<MountState> {
    let drives: BTreeSet<u32> = match target {
        Target::Volume(name) => {
            let volume = volumes
                .iter()
                .find(|volume| volume.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| invalid(format!("volume {name} is not in the host volume list")))?;
            let mounted = !volume.mount_points.is_empty();
            return Ok(MountState {
                mounted,
                read_write: mounted && !volume.read_only,
            });
        }
        Target::Drive(drive) => BTreeSet::from([drive]),
        Target::File(identity) => attached
            .iter()
            .filter(|disk| disk.backing == *identity)
            .map(|disk| disk.drive)
            .collect(),
    };
    let mut state = MountState::default();
    if drives.is_empty() {
        return Ok(state);
    }
    for volume in volumes
        .iter()
        .filter(|volume| !volume.mount_points.is_empty())
    {
        // Without extents the volume could sit on the target: fail closed.
        if volume.drives.is_empty() {
            return Err(invalid(format!(
                "mounted volume {} reports no disk extents",
                volume.name
            )));
        }
        if volume.drives.iter().any(|drive| drives.contains(drive)) {
            state.mounted = true;
            state.read_write |= !volume.read_only;
        }
    }
    Ok(state)
}

/// Indices of the mounted volumes whose read-only flag can change `decide` for
/// `target`. Only those volumes are asked for [`Volume::read_only`]: a volume
/// whose flag cannot change the decision may answer that it is gone while still
/// listed without failing the check (#666). If relevance cannot be established
/// because an extent or mount point is unknown, the flag is not asked and
/// `decide` fails closed on the unknown extent as before.
pub(super) fn read_only_needed<I: PartialEq>(
    target: &Target<'_, I>,
    attached: &[Attached<I>],
    volumes: &[Volume],
) -> BTreeSet<usize> {
    let drives: BTreeSet<u32> = match target {
        Target::Volume(name) => {
            return volumes
                .iter()
                .enumerate()
                .filter(|(_, volume)| {
                    volume.name.eq_ignore_ascii_case(name) && !volume.mount_points.is_empty()
                })
                .map(|(index, _)| index)
                .collect();
        }
        Target::Drive(drive) => BTreeSet::from([*drive]),
        Target::File(identity) => attached
            .iter()
            .filter(|disk| &disk.backing == *identity)
            .map(|disk| disk.drive)
            .collect(),
    };
    if drives.is_empty() {
        return BTreeSet::new();
    }
    volumes
        .iter()
        .enumerate()
        .filter(|(_, volume)| {
            !volume.mount_points.is_empty()
                && volume.drives.iter().any(|drive| drives.contains(drive))
        })
        .map(|(index, _)| index)
        .collect()
}

/// Whether `name` is one of `wanted`, comparing Windows volume names without regard
/// to case.
pub(super) fn is_wanted(name: &str, wanted: &BTreeSet<String>) -> bool {
    wanted
        .iter()
        .any(|wanted| wanted.eq_ignore_ascii_case(name))
}

/// Ask and fill the read-only flag only for the volumes at `needed`. The query uses
/// [`snapshot`] with the same bounded retries, relisting, wait and diagnostics as the
/// main snapshot. A volume at `needed` that answers gone and is no longer listed is
/// removed from `volumes`; one that stays listed is an error. Volumes outside
/// `needed` are never asked, so an unrelated volume that answers gone cannot fail the
/// check.
pub(super) fn fill_read_only_flags(
    volumes: &mut Vec<Volume>,
    needed: &BTreeSet<usize>,
    list: impl FnMut() -> io::Result<Vec<String>>,
    mut ask: impl FnMut(&str) -> io::Result<bool>,
    wait_before_relisting: impl FnMut(),
) -> io::Result<()> {
    let wanted: BTreeSet<String> = needed
        .iter()
        .map(|&index| volumes[index].name.clone())
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let queried = snapshot(
        list,
        |name| {
            if !is_wanted(&name, &wanted) {
                return Ok(Volume {
                    name,
                    drives: Vec::new(),
                    mount_points: Vec::new(),
                    read_only: false,
                });
            }
            let read_only = ask(&name)?;
            Ok(Volume {
                name,
                drives: Vec::new(),
                mount_points: Vec::new(),
                read_only,
            })
        },
        wait_before_relisting,
    )?;
    let mut flags: BTreeMap<String, bool> = queried
        .into_iter()
        .map(|volume| (volume.name.to_ascii_lowercase(), volume.read_only))
        .collect();
    let mut index = 0usize;
    volumes.retain_mut(|volume| {
        let keep = if needed.contains(&index) {
            match flags.remove(&volume.name.to_ascii_lowercase()) {
                Some(flag) => {
                    volume.read_only = flag;
                    true
                }
                None => false,
            }
        } else {
            true
        };
        index += 1;
        keep
    });
    Ok(())
}

/// The volume serial number and file index every name of the file at `path`
/// shares, when it has more than one name.
#[cfg(windows)]
pub(super) fn shared_identity(path: &std::path::Path) -> io::Result<Option<(u32, u64)>> {
    probe::shared_identity(path)
}

/// Snapshots the host's volumes and attached virtual disks and decides the
/// mount state of `image`. Any failed query fails closed, naming the query.
#[cfg(windows)]
pub(super) fn state(image: &std::path::Path) -> Result<MountState, super::CliError> {
    probe::state(image).map_err(|err| {
        super::CliError::failed(format!(
            "cannot check Windows mounts of {}: {err}",
            image.display()
        ))
    })
}

#[cfg(windows)]
mod probe {
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::ptr::null_mut;

    use std::collections::BTreeSet;

    use super::{
        decide, device, fill_read_only_flags, is_wanted, read_only_needed, Attached, Device,
        MountState, Target, Volume,
    };

    /// A file by volume serial number and file index.
    pub(super) type Identity = (u32, u64);
    type Handle = *mut c_void;

    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const ERROR_NO_MORE_FILES: i32 = 18;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_MORE_DATA: i32 = 234;
    const ERROR_VIRTDISK_NOT_VIRTUAL_DISK: u32 = 0xC03A_0015;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES: u32 = 0x0000_0001;
    // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
    const SHARE_ALL: u32 = 7;
    const FILE_READ_ONLY_VOLUME: u32 = 0x0008_0000;
    const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
    const STORAGE_DEPENDENCY_INFO_VERSION_2: u64 = 2;
    const NAME_LENGTH: usize = 260;

    #[repr(C)]
    #[derive(Default)]
    struct FileInformation {
        attributes: u32,
        times: [u32; 6],
        volume_serial: u32,
        size_high: u32,
        size_low: u32,
        links: u32,
        index_high: u32,
        index_low: u32,
    }

    /// STORAGE_DEPENDENCY_INFO_TYPE_2.
    #[repr(C)]
    struct Dependency {
        type_flags: u32,
        provider_flags: u32,
        device_id: u32,
        vendor_id: [u8; 16],
        ancestor_level: u32,
        device_name: *const u16,
        host_volume_name: *const u16,
        dependent_volume_name: *const u16,
        dependent_volume_relative_path: *const u16,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn FindFirstVolumeW(name: *mut u16, length: u32) -> Handle;
        fn FindNextVolumeW(find: Handle, name: *mut u16, length: u32) -> i32;
        fn FindVolumeClose(find: Handle) -> i32;
        fn GetVolumePathNamesForVolumeNameW(
            volume: *const u16,
            names: *mut u16,
            length: u32,
            needed: *mut u32,
        ) -> i32;
        fn GetVolumeInformationW(
            root: *const u16,
            name: *mut u16,
            name_length: u32,
            serial: *mut u32,
            component_length: *mut u32,
            flags: *mut u32,
            file_system: *mut u16,
            file_system_length: u32,
        ) -> i32;
        fn GetVolumeNameForVolumeMountPointW(point: *const u16, name: *mut u16, length: u32)
            -> i32;
        fn DeviceIoControl(
            device: Handle,
            code: u32,
            input: *mut c_void,
            input_length: u32,
            output: *mut c_void,
            output_length: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn GetFileInformationByHandle(file: Handle, information: *mut FileInformation) -> i32;
    }

    #[link(name = "virtdisk")]
    extern "system" {
        fn GetStorageDependencyInformation(
            object: Handle,
            flags: u32,
            size: u32,
            information: *mut c_void,
            used: *mut u32,
        ) -> u32;
    }

    pub(super) fn state(image: &Path) -> io::Result<MountState> {
        match image.to_str().map(device).transpose()?.flatten() {
            Some(Device::Drive(drive)) => {
                let mut volumes = volumes_for(None)?;
                let needed = read_only_needed(&Target::<Identity>::Drive(drive), &[], &volumes);
                fill_read_only(&mut volumes, &needed)?;
                decide(Target::<Identity>::Drive(drive), &[], &volumes)
            }
            Some(Device::Volume(root)) => {
                let name = if root.starts_with(r"\\?\") {
                    root
                } else {
                    volume_name(&root)?
                };
                let mut volumes = volumes_for(Some(&BTreeSet::from([name.clone()])))?;
                let needed = read_only_needed(&Target::<Identity>::Volume(&name), &[], &volumes);
                fill_read_only(&mut volumes, &needed)?;
                decide(Target::<Identity>::Volume(&name), &[], &volumes)
            }
            None => {
                let target = identity(&open_query(image)?, image)?;
                let mut volumes = volumes_for(None)?;
                let attached = attached(&volumes)?;
                let needed = read_only_needed(&Target::File(&target), &attached, &volumes);
                fill_read_only(&mut volumes, &needed)?;
                decide(Target::File(&target), &attached, &volumes)
            }
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        std::ffi::OsStr::new(text)
            .encode_wide()
            .chain(Some(0))
            .collect()
    }

    fn until_nul(buffer: &[u16]) -> String {
        let end = buffer
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    }

    fn failed(query: String, err: io::Error) -> io::Error {
        super::query_error(query, err)
    }

    fn last_failed(query: String) -> io::Error {
        failed(query, io::Error::last_os_error())
    }

    /// A handle that answers queries only: no read or write access.
    fn open_query(path: impl AsRef<Path>) -> io::Result<File> {
        let path = path.as_ref();
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(SHARE_ALL)
            .open(path)
            .map_err(|err| failed(format!("CreateFileW {}", path.display()), err))
    }

    fn identity(file: &File, path: &Path) -> io::Result<Identity> {
        information(file, path).map(|information| information.identity())
    }

    /// The identity every name of the file at `path` shares, when it has
    /// more than one name.
    pub(super) fn shared_identity(path: &Path) -> io::Result<Option<Identity>> {
        let information = information(&open_query(path)?, path)?;
        Ok((information.links > 1).then(|| information.identity()))
    }

    impl FileInformation {
        fn identity(&self) -> Identity {
            let index = u64::from(self.index_high) << 32 | u64::from(self.index_low);
            (self.volume_serial, index)
        }
    }

    fn information(file: &File, path: &Path) -> io::Result<FileInformation> {
        let mut information = FileInformation::default();
        // SAFETY: the live File supplies a valid handle and the C-layout
        // structure is writable for the duration of the call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
            return Err(last_failed(format!(
                "GetFileInformationByHandle {}",
                path.display()
            )));
        }
        Ok(information)
    }

    fn volume_name(root: &str) -> io::Result<String> {
        let point = wide(root);
        let mut name = [0u16; NAME_LENGTH];
        // SAFETY: both buffers are NUL-terminated or sized as passed.
        if unsafe {
            GetVolumeNameForVolumeMountPointW(point.as_ptr(), name.as_mut_ptr(), NAME_LENGTH as u32)
        } == 0
        {
            return Err(last_failed(format!(
                "GetVolumeNameForVolumeMountPointW {root}"
            )));
        }
        Ok(until_nul(&name))
    }

    /// Every volume of the host, a volume that has gone in the meantime left out (see
    /// [`super::snapshot`]). When `wanted` names are given, only those volumes are
    /// queried; the others are returned as placeholders, so an unrelated volume that
    /// answers gone cannot fail a volume-targeted check.
    fn volumes_for(wanted: Option<&BTreeSet<String>>) -> io::Result<Vec<Volume>> {
        super::snapshot(
            volume_names,
            |name| {
                if wanted.is_some_and(|wanted| !is_wanted(&name, wanted)) {
                    return Ok(Volume {
                        name,
                        drives: Vec::new(),
                        mount_points: Vec::new(),
                        read_only: false,
                    });
                }
                volume(name)
            },
            wait_before_relisting,
        )
    }

    fn wait_before_relisting() {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }

    /// Ask the read-only flag only for the volumes in `needed`, through the shared
    /// snapshot retries, relisting, wait and diagnostics.
    fn fill_read_only(volumes: &mut Vec<Volume>, needed: &BTreeSet<usize>) -> io::Result<()> {
        fill_read_only_flags(
            volumes,
            needed,
            volume_names,
            |name| read_only(name),
            wait_before_relisting,
        )
    }

    fn volume_names() -> io::Result<Vec<String>> {
        let mut name = [0u16; NAME_LENGTH];
        // SAFETY: the buffer is writable for the length passed.
        let find = unsafe { FindFirstVolumeW(name.as_mut_ptr(), NAME_LENGTH as u32) };
        if find == INVALID_HANDLE_VALUE {
            return Err(last_failed("FindFirstVolumeW".to_owned()));
        }
        let mut names = Vec::new();
        let listed = loop {
            names.push(until_nul(&name));
            // SAFETY: `find` is the live search handle from FindFirstVolumeW.
            if unsafe { FindNextVolumeW(find, name.as_mut_ptr(), NAME_LENGTH as u32) } == 0 {
                let err = io::Error::last_os_error();
                break if err.raw_os_error() == Some(ERROR_NO_MORE_FILES) {
                    Ok(())
                } else {
                    Err(failed("FindNextVolumeW".to_owned(), err))
                };
            }
        };
        // SAFETY: closes the search handle exactly once.
        unsafe { FindVolumeClose(find) };
        listed?;
        Ok(names)
    }

    /// Only a mounted volume can mount a target, so only those are placed on drives.
    /// The read-only flag is filled later for the volumes that need it.
    fn volume(name: String) -> io::Result<Volume> {
        let mount_points = mount_points(&name)?;
        let drives = if mount_points.is_empty() {
            Vec::new()
        } else {
            drives(&name)?
        };
        Ok(Volume {
            name,
            drives,
            mount_points,
            read_only: false,
        })
    }

    fn mount_points(volume: &str) -> io::Result<Vec<String>> {
        let name = wide(volume);
        let mut buffer = vec![0u16; NAME_LENGTH];
        loop {
            let mut needed = 0u32;
            // SAFETY: the name is NUL-terminated and the buffer is writable
            // for the length passed.
            if unsafe {
                GetVolumePathNamesForVolumeNameW(
                    name.as_ptr(),
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    &mut needed,
                )
            } != 0
            {
                return Ok(buffer
                    .split(|&unit| unit == 0)
                    .take_while(|point| !point.is_empty())
                    .map(String::from_utf16_lossy)
                    .collect());
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_MORE_DATA) {
                return Err(failed(
                    format!("GetVolumePathNamesForVolumeNameW {volume}"),
                    err,
                ));
            }
            let grown = (needed as usize).max(buffer.len() * 2);
            buffer.resize(grown, 0);
        }
    }

    fn read_only(volume: &str) -> io::Result<bool> {
        let root = wide(volume);
        let mut flags = 0u32;
        // SAFETY: the root is NUL-terminated; every other output is null
        // with a zero length, as the API allows.
        if unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                &mut flags,
                null_mut(),
                0,
            )
        } == 0
        {
            return Err(last_failed(format!("GetVolumeInformationW {volume}")));
        }
        Ok(flags & FILE_READ_ONLY_VOLUME != 0)
    }

    /// The volume device: its `\\?\Volume{GUID}` name without the slash.
    fn volume_device(volume: &str) -> io::Result<File> {
        open_query(volume.trim_end_matches('\\'))
    }

    fn drives(volume: &str) -> io::Result<Vec<u32>> {
        let device = volume_device(volume)?;
        // VOLUME_DISK_EXTENTS: a count, then 24-byte DISK_EXTENTs from
        // offset 8, each opening with its DiskNumber.
        let mut buffer = vec![0u64; 1 + 3 * 8];
        loop {
            let mut returned = 0u32;
            // SAFETY: the u64 buffer is aligned for the structure and
            // writable for the byte length passed.
            if unsafe {
                DeviceIoControl(
                    device.as_raw_handle(),
                    IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
                    null_mut(),
                    0,
                    buffer.as_mut_ptr().cast(),
                    (buffer.len() * 8) as u32,
                    &mut returned,
                    null_mut(),
                )
            } != 0
            {
                let count = (buffer[0] as u32 as usize).min((buffer.len() - 1) / 3);
                return Ok((0..count)
                    .map(|index| buffer[1 + 3 * index] as u32)
                    .collect());
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_MORE_DATA) {
                return Err(failed(
                    format!("IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS {volume}"),
                    err,
                ));
            }
            let count = (buffer[0] as u32 as usize).max((buffer.len() - 1) / 3 * 2);
            buffer.resize(1 + 3 * count, 0);
        }
    }

    /// Every virtual disk a mounted volume sits on, by backing-file
    /// identity, exposed as each of the volume's drives.
    fn attached(volumes: &[Volume]) -> io::Result<Vec<Attached<Identity>>> {
        let mut attached = Vec::new();
        for volume in volumes
            .iter()
            .filter(|volume| !volume.mount_points.is_empty())
        {
            for backing in backing_files(&volume.name)? {
                attached.extend(
                    volume
                        .drives
                        .iter()
                        .map(|&drive| Attached { backing, drive }),
                );
            }
        }
        Ok(attached)
    }

    fn backing_files(volume: &str) -> io::Result<Vec<Identity>> {
        let device = volume_device(volume)?;
        let query = || format!("GetStorageDependencyInformation {volume}");
        let mut buffer = vec![0u64; 64];
        loop {
            // STORAGE_DEPENDENCY_INFO: Version, then NumberEntries.
            buffer[0] = STORAGE_DEPENDENCY_INFO_VERSION_2;
            let size = (buffer.len() * 8) as u32;
            let mut used = 0u32;
            // SAFETY: the u64 buffer is aligned for the structure and
            // writable for the byte length passed.
            let status = unsafe {
                GetStorageDependencyInformation(
                    device.as_raw_handle(),
                    GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES,
                    size,
                    buffer.as_mut_ptr().cast(),
                    &mut used,
                )
            };
            match status {
                0 => break,
                ERROR_VIRTDISK_NOT_VIRTUAL_DISK => return Ok(Vec::new()),
                ERROR_INSUFFICIENT_BUFFER if used > size => {
                    buffer = vec![0u64; (used as usize).div_ceil(8)];
                }
                _ => return Err(failed(query(), io::Error::from_raw_os_error(status as i32))),
            }
        }
        let capacity = (buffer.len() - 1) * 8 / std::mem::size_of::<Dependency>();
        let count = ((buffer[0] >> 32) as usize).min(capacity);
        // SAFETY: the entries start at offset 8, are aligned by the u64
        // buffer, and the count is bounded by the buffer's size.
        let entries = unsafe {
            std::slice::from_raw_parts(buffer.as_ptr().add(1).cast::<Dependency>(), count)
        };
        entries
            .iter()
            .map(|entry| {
                // SAFETY: the API points these strings into `buffer`, which
                // is alive here.
                let (host, relative) = unsafe {
                    (
                        terminated(entry.host_volume_name),
                        terminated(entry.dependent_volume_relative_path),
                    )
                };
                let (Some(host), Some(relative)) = (host, relative) else {
                    return Err(failed(
                        query(),
                        io::Error::new(io::ErrorKind::InvalidData, "a backing file has no path"),
                    ));
                };
                let separator = if host.ends_with('\\') { "" } else { "\\" };
                let backing = format!("{host}{separator}{relative}");
                identity(&open_query(&backing)?, Path::new(&backing))
            })
            .collect()
    }

    /// # Safety
    ///
    /// `text` is null or points to a live NUL-terminated UTF-16 string.
    unsafe fn terminated(text: *const u16) -> Option<String> {
        if text.is_null() {
            return None;
        }
        let mut length = 0;
        // SAFETY: the caller guarantees a NUL terminator.
        while unsafe { *text.add(length) } != 0 {
            length += 1;
        }
        // SAFETY: `length` units precede the terminator.
        Some(String::from_utf16_lossy(unsafe {
            std::slice::from_raw_parts(text, length)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(name: &str, drives: &[u32], mount_points: &[&str], read_only: bool) -> Volume {
        Volume {
            name: name.to_owned(),
            drives: drives.to_vec(),
            mount_points: mount_points
                .iter()
                .map(|point| (*point).to_owned())
                .collect(),
            read_only,
        }
    }

    const A: &str = r"\\?\Volume{0a0a0a0a-0000-0000-0000-00000000000a}\";
    const B: &str = r"\\?\Volume{0b0b0b0b-0000-0000-0000-00000000000b}\";

    #[test]
    fn device_paths_classify_drives_volumes_and_files() {
        for (path, expected) in [
            (r"\\.\PhysicalDrive3", Some(Device::Drive(3))),
            (r"\\.\physicaldrive12", Some(Device::Drive(12))),
            (r"\\?\PhysicalDrive0", Some(Device::Drive(0))),
            (r"\\.\E:", Some(Device::Volume(r"E:\".to_owned()))),
            (r"\\.\e:\", Some(Device::Volume(r"E:\".to_owned()))),
            (
                r"\\?\Volume{0a0a0a0a-0000-0000-0000-00000000000a}",
                Some(Device::Volume(A.to_owned())),
            ),
            (A, Some(Device::Volume(A.to_owned()))),
            (r"C:\images\disk.vhdx", None),
            (r"disk.img", None),
            (r"\\?\C:\images\disk.vhdx", None),
            (r"\\?\UNC\server\share\disk.vhd", None),
            (
                r"\\?\Volume{0a0a0a0a-0000-0000-0000-00000000000a}\images\disk.vhd",
                None,
            ),
            (r"\\server\share\disk.vhd", None),
            ("//./PhysicalDrive2", Some(Device::Drive(2))),
        ] {
            assert_eq!(device(path).unwrap(), expected, "{path}");
        }
        for path in [
            r"\\.\PhysicalDrive",
            r"\\.\PhysicalDrive1x",
            r"\\.\PhysicalDrive-1",
            r"\\.\HarddiskVolume3",
            r"\\.\CdRom0",
            r"\\?\GLOBALROOT\Device\Harddisk0\Partition1",
            r"\\.\C:\file",
        ] {
            assert!(device(path).is_err(), "{path} must fail closed");
        }
    }

    #[test]
    fn images_match_attached_drives_by_identity() {
        let attached = [
            Attached {
                backing: 7u64,
                drive: 2,
            },
            Attached {
                backing: 9u64,
                drive: 3,
            },
        ];
        let volumes = [
            volume(A, &[2], &[r"F:\"], false),
            volume(B, &[3], &[], false),
        ];
        assert_eq!(
            decide(Target::File(&7), &attached, &volumes).unwrap(),
            MountState {
                mounted: true,
                read_write: true
            }
        );
        // Attached but with no mounted volume, and not attached at all.
        assert_eq!(
            decide(Target::File(&9), &attached, &volumes).unwrap(),
            MountState::default()
        );
        assert_eq!(
            decide(Target::File(&8), &attached, &volumes).unwrap(),
            MountState::default()
        );
    }

    #[test]
    fn drives_combine_every_volume_and_honour_read_only() {
        let volumes = [
            volume(A, &[1], &[r"G:\"], true),
            volume(B, &[1, 4], &[r"C:\mnt\b\"], false),
        ];
        assert_eq!(
            decide(Target::<u64>::Drive(1), &[], &volumes[..1]).unwrap(),
            MountState {
                mounted: true,
                read_write: false
            }
        );
        assert_eq!(
            decide(Target::<u64>::Drive(1), &[], &volumes).unwrap(),
            MountState {
                mounted: true,
                read_write: true
            }
        );
        // A spanned volume mounts every drive it has an extent on.
        assert!(
            decide(Target::<u64>::Drive(4), &[], &volumes)
                .unwrap()
                .mounted
        );
        assert_eq!(
            decide(Target::<u64>::Drive(5), &[], &volumes).unwrap(),
            MountState::default()
        );
    }

    #[test]
    fn volumes_decide_alone_by_case_insensitive_name() {
        let volumes = [
            volume(A, &[1], &[r"G:\"], true),
            volume(B, &[1], &[], false),
        ];
        let upper = A.to_ascii_uppercase();
        assert_eq!(
            decide(Target::<u64>::Volume(&upper), &[], &volumes).unwrap(),
            MountState {
                mounted: true,
                read_write: false
            }
        );
        // A sibling volume on the same drive does not mount this one.
        assert_eq!(
            decide(Target::<u64>::Volume(B), &[], &volumes).unwrap(),
            MountState::default()
        );
    }

    #[test]
    fn unresolvable_snapshots_fail_closed() {
        let missing = r"\\?\Volume{0c0c0c0c-0000-0000-0000-00000000000c}\";
        let volumes = [volume(A, &[1], &[r"G:\"], false)];
        assert!(decide(Target::<u64>::Volume(missing), &[], &volumes).is_err());
        // A mounted volume without extents could sit on any drive.
        let unplaced = [volume(B, &[], &[r"H:\"], false)];
        let attached = [Attached {
            backing: 7u64,
            drive: 2,
        }];
        assert!(decide(Target::<u64>::Drive(1), &[], &unplaced).is_err());
        assert!(decide(Target::File(&7), &attached, &unplaced).is_err());
        // An image attached nowhere has no drive for it to sit on.
        assert_eq!(
            decide(Target::File(&8), &attached, &unplaced).unwrap(),
            MountState::default()
        );
        // An unmounted one cannot matter.
        let idle = [volume(B, &[], &[], false)];
        assert_eq!(
            decide(Target::<u64>::Drive(1), &[], &idle).unwrap(),
            MountState::default()
        );
    }

    /// Only a volume whose read-only flag can change the target's decision needs that
    /// query. Run 51209343856: an unrelated volume's read-only query answered 433 while
    /// it was still listed, and the transfer failed although that answer could not
    /// affect the target image (#666).
    #[test]
    fn unrelated_volumes_do_not_need_their_read_only_flag_asked() {
        let volumes = [
            volume(A, &[1], &[r"G:\"], true),
            volume(B, &[2], &[r"H:\"], false),
        ];
        assert_eq!(
            read_only_needed(&Target::<u64>::Volume(A), &[], &volumes),
            BTreeSet::from([0]),
            "a volume target needs only its own flag"
        );
        let siblings = [
            volume(A, &[1], &[r"G:\"], true),
            volume(B, &[1], &[r"H:\"], false),
        ];
        assert_eq!(
            read_only_needed(&Target::<u64>::Volume(A), &[], &siblings),
            BTreeSet::from([0]),
            "another volume on the same drive is not the target volume"
        );
        assert_eq!(
            read_only_needed(&Target::<u64>::Drive(1), &[], &volumes),
            BTreeSet::from([0]),
            "a drive target needs only mounted volumes on that drive"
        );
        let attached = [Attached {
            backing: 7u64,
            drive: 2,
        }];
        assert_eq!(
            read_only_needed(&Target::File(&7), &attached, &volumes),
            BTreeSet::from([1]),
            "a file target needs only volumes on its attached drives"
        );
        assert!(
            read_only_needed(&Target::File(&8), &attached, &volumes).is_empty(),
            "an image attached to no virtual disk needs no read-only answer"
        );
        let unplaced = [volume(B, &[], &[r"H:\"], false)];
        assert!(
            read_only_needed(&Target::<u64>::Drive(1), &[], &unplaced).is_empty(),
            "without extents decide fails closed before reading the flag"
        );
        let idle = [volume(A, &[], &[], false)];
        assert!(
            read_only_needed(&Target::<u64>::Volume(A), &[], &idle).is_empty(),
            "an unmounted volume needs no read-only answer"
        );
    }

    /// Windows volume names are compared without regard to case, for the wanted
    /// volume set and for filling the read-only flags.
    #[test]
    fn volume_queries_match_names_without_regard_to_case() {
        let wanted = BTreeSet::from([A.to_owned()]);
        assert!(is_wanted(&A.to_ascii_lowercase(), &wanted));
        assert!(is_wanted(A, &wanted));
        assert!(!is_wanted(B, &wanted));

        let mut volumes = vec![volume(A, &[1], &[r"G:\"], false)];
        let needed = read_only_needed(&Target::<u64>::Drive(1), &[], &volumes);
        fill_read_only_flags(
            &mut volumes,
            &needed,
            || Ok(vec![A.to_ascii_lowercase()]),
            |name| {
                assert!(name.eq_ignore_ascii_case(A), "{name}");
                Ok(true)
            },
            || {},
        )
        .unwrap();
        assert!(
            volumes[0].read_only,
            "the flag was filled by a lower-case name"
        );
    }

    /// Run 51209343856: an unrelated listed volume answered 433 to its read-only
    /// query and stayed listed, and failed a transfer it could not affect (#666).
    #[test]
    fn an_unrelated_listed_volume_that_answers_gone_on_read_only_does_not_fail_the_check() {
        let mut volumes = vec![
            volume(A, &[1], &[r"G:\"], false),
            volume(B, &[2], &[r"H:\"], false),
        ];
        let needed = read_only_needed(&Target::<u64>::Drive(1), &[], &volumes);
        let asked = std::cell::RefCell::new(Vec::new());
        fill_read_only_flags(
            &mut volumes,
            &needed,
            || Ok(vec![A.to_owned(), B.to_owned()]),
            |name| {
                asked.borrow_mut().push(name.to_owned());
                if name == B {
                    Err(query_error(format!("GetVolumeInformationW {name}"), gone()))
                } else {
                    Ok(true)
                }
            },
            || {},
        )
        .expect("an unrelated volume's read-only answer cannot fail the check");
        assert_eq!(*asked.borrow(), [A.to_owned()]);
        assert!(volumes[0].read_only, "the relevant flag is filled");
        assert!(!volumes[1].read_only, "the unrelated flag is not asked");
    }

    /// When that same gone answer comes from a volume whose flag can change the
    /// decision, it stays listed and still fails closed with the diagnostics.
    #[test]
    fn a_relevant_listed_volume_that_stays_gone_on_read_only_fails_with_diagnostics() {
        let mut volumes = vec![
            volume(A, &[1], &[r"G:\"], false),
            volume(B, &[2], &[r"H:\"], false),
        ];
        let needed = read_only_needed(&Target::<u64>::Drive(2), &[], &volumes);
        let asked_names = std::cell::RefCell::new(Vec::new());
        let error = fill_read_only_flags(
            &mut volumes,
            &needed,
            || Ok(vec![A.to_owned(), B.to_owned()]),
            |name| {
                asked_names.borrow_mut().push(name.to_owned());
                if name == B {
                    Err(query_error(format!("GetVolumeInformationW {name}"), gone()))
                } else {
                    Ok(false)
                }
            },
            || {},
        )
        .expect_err("a relevant volume that is listed and cannot be asked fails the check");
        let text = error.to_string();
        assert!(
            text.contains(&format!("GetVolumeInformationW {B}: ")),
            "{text}"
        );
        assert!(text.contains("(os error 433)"), "{text}");
        let asked_b = asked_names
            .borrow()
            .iter()
            .filter(|n| n.as_str() == B)
            .count();
        assert_eq!(asked_b, 1 + GONE_RETRIES, "{text}");
        let (times, _) = asked(&error, B);
        assert_eq!(times, asked_b, "{text}");
    }

    /// A relevant volume whose gone answer is followed by no longer being listed is
    /// left out, as in the main snapshot.
    #[test]
    fn a_relevant_volume_that_vanishes_is_left_out_of_the_read_only_snapshot() {
        let mut volumes = vec![
            volume(A, &[1], &[r"G:\"], false),
            volume(B, &[2], &[r"H:\"], false),
        ];
        let needed = read_only_needed(&Target::<u64>::Drive(2), &[], &volumes);
        let listings = std::cell::Cell::new(0usize);
        let asked_names = std::cell::RefCell::new(Vec::new());
        fill_read_only_flags(
            &mut volumes,
            &needed,
            || {
                let at = listings.get();
                listings.set(at + 1);
                Ok(if at == 0 {
                    vec![A.to_owned(), B.to_owned()]
                } else {
                    vec![A.to_owned()]
                })
            },
            |name| {
                asked_names.borrow_mut().push(name.to_owned());
                if name == B {
                    Err(query_error(format!("GetVolumeInformationW {name}"), gone()))
                } else {
                    Ok(false)
                }
            },
            || {},
        )
        .expect("a relevant volume no longer listed is left out");
        assert_eq!(volumes.len(), 1);
        assert_eq!(volumes[0].name, A);
        let asked_b = asked_names
            .borrow()
            .iter()
            .filter(|n| n.as_str() == B)
            .count();
        assert_eq!(asked_b, 1, "a vanished volume is not asked again");
    }

    /// A non-gone error on the read-only query, such as access denied, fails closed
    /// at once rather than being retried or ignored.
    #[test]
    fn a_relevant_read_only_query_error_that_is_not_gone_fails_closed() {
        let mut volumes = vec![
            volume(A, &[1], &[r"G:\"], false),
            volume(B, &[2], &[r"H:\"], false),
        ];
        let needed = read_only_needed(&Target::<u64>::Drive(2), &[], &volumes);
        let listings = std::cell::Cell::new(0usize);
        let asked_names = std::cell::RefCell::new(Vec::new());
        let error = fill_read_only_flags(
            &mut volumes,
            &needed,
            || {
                listings.set(listings.get() + 1);
                Ok(vec![A.to_owned(), B.to_owned()])
            },
            |name| {
                asked_names.borrow_mut().push(name.to_owned());
                Err(query_error(
                    format!("GetVolumeInformationW {name}"),
                    io::Error::from_raw_os_error(5),
                ))
            },
            || {},
        )
        .expect_err("a non-gone read-only error fails closed");
        assert_eq!(listings.get(), 1, "not listed again");
        assert_eq!(*asked_names.borrow(), [B.to_owned()]);
        let text = error.to_string();
        assert!(
            text.contains(&format!("GetVolumeInformationW {B}: ")),
            "{text}"
        );
        assert!(text.contains("(os error 5)"), "{text}");
    }

    fn gone() -> io::Error {
        io::Error::from_raw_os_error(433)
    }

    /// A host whose listing is `listings[n]` the nth time it is asked, and whose volumes
    /// answer from `answers`: a volume's script, one reply per question.
    struct Host {
        listings: Vec<Vec<&'static str>>,
        listed: std::cell::Cell<usize>,
        script: std::cell::RefCell<std::collections::BTreeMap<&'static str, Vec<Option<i32>>>>,
        asked: std::cell::RefCell<Vec<String>>,
    }

    impl Host {
        fn new(
            listings: Vec<Vec<&'static str>>,
            script: &[(&'static str, Vec<Option<i32>>)],
        ) -> Self {
            Host {
                listings,
                listed: std::cell::Cell::new(0),
                script: std::cell::RefCell::new(script.iter().cloned().collect()),
                asked: Default::default(),
            }
        }

        fn run(&self) -> io::Result<Vec<String>> {
            snapshot(
                || {
                    let at = self.listed.get().min(self.listings.len() - 1);
                    self.listed.set(self.listed.get() + 1);
                    Ok(self.listings[at].iter().map(|n| (*n).to_owned()).collect())
                },
                |name| {
                    self.asked.borrow_mut().push(name.clone());
                    let mut script = self.script.borrow_mut();
                    let replies = script.get_mut(name.as_str()).expect("a scripted volume");
                    let reply = if replies.len() > 1 {
                        replies.remove(0)
                    } else {
                        replies[0]
                    };
                    match reply {
                        None => Ok(volume(&name, &[1], &["E:\\"], false)),
                        Some(code) => Err(query_error(
                            format!("GetVolumeInformationW {name}"),
                            io::Error::from_raw_os_error(code),
                        )),
                    }
                },
                || {},
            )
            .map(|volumes| volumes.into_iter().map(|v| v.name).collect())
        }
    }

    #[test]
    fn a_volume_that_is_gone_and_no_longer_listed_is_left_out() {
        let host = Host::new(
            vec![vec!["a", "b", "c"], vec!["a", "c"]],
            &[("a", vec![None]), ("b", vec![Some(433)]), ("c", vec![None])],
        );
        assert_eq!(host.run().unwrap(), ["a", "c"]);
        assert_eq!(host.listed.get(), 3, "the volumes were listed twice more");
    }

    /// Dropped after two listings without it, then listed again while another volume is
    /// still being asked: it may hold the image, so it is asked again.
    #[test]
    fn a_volume_that_was_left_out_and_comes_back_is_asked_again() {
        for code in [433, 1167, 55, 21] {
            let host = Host::new(
                vec![vec!["b", "c"], vec!["c"], vec!["c"], vec!["b", "c"]],
                &[
                    ("b", vec![Some(code), None]),
                    ("c", vec![Some(code), Some(code), None]),
                ],
            );
            let mut got = host.run().unwrap();
            got.sort();
            assert_eq!(got, ["b", "c"], "{code}: b came back and is listed");
        }
    }

    #[test]
    fn one_listing_without_a_volume_does_not_leave_it_out() {
        for code in [433, 1167, 55, 21] {
            let host = Host::new(
                vec![vec!["b", "c"], vec!["c"], vec!["b", "c"]],
                &[("b", vec![Some(code), None]), ("c", vec![None])],
            );
            let mut got = host.run().unwrap();
            got.sort();
            assert_eq!(got, ["b", "c"], "{code}: only one listing lacked b");
        }
    }

    /// What real Windows runs said of a virtual disk detached in between: 55 in run
    /// 46950943978 and 21 in run 46961674049.
    #[test]
    fn a_volume_that_is_unavailable_or_not_ready_is_left_out_only_when_no_longer_listed() {
        for code in [55, 21] {
            let host = Host::new(
                vec![vec!["a", "b", "c"], vec!["a", "c"]],
                &[
                    ("a", vec![None]),
                    ("b", vec![Some(code)]),
                    ("c", vec![None]),
                ],
            );
            assert_eq!(host.run().unwrap(), ["a", "c"], "{code}");

            let host = Host::new(
                vec![vec!["a", "b"]],
                &[("a", vec![None]), ("b", vec![Some(code)])],
            );
            let error = host.run().unwrap_err();
            assert!(
                error.to_string().contains("GetVolumeInformationW b"),
                "{error}"
            );
            let asked_b = host.asked.borrow().iter().filter(|n| *n == "b").count();
            assert_eq!(
                asked_b,
                1 + GONE_RETRIES,
                "{code}: still listed is an error"
            );
        }
    }

    /// Windows answers 87 for a volume whose virtual disk is being attached or
    /// detached. Like the other gone codes, it is left out only when a second
    /// listing no longer names it, and stays an error while it is still listed.
    #[test]
    fn a_volume_that_answers_invalid_parameter_is_left_out_only_when_no_longer_listed() {
        let host = Host::new(
            vec![vec!["a", "b", "c"], vec!["a", "c"]],
            &[("a", vec![None]), ("b", vec![Some(87)]), ("c", vec![None])],
        );
        assert_eq!(host.run().unwrap(), ["a", "c"]);

        let host = Host::new(
            vec![vec!["a", "b"]],
            &[("a", vec![None]), ("b", vec![Some(87)])],
        );
        let error = host.run().unwrap_err();
        assert!(
            error.to_string().contains("GetVolumeInformationW b"),
            "{error}"
        );
        let asked_b = host.asked.borrow().iter().filter(|n| *n == "b").count();
        assert_eq!(asked_b, 1 + GONE_RETRIES, "87: still listed is an error");
    }

    #[test]
    fn a_volume_that_is_gone_once_and_answers_when_asked_again_is_kept() {
        let host = Host::new(
            vec![vec!["a", "b"]],
            &[("a", vec![None]), ("b", vec![Some(1167), None])],
        );
        assert_eq!(host.run().unwrap(), ["a", "b"]);
    }

    #[test]
    fn a_volume_that_stays_listed_and_stays_gone_is_an_error_after_a_bounded_number_of_tries() {
        let host = Host::new(
            vec![vec!["a", "b"]],
            &[("a", vec![None]), ("b", vec![Some(433)])],
        );
        let error = host.run().unwrap_err();
        assert!(is_volume_gone(&error), "{error}");
        assert!(
            error.to_string().contains("GetVolumeInformationW b"),
            "{error}"
        );
        let asked_b = host.asked.borrow().iter().filter(|n| *n == "b").count();
        assert_eq!(asked_b, 1 + GONE_RETRIES, "{:?}", host.asked.borrow());
    }

    /// The count and the milliseconds `error` gives for the volume `name`.
    fn asked(error: &io::Error, name: &str) -> (usize, u128) {
        let text = error.to_string();
        let read = || {
            let (_, rest) = text.split_once(&format!("GetVolumeInformationW {name}: "))?;
            let (_, rest) = rest.split_once("asked ")?;
            let (times, rest) = rest.split_once(" times over ")?;
            let (span, _) = rest.split_once(" ms")?;
            Some((times.parse().ok()?, span.parse().ok()?))
        };
        read().unwrap_or_else(|| {
            panic!("the error does not say how often and for how long {name} was asked: {text}")
        })
    }

    /// Run 51209343856: an unrelated volume answered 433 and stayed listed for longer than
    /// the tries, and the error did not say how long that was (#666). The check still fails.
    #[test]
    fn a_volume_that_stays_listed_fails_the_check_and_says_how_often_and_how_long_it_was_asked() {
        let wait = std::time::Duration::from_millis(20);
        let tries = std::cell::Cell::new(0);
        let start = std::time::Instant::now();
        let error = snapshot(
            || Ok(vec!["a".to_owned(), "b".to_owned()]),
            |name| {
                if name == "a" {
                    return Ok(volume(&name, &[1], &[r"G:\"], false));
                }
                tries.set(tries.get() + 1);
                Err(query_error(format!("GetVolumeInformationW {name}"), gone()))
            },
            || std::thread::sleep(wait),
        )
        .expect_err("a volume that is listed and cannot be asked fails the check");
        let whole = start.elapsed().as_millis();

        assert!(is_volume_gone(&error), "the code is kept: {error}");
        assert_eq!(tries.get(), 1 + GONE_RETRIES);
        let (times, span) = asked(&error, "b");
        assert_eq!(times, tries.get(), "{error}");
        let waited = wait.as_millis() * GONE_RETRIES as u128;
        assert!(
            (waited..=whole).contains(&span),
            "{span} ms is not between the {waited} ms waited and the {whole} ms taken: {error}"
        );
    }

    /// A volume first listed after the others is asked fewer times before the rounds are
    /// spent. It fails the check too, with its own error and its own count.
    #[test]
    fn a_volume_that_is_listed_late_and_stays_gone_fails_the_check_with_its_own_count() {
        let host = Host::new(
            vec![vec!["c"], vec!["c", "d"]],
            &[("c", vec![Some(433), None]), ("d", vec![Some(433)])],
        );
        let error = host
            .run()
            .expect_err("a volume that is listed and cannot be asked fails the check");
        let asked_d = host.asked.borrow().iter().filter(|n| *n == "d").count();
        assert_eq!(asked_d, GONE_RETRIES, "{:?}", host.asked.borrow());
        assert_eq!(asked(&error, "d").0, asked_d, "{error}");
    }

    /// Windows answers 1005 for a volume that has no file system yet, as one does between
    /// being created and being formatted (run 51280171522, #681). An unrelated volume that
    /// answers it once and then normally does not fail the check.
    #[test]
    fn a_volume_with_no_file_system_yet_is_asked_again_and_kept() {
        let host = Host::new(
            vec![vec!["a", "b"]],
            &[("a", vec![None]), ("b", vec![Some(1005), None])],
        );
        let got = host
            .run()
            .expect("a volume that answers when asked again does not fail the check");
        assert_eq!(got, ["a", "b"]);
    }

    /// A volume that never gets a file system is still listed, so it still fails the check
    /// after the tries, and one that is no longer listed is left out.
    #[test]
    fn a_volume_that_stays_without_a_file_system_fails_the_check_while_it_is_listed() {
        let host = Host::new(
            vec![vec!["a", "b"]],
            &[("a", vec![None]), ("b", vec![Some(1005)])],
        );
        let error = host
            .run()
            .expect_err("a volume that is listed and cannot be asked fails the check");
        let text = error.to_string();
        assert!(text.contains("GetVolumeInformationW b: "), "{text}");
        assert!(text.contains("(os error 1005)"), "{text}");
        let asked_b = host.asked.borrow().iter().filter(|n| *n == "b").count();
        assert_eq!(asked_b, 1 + GONE_RETRIES, "{text}");
        assert_eq!(asked(&error, "b").0, asked_b, "{text}");

        let host = Host::new(
            vec![vec!["a", "b"], vec!["a"]],
            &[("a", vec![None]), ("b", vec![Some(1005)])],
        );
        assert_eq!(host.run().unwrap(), ["a"]);
    }

    /// Every code that is asked again, and no other: each one added here widens what the
    /// check waits for.
    #[test]
    fn only_the_known_codes_are_asked_again() {
        let retried: Vec<i32> = (0..=15_999)
            .filter(|code| is_volume_gone(&io::Error::from_raw_os_error(*code)))
            .collect();
        assert_eq!(retried, [21, 55, 87, 433, 1005, 1167]);
    }

    #[test]
    fn any_other_error_stands_at_once_and_the_volumes_are_not_listed_again() {
        // 5 access denied, and 2 and 3, which do not mean the volume is gone.
        for code in [5, 2, 3, 32] {
            let host = Host::new(
                vec![vec!["a", "b"], vec!["a"]],
                &[("a", vec![None]), ("b", vec![Some(code)])],
            );
            let error = host.run().unwrap_err();
            assert!(!is_volume_gone(&error), "{code}: {error}");
            assert_eq!(host.listed.get(), 1, "{code}: listed again");
            let asked_b = host.asked.borrow().iter().filter(|n| *n == "b").count();
            assert_eq!(asked_b, 1, "{code}");
        }
    }

    #[test]
    fn a_volume_is_gone_by_the_code_whether_it_is_raw_or_kept_by_query_error() {
        assert!(is_volume_gone(&gone()));
        assert!(is_volume_gone(&io::Error::from_raw_os_error(1167)));
        assert!(is_volume_gone(&query_error("q".to_owned(), gone())));
        assert!(!is_volume_gone(&io::Error::from_raw_os_error(2)));
        assert!(!is_volume_gone(&io::Error::other("433")));
        assert!(query_error("q".to_owned(), gone())
            .to_string()
            .starts_with("q: "));
    }

    #[test]
    fn a_detached_volume_can_remain_listed_until_windows_catches_up() {
        let waits = std::cell::Cell::new(0);
        let volumes = snapshot(
            || {
                let mut names = vec![A.to_owned()];
                if waits.get() < GONE_RETRIES {
                    names.push(B.to_owned());
                }
                Ok(names)
            },
            |name| {
                if name == B {
                    return Err(query_error(
                        format!("GetVolumeInformationW {name}"),
                        io::Error::from_raw_os_error(55),
                    ));
                }
                Ok(volume(&name, &[1], &[r"G:\"], false))
            },
            || waits.set(waits.get() + 1),
        )
        .unwrap();
        assert_eq!(waits.get(), GONE_RETRIES);
        assert_eq!(volumes.len(), 1);
        assert_eq!(volumes[0].name, A);
    }

    #[test]
    fn an_error_listing_the_volumes_again_stands() {
        let calls = std::cell::Cell::new(0);
        let result = snapshot(
            || {
                calls.set(calls.get() + 1);
                if calls.get() == 1 {
                    Ok(vec!["a".to_owned()])
                } else {
                    Err(io::Error::other("FindFirstVolumeW failed"))
                }
            },
            |name| Err(query_error(name, gone())),
            || {},
        );
        assert!(result.unwrap_err().to_string().contains("FindFirstVolumeW"));
    }
}
