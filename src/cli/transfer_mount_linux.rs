//! Linux mountinfo identifies devices by major:minor, not mount-source names.
//! sysfs exposes loop backing files; compare inode identity, not path spelling.
//! Btrfs reports a synthetic ID per subvolume; /sys/fs/btrfs lists members.
//! ZFS names datasets by pool; `zpool status -P` lists each pool's vdevs, and
//! /proc/spl/kstat/zfs shows every user whether any pool is imported at all.
use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::CliError;

#[derive(Default, Debug, PartialEq)]
pub(super) struct MountState {
    pub mounted: bool,
    pub read_write: bool,
}

pub(super) fn state(image: &Path) -> Result<MountState, CliError> {
    probe(image).map_err(|err| {
        CliError::failed(format!(
        "cannot determine host mount state for {} (Linux requires readable /proc and /sys): {err}",
        image.display()
    ))
    })
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn probe(image: &Path) -> io::Result<MountState> {
    let image = fs::canonicalize(image)?;
    let metadata = fs::metadata(&image)?;
    let mut devices = HashSet::new();
    if metadata.file_type().is_block_device() {
        // Linux's dev_t layout (gnu_dev_major/gnu_dev_minor), including the
        // high bits used by large device numbers.
        collect(
            &PathBuf::from(format!("/sys/dev/block/{}", dev_id(metadata.rdev()))),
            &mut devices,
        )?;
    } else if !metadata.is_file() {
        return Err(invalid(
            "target is neither an image file nor a block device",
        ));
    }
    for device in loop_devices(
        Path::new("/sys/class/block"),
        &image,
        &metadata,
        &|path: &Path| fs::metadata(path),
    )? {
        collect(&device, &mut devices)?;
    }
    let mountinfo = fs::read_to_string("/proc/self/mountinfo")?;
    let members = if devices.is_empty() || !mountinfo.contains(" - btrfs ") {
        HashSet::new()
    } else {
        btrfs_members(Path::new("/sys/fs/btrfs"), &devices)?
    };
    // An imported pool writes its vdevs with no dataset mounted, so ask
    // whenever the module is loaded, not only when a dataset is visible.
    let dataset_visible = mountinfo.contains(" - zfs ");
    let pools = if dataset_visible || Path::new("/sys/module/zfs").try_exists()? {
        pool_membership(
            zpool_status(),
            Path::new("/proc/spl/kstat/zfs"),
            dataset_visible,
            &|vdev| {
                let vdev = fs::metadata(vdev)?;
                if vdev.file_type().is_block_device() {
                    Ok(devices.contains(&dev_id(vdev.rdev())))
                } else if vdev.is_file() {
                    Ok(metadata.is_file()
                        && metadata.dev() == vdev.dev()
                        && metadata.ino() == vdev.ino())
                } else {
                    Err(invalid("zfs vdev is neither a block device nor a file"))
                }
            },
        )?
    } else {
        HashSet::new()
    };
    mounts(&mountinfo, &devices, &members, &pools, &|source| {
        let metadata = fs::metadata(source)?;
        if !metadata.file_type().is_block_device() {
            return Err(invalid(format!(
                "btrfs source {source} is not a block device"
            )));
        }
        Ok(dev_id(metadata.rdev()))
    })
}

/// Find loop devices backed by `image`. An unrelated loop may point into a
/// directory the caller cannot stat (for example a root-owned swapfile); it
/// must not make every transfer on the host fail. Keep failing closed when a
/// failed stat could refer to the image being checked.
fn loop_devices(
    class_block: &Path,
    image: &Path,
    image_metadata: &fs::Metadata,
    metadata_for_backing: &dyn Fn(&Path) -> io::Result<fs::Metadata>,
) -> io::Result<Vec<PathBuf>> {
    loop_devices_with_reader(
        class_block,
        image,
        image_metadata,
        metadata_for_backing,
        &|path| fs::read(path),
    )
}

fn loop_devices_with_reader(
    class_block: &Path,
    image: &Path,
    image_metadata: &fs::Metadata,
    metadata_for_backing: &dyn Fn(&Path) -> io::Result<fs::Metadata>,
    read_backing: &dyn Fn(&Path) -> io::Result<Vec<u8>>,
) -> io::Result<Vec<PathBuf>> {
    let mut matches = Vec::new();
    for entry in fs::read_dir(class_block)? {
        let device = entry?.path();
        let backing = device.join("loop/backing_file");
        let bytes = match read_backing(&backing) {
            Ok(bytes) => bytes,
            Err(error)
                if error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(19) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        // sysfs appends one newline; preserve spaces and non-UTF-8 names.
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
        if bytes.is_empty() {
            continue;
        }
        let backing_path = Path::new(std::ffi::OsStr::from_bytes(bytes));
        let backing_metadata = match metadata_for_backing(backing_path) {
            Ok(metadata) => metadata,
            Err(error) if path_may_be_image(backing_path, image) => return Err(error),
            Err(_) => continue,
        };
        let same = if image_metadata.file_type().is_block_device()
            && backing_metadata.file_type().is_block_device()
        {
            image_metadata.rdev() == backing_metadata.rdev()
        } else {
            image_metadata.dev() == backing_metadata.dev()
                && image_metadata.ino() == backing_metadata.ino()
        };
        if same {
            matches.push(device);
        }
    }
    Ok(matches)
}

fn path_may_be_image(backing: &Path, image: &Path) -> bool {
    backing == image || fs::canonicalize(backing).is_ok_and(|canonical| canonical == image)
}

fn dev_id(dev: u64) -> String {
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & 0xfffff000);
    let minor = (dev & 0xff) | ((dev >> 12) & 0xffffff00);
    format!("{major}:{minor}")
}

/// Every device of each mounted Btrfs filesystem that has a target device
/// among its members; the kernel removes /sys/fs/btrfs/<fsid> at unmount.
fn btrfs_members(sysfs: &Path, devices: &HashSet<String>) -> io::Result<HashSet<String>> {
    let mut members = HashSet::new();
    for entry in fs::read_dir(sysfs)? {
        let list = entry?.path().join("devices");
        // Entries such as `features` describe the module, not a filesystem.
        if !list.try_exists()? {
            continue;
        }
        let mut ids = HashSet::new();
        for member in fs::read_dir(list)? {
            ids.insert(
                fs::read_to_string(member?.path().join("dev"))?
                    .trim()
                    .to_owned(),
            );
        }
        if !ids.is_disjoint(devices) {
            members.extend(ids);
        }
    }
    Ok(members)
}

const ZPOOL_LOCATIONS: [&str; 4] = [
    "/usr/sbin/zpool",
    "/sbin/zpool",
    "/usr/bin/zpool",
    "/bin/zpool",
];

fn trusted_zpool_paths() -> Vec<PathBuf> {
    ZPOOL_LOCATIONS.iter().map(PathBuf::from).collect()
}

fn resolve_zpool_path(candidates: &[PathBuf]) -> io::Result<PathBuf> {
    for candidate in candidates {
        if candidate.is_absolute() && fs::metadata(candidate).is_ok_and(|m| m.is_file()) {
            return Ok(candidate.clone());
        }
    }
    Err(invalid(format!(
        "cannot resolve zfs pool membership: zpool not found in trusted locations ({})",
        ZPOOL_LOCATIONS.join(", ")
    )))
}

fn zpool_status() -> io::Result<String> {
    let program = resolve_zpool_path(&trusted_zpool_paths())?;
    let output = Command::new(&program)
        .args(["status", "-P"])
        .output()
        .map_err(|err| invalid(format!("cannot resolve zfs pool membership: zpool: {err}")))?;
    if !output.status.success() {
        return Err(invalid(format!(
            "cannot resolve zfs pool membership: zpool status -P: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    String::from_utf8(output.stdout).map_err(|_| invalid("zpool status -P is not UTF-8"))
}

/// The pools holding a vdev for which `ours` holds, from `zpool status -P`.
/// `zpool` needs `/dev/zfs`, which is open to root alone unless a udev rule
/// has widened it. Without that vdev list only one answer can still be given:
/// with no pool imported, nothing can be a vdev. Any pool at all is a refusal,
/// because nothing else shows which images are outside it.
fn pool_membership(
    status: io::Result<String>,
    kstat: &Path,
    dataset_visible: bool,
    ours: &dyn Fn(&Path) -> io::Result<bool>,
) -> io::Result<HashSet<String>> {
    let refusal = match status {
        Ok(status) => return zfs_pools(&status, ours),
        Err(refusal) => refusal,
    };
    let imported = kernel_pools(kstat)
        .map_err(|err| invalid(format!("{refusal}; cannot list imported pools: {err}")))?;
    if imported.is_empty() && !dataset_visible {
        return Ok(HashSet::new());
    }
    let imported = if imported.is_empty() {
        "a mounted dataset".to_owned()
    } else {
        imported.join(", ")
    };
    Err(invalid(format!(
        "{refusal}; zfs pools are imported ({imported}) and an imported pool writes to its vdevs \
         with no dataset mounted, so showing this image is not one of them needs root, or a \
         /dev/zfs this user can open"
    )))
}

/// The pools the kernel holds, which it lists to every user: each has a
/// directory of statistics here from before its vdevs open until they close,
/// and a transient `$import` during a pool scan counts too. `arcstats` shows
/// this is the module's own listing, not an empty stand-in masking it.
fn kernel_pools(kstat: &Path) -> io::Result<Vec<String>> {
    if !kstat.join("arcstats").try_exists()? {
        return Err(invalid(format!("{} has no arcstats", kstat.display())));
    }
    let mut pools = Vec::new();
    for entry in fs::read_dir(kstat)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            pools.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    pools.sort();
    Ok(pools)
}

/// Every imported pool with a vdev for which `ours` holds; each `pool:`
/// header starts a pool, and its config rows name vdevs by absolute path.
fn zfs_pools(
    status: &str,
    ours: &dyn Fn(&Path) -> io::Result<bool>,
) -> io::Result<HashSet<String>> {
    let mut pools = HashSet::new();
    let mut pool = None;
    for line in status.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("pool:") {
            pool = Some(name.trim().to_owned());
        } else if let Some(vdev) = line
            .split_whitespace()
            .next()
            .filter(|w| w.starts_with('/'))
        {
            let pool = pool
                .as_ref()
                .ok_or_else(|| invalid("zfs vdev outside any pool"))?;
            if ours(Path::new(vdev))? {
                pools.insert(pool.clone());
            }
        }
    }
    Ok(pools)
}

fn collect(device: &Path, devices: &mut HashSet<String>) -> io::Result<()> {
    let id = fs::read_to_string(device.join("dev"))?.trim().to_owned();
    if !devices.insert(id) {
        return Ok(());
    }
    // Whole-device imports must refuse even when only a partition is mounted.
    for entry in fs::read_dir(device)? {
        let entry = entry?;
        let child = entry.path();
        if entry.file_type()?.is_dir() && child.join("partition").try_exists()? {
            collect(&child, devices)?;
        }
    }
    // Device-mapper users (for example an encrypted loop) also make the
    // underlying bytes mutable. Follow holders without revisiting cycles.
    for entry in fs::read_dir(device.join("holders"))? {
        collect(&entry?.path(), devices)?;
    }
    Ok(())
}

fn mounts(
    mountinfo: &str,
    devices: &HashSet<String>,
    members: &HashSet<String>,
    pools: &HashSet<String>,
    source_id: &dyn Fn(&str) -> io::Result<String>,
) -> io::Result<MountState> {
    if mountinfo.is_empty() {
        return Err(invalid("empty mountinfo"));
    }
    let mut state = MountState::default();
    let mut btrfs_seen = false;
    let mut zfs_seen = false;
    for line in mountinfo.lines() {
        let (mount, superblock) = line
            .split_once(" - ")
            .ok_or_else(|| invalid("malformed mountinfo separator"))?;
        let fields: Vec<_> = mount.split_whitespace().collect();
        let super_fields: Vec<_> = superblock.split_whitespace().collect();
        if fields.len() < 6 || super_fields.len() < 3 {
            return Err(invalid("malformed mountinfo fields"));
        }
        // A Btrfs mount's ID is synthetic; its source names one member.
        // A ZFS source is a dataset or snapshot whose name starts with its pool.
        let matched = match super_fields[0] {
            "btrfs" => !members.is_empty() && members.contains(&source_id(super_fields[1])?),
            "zfs" => super_fields[1]
                .split(['/', '@'])
                .next()
                .is_some_and(|pool| pools.contains(pool)),
            _ => devices.contains(fields[2]),
        };
        btrfs_seen |= matched && super_fields[0] == "btrfs";
        zfs_seen |= matched && super_fields[0] == "zfs";
        if matched {
            state.mounted = true;
            state.read_write |= fields[5].split(',').any(|o| o == "rw")
                && super_fields[2].split(',').any(|o| o == "rw");
        }
    }
    // A member of a filesystem mounted outside this mount namespace: its
    // writability is unknown here, so assume the worst.
    // The same holds for an imported pool with no dataset visible here.
    if (!members.is_empty() && !btrfs_seen) || (!pools.is_empty() && !zfs_seen) {
        state.mounted = true;
        state.read_write = true;
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestTree(PathBuf);

    impl TestTree {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "rust-fs-core-loop-probe-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(path.join("block")).unwrap();
            Self(path)
        }

        /// The stand-in for `/sys/class/block`: it holds only device
        /// directories, as sysfs does, so the image lives beside it.
        fn class_block(&self) -> PathBuf {
            self.0.join("block")
        }

        fn add_loop(&self, name: &str, backing: &Path) -> PathBuf {
            let device = self.class_block().join(name);
            let loop_dir = device.join("loop");
            fs::create_dir_all(&loop_dir).unwrap();
            fs::write(
                loop_dir.join("backing_file"),
                backing.as_os_str().as_bytes(),
            )
            .unwrap();
            device
        }
    }

    impl Drop for TestTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn unresolved(source: &str) -> io::Result<String> {
        Err(invalid(format!("unexpected source lookup {source}")))
    }

    #[test]
    fn zpool_is_resolved_from_trusted_absolute_locations_not_path() {
        use std::os::unix::fs::PermissionsExt;
        let tree = TestTree::new();
        let bin = tree.0.join("bin");
        fs::create_dir(&bin).unwrap();
        let fake = bin.join("zpool");
        let marker = tree.0.join("fake-zpool-ran");
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\necho ran > '{}'\nprintf '  pool: squat\\n'\n",
                marker.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited)))
                .unwrap();
        let old = std::env::var_os("PATH");
        std::env::set_var("PATH", path);
        let result = zpool_status();
        match old {
            Some(value) => std::env::set_var("PATH", value),
            None => std::env::remove_var("PATH"),
        }
        assert!(
            !marker.exists(),
            "zpool was resolved through PATH instead of trusted absolute locations: {result:?}"
        );
    }

    #[test]
    fn inaccessible_unrelated_loop_does_not_hide_matching_loop() {
        let tree = TestTree::new();
        let image = tree.0.join("image.raw");
        fs::write(&image, b"image").unwrap();
        let matching = tree.add_loop("loop-match", &image);
        tree.add_loop("loop-swap", Path::new("/root/private/swapfile"));
        let image_metadata = fs::metadata(&image).unwrap();

        let found = loop_devices(&tree.class_block(), &image, &image_metadata, &|path| {
            if path == image {
                Ok(fs::metadata(path)?)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "unrelated backing file is not readable",
                ))
            }
        })
        .unwrap();

        assert_eq!(found, vec![matching]);
    }

    #[test]
    fn inaccessible_backing_file_that_is_the_image_still_fails_closed() {
        let tree = TestTree::new();
        let image = tree.0.join("image.raw");
        fs::write(&image, b"image").unwrap();
        tree.add_loop("loop-match", &image);
        let image_metadata = fs::metadata(&image).unwrap();

        let error = loop_devices(&tree.class_block(), &image, &image_metadata, &|_| {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "image backing file is not readable",
            ))
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    fn matching_mount_survives_unrelated_backing_error(errno: i32) {
        let tree = TestTree::new();
        let image = tree.0.join("image.raw");
        fs::write(&image, b"image").unwrap();
        let matching = tree.add_loop("loop-match", &image);
        fs::write(matching.join("dev"), b"7:9\n").unwrap();
        fs::create_dir(matching.join("holders")).unwrap();
        let unrelated = tree.add_loop("loop-detached", Path::new("/unrelated.raw"));
        let image_metadata = fs::metadata(&image).unwrap();

        let found = loop_devices_with_reader(
            &tree.class_block(),
            &image,
            &image_metadata,
            &|path| fs::metadata(path),
            &|path| {
                if path.starts_with(&unrelated) {
                    Err(io::Error::from_raw_os_error(errno))
                } else {
                    fs::read(path)
                }
            },
        )
        .unwrap();

        assert_eq!(found, vec![matching]);
        let mut devices = HashSet::new();
        for device in found {
            collect(&device, &mut devices).unwrap();
        }
        let state = mounts(
            "31 1 7:9 / /mounted rw - ext4 /dev/loop9 rw\n",
            &devices,
            &HashSet::new(),
            &HashSet::new(),
            &unresolved,
        )
        .unwrap();
        assert_eq!(
            state,
            MountState {
                mounted: true,
                read_write: true
            }
        );
    }

    #[test]
    fn enodev_from_an_unrelated_backing_attribute_preserves_matching_mounts() {
        matching_mount_survives_unrelated_backing_error(19);
    }

    #[test]
    fn enoent_from_an_unrelated_backing_attribute_preserves_matching_mounts() {
        matching_mount_survives_unrelated_backing_error(2);
    }

    #[test]
    fn other_backing_attribute_read_errors_still_fail_closed() {
        for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidData] {
            let tree = TestTree::new();
            let image = tree.0.join("image.raw");
            fs::write(&image, b"image").unwrap();
            tree.add_loop("loop-unreadable", Path::new("/unknown.raw"));
            let error = loop_devices_with_reader(
                &tree.class_block(),
                &image,
                &fs::metadata(&image).unwrap(),
                &|path| fs::metadata(path),
                &|_| Err(io::Error::new(kind, "unreadable backing attribute")),
            )
            .unwrap_err();
            assert_eq!(error.kind(), kind);
        }
    }

    #[test]
    fn disappearing_backing_metadata_for_the_image_still_fails_closed() {
        for errno in [2, 19] {
            let tree = TestTree::new();
            let image = tree.0.join("image.raw");
            fs::write(&image, b"image").unwrap();
            tree.add_loop("loop-match", &image);
            let error = loop_devices(
                &tree.class_block(),
                &image,
                &fs::metadata(&image).unwrap(),
                &|_| Err(io::Error::from_raw_os_error(errno)),
            )
            .unwrap_err();
            assert_eq!(error.raw_os_error(), Some(errno));
        }
    }

    #[test]
    fn disappearing_matching_device_partitions_and_holders_still_fail_closed() {
        for missing in ["dev", "holders", "partition", "holder"] {
            let tree = TestTree::new();
            let image = tree.0.join("image.raw");
            fs::write(&image, b"image").unwrap();
            let matching = tree.add_loop("loop-match", &image);
            if missing != "dev" {
                fs::write(matching.join("dev"), b"7:9\n").unwrap();
            }
            if missing != "holders" {
                fs::create_dir(matching.join("holders")).unwrap();
            }
            if missing == "partition" {
                let partition = matching.join("loop-matchp1");
                fs::create_dir(&partition).unwrap();
                fs::write(partition.join("partition"), b"1\n").unwrap();
            }
            if missing == "holder" {
                fs::create_dir(matching.join("holders/dm-0")).unwrap();
            }
            let found = loop_devices(
                &tree.class_block(),
                &image,
                &fs::metadata(&image).unwrap(),
                &|path| fs::metadata(path),
            )
            .unwrap();
            assert_eq!(found, vec![matching]);
            let error = collect(&found[0], &mut HashSet::new()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "missing {missing}");
        }
    }

    #[test]
    fn missing_block_device_listing_still_fails_closed() {
        let tree = TestTree::new();
        let image = tree.0.join("image.raw");
        fs::write(&image, b"image").unwrap();
        let error = loop_devices(
            &tree.0.join("missing-block"),
            &image,
            &fs::metadata(&image).unwrap(),
            &|path| fs::metadata(path),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn mountinfo_matches_device_identity_and_both_read_only_flags() {
        let ids = HashSet::from(["7:0".to_owned()]);
        let none = HashSet::new();
        let mounts =
            |text: &str, ids: &HashSet<String>| mounts(text, ids, &none, &none, &unresolved);
        for (options, super_options, writable) in [
            ("rw,relatime", "rw", true),
            ("ro", "rw", false),
            ("rw", "ro", false),
        ] {
            // Field layout from proc_pid_mountinfo(5), including an optional
            // propagation field and an escaped mountpoint containing a space.
            let text = format!(
                "36 25 7:0 / /a\\040b {options} shared:1 - ext4 /dev/renamed {super_options}\n"
            );
            assert_eq!(
                mounts(&text, &ids).unwrap(),
                MountState {
                    mounted: true,
                    read_write: writable
                }
            );
            assert_eq!(
                mounts(&text, &HashSet::new()).unwrap(),
                MountState::default()
            );
        }
        assert!(mounts("broken", &ids).is_err());
        assert!(mounts("1 2 - ext4", &ids).is_err());
        assert!(mounts("", &ids).is_err());
        // Neither Btrfs nor ZFS refuses every block target any longer: a
        // filesystem with no target among its members is unrelated.
        assert_eq!(
            mounts("1 2 0:3 / / rw - btrfs /dev/loop0 rw", &ids).unwrap(),
            MountState::default()
        );
        assert_eq!(
            mounts("1 2 0:3 / / rw - zfs pool/ds rw", &ids).unwrap(),
            MountState::default()
        );
    }

    #[test]
    fn btrfs_mounts_match_by_member_source_not_synthetic_id() {
        let ids = HashSet::from(["7:1".to_owned()]);
        let members = HashSet::from(["7:0".to_owned(), "7:1".to_owned()]);
        let none = HashSet::new();
        let source = |source: &str| match source {
            "/dev/loop0" => Ok("7:0".to_owned()),
            "/dev/sda1" => Ok("8:1".to_owned()),
            _ => Err(invalid("gone")),
        };
        for (options, writable) in [("rw", true), ("ro", false)] {
            let text = format!("1 2 0:40 / /m {options} - btrfs /dev/loop0 rw\n");
            assert_eq!(
                mounts(&text, &ids, &members, &none, &source).unwrap(),
                MountState {
                    mounted: true,
                    read_write: writable
                }
            );
        }
        // Another Btrfs filesystem's line, while ours is mounted elsewhere.
        let other = "1 2 0:41 / /o ro - btrfs /dev/sda1 ro\n";
        assert_eq!(
            mounts(other, &ids, &members, &none, &source).unwrap(),
            MountState {
                mounted: true,
                read_write: true
            }
        );
        assert!(mounts(
            "1 2 0:42 / /g rw - btrfs /dev/gone rw\n",
            &ids,
            &members,
            &none,
            &source
        )
        .is_err());
    }

    fn refused() -> io::Result<String> {
        Err(invalid(
            "cannot resolve zfs pool membership: zpool status -P: Permission denied the ZFS utilities must be run as root.",
        ))
    }

    fn no_vdev_is_read(vdev: &Path) -> io::Result<bool> {
        panic!("{} was read with no vdev list", vdev.display())
    }

    /// The module's listing, as a kernel with these pools imported shows it.
    fn kstat_with_pools(tree: &TestTree, pools: &[&str]) -> PathBuf {
        let kstat = tree.0.join("kstat");
        fs::create_dir(&kstat).unwrap();
        fs::write(kstat.join("arcstats"), b"").unwrap();
        fs::write(kstat.join("dbgmsg"), b"").unwrap();
        for pool in pools {
            fs::create_dir(kstat.join(pool)).unwrap();
        }
        kstat
    }

    #[test]
    fn a_refusing_zpool_with_no_pool_imported_leaves_nothing_to_be_a_vdev_of() {
        let tree = TestTree::new();
        let kstat = kstat_with_pools(&tree, &[]);
        let pools = pool_membership(refused(), &kstat, false, &no_vdev_is_read).unwrap();
        assert!(pools.is_empty());
    }

    #[test]
    fn a_refusing_zpool_with_a_pool_imported_refuses_and_says_why_root_is_needed() {
        let tree = TestTree::new();
        let kstat = kstat_with_pools(&tree, &["tank", "other"]);
        let message = pool_membership(refused(), &kstat, false, &no_vdev_is_read)
            .unwrap_err()
            .to_string();
        for needle in [
            "must be run as root",
            "(other, tank)",
            "writes to its vdevs with no dataset mounted",
            "needs root",
            "/dev/zfs",
        ] {
            assert!(message.contains(needle), "{needle}: {message}");
        }
    }

    #[test]
    fn a_refusing_zpool_with_a_visible_dataset_refuses_though_no_pool_is_listed() {
        let tree = TestTree::new();
        let kstat = kstat_with_pools(&tree, &[]);
        let message = pool_membership(refused(), &kstat, true, &no_vdev_is_read)
            .unwrap_err()
            .to_string();
        assert!(message.contains("(a mounted dataset)"), "{message}");
    }

    #[test]
    fn a_refusing_zpool_refuses_when_the_kernel_listing_cannot_show_no_pool() {
        let tree = TestTree::new();
        // Absent, then present but with no sign of being the module's own.
        let kstat = tree.0.join("kstat");
        for _ in 0..2 {
            let message = pool_membership(refused(), &kstat, false, &no_vdev_is_read)
                .unwrap_err()
                .to_string();
            assert!(message.contains("must be run as root"), "{message}");
            assert!(message.contains("cannot list imported pools"), "{message}");
            fs::create_dir_all(&kstat).unwrap();
        }
    }

    #[test]
    fn a_working_zpool_is_believed_without_consulting_the_kernel_listing() {
        let tree = TestTree::new();
        let status = "  pool: tank\n\t/dev/loop0 ONLINE\n".to_owned();
        let pools =
            pool_membership(Ok(status), &tree.0.join("absent"), false, &|_| Ok(true)).unwrap();
        assert_eq!(pools, HashSet::from(["tank".to_owned()]));
    }

    #[test]
    fn zfs_mounts_match_by_pool_named_in_zpool_status() {
        // Layout from zpool-status(8) with -P, including a mirror row, a
        // second pool and the trailing errors line.
        let status = "  pool: tank\n state: ONLINE\nconfig:\n\n\tNAME            STATE     READ WRITE CKSUM\n\ttank            ONLINE       0     0     0\n\t  mirror-0      ONLINE       0     0     0\n\t    /dev/loop0p1  ONLINE     0     0     0\n\t    /dev/loop1p1  ONLINE     0     0     0\n\nerrors: No known data errors\n\n  pool: other\n state: ONLINE\nconfig:\n\n\tNAME          STATE     READ WRITE CKSUM\n\tother         ONLINE       0     0     0\n\t  /dev/sda3   ONLINE       0     0     0\n\nerrors: No known data errors\n";
        let ours = |vdev: &Path| match vdev.to_str() {
            Some("/dev/loop1p1") => Ok(true),
            Some("/dev/loop0p1" | "/dev/sda3") => Ok(false),
            _ => Err(invalid("gone")),
        };
        let pools = zfs_pools(status, &ours).unwrap();
        assert_eq!(pools, HashSet::from(["tank".to_owned()]));
        assert!(zfs_pools("\t/dev/gone ONLINE\n", &|_| Ok(true)).is_err());
        assert!(zfs_pools("  pool: tank\n\t/dev/gone ONLINE\n", &ours).is_err());
        assert!(zfs_pools("no pools available\n", &ours).unwrap().is_empty());

        let ids = HashSet::from(["7:1".to_owned()]);
        let none = HashSet::new();
        for (text, writable) in [
            ("1 2 0:50 / /t rw - zfs tank rw,xattr\n", true),
            ("1 2 0:51 / /t/ds ro - zfs tank/ds ro,xattr\n", false),
            ("1 2 0:52 / /s ro - zfs tank/ds@snap ro\n", false),
        ] {
            assert_eq!(
                mounts(text, &ids, &none, &pools, &unresolved).unwrap(),
                MountState {
                    mounted: true,
                    read_write: writable
                }
            );
        }
        // A dataset of another pool, or a pool whose name only shares a prefix.
        for text in [
            "1 2 0:53 / /o ro - zfs other/ds ro\n",
            "1 2 0:54 / /o ro - zfs tanker ro\n",
        ] {
            assert_eq!(
                mounts(text, &ids, &none, &pools, &unresolved).unwrap(),
                MountState {
                    mounted: true,
                    read_write: true
                }
            );
            assert_eq!(
                mounts(text, &ids, &none, &none, &unresolved).unwrap(),
                MountState::default()
            );
        }
    }
}
