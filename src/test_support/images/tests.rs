use super::*;
use crate::{BlockDevice, BlockRead};

pub(super) fn scratch() -> std::path::PathBuf {
    // Cargo puts this executable in the runner's build target directory.
    std::env::current_exe()
        .expect("locate the test executable")
        .parent()
        .expect("test executable has a parent directory")
        .to_owned()
}

#[test]
fn the_image_lives_until_the_last_handle_closes() {
    let volume = FileVolume::new_sparse(&scratch(), 8 << 30).unwrap();
    let path = volume.path().to_owned();
    let writer = volume.open_device().unwrap();
    let reader = volume.open_read().unwrap();
    let mut bytes = [1; 16];
    drop(volume);
    assert!(path.exists());
    reader.read_at((8 << 30) - 16, &mut bytes).unwrap();
    assert_eq!(bytes, [0; 16]);
    writer.write_at(14, b"disk").unwrap();
    writer.flush().unwrap();
    writer.flush().unwrap();
    assert_eq!(writer.save_requests(), 2);
    drop(writer);
    reader.read_at(14, &mut bytes[..4]).unwrap();
    assert_eq!(&bytes[..4], b"disk");
    drop(reader);
    assert!(!path.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn tmpfs_is_refused_before_creating_a_file() {
    let error = FileVolume::new_sparse(std::path::Path::new("/dev/shm"), 0).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("disk-backed"));
    assert!(error.to_string().contains("tmpfs"));
}

#[test]
fn snapshots_of_settled_fixtures_are_independent() {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("LICENSE");
    let right = FileVolume::snapshot_from(&scratch(), &source).unwrap();
    let left = crate::FileDevice::open(&source).unwrap();
    let reader = right.open_read().unwrap();
    assert_eq!(first_difference(&left, &reader).unwrap(), None);
    assert_eq!(digest(&left).unwrap(), digest(&reader).unwrap());
    right.open_device().unwrap().write_at(5, &[0]).unwrap();
    assert_eq!(first_difference(&left, &reader).unwrap(), Some(5));
}

#[test]
fn comparing_mutations_reports_the_first_byte_across_a_chunk_boundary() {
    let base = FileVolume::new_sparse(&scratch(), (2 << 20) + 1).unwrap();
    let writer = base.open_device().unwrap();
    writer.write_at(65534, b"abcd").unwrap();
    drop(writer);

    let left = base.open_read().unwrap();
    let right = base.fork().unwrap();
    assert_eq!(first_difference(&left, &right).unwrap(), None);
    assert_eq!(digest(&left).unwrap(), digest(&right).unwrap());
    right.write_at(65537, b"X").unwrap();
    assert_eq!(first_difference(&left, &right).unwrap(), Some(65537));
    assert_ne!(digest(&left).unwrap(), digest(&right).unwrap());
    let short = FileVolume::new_sparse(&scratch(), 0).unwrap();
    assert_eq!(
        first_difference(&right, &short.open_read().unwrap()).unwrap(),
        Some(0)
    );
}

#[test]
fn empty_sha256_matches_the_standard_vector() {
    let volume = FileVolume::new_sparse(&scratch(), 0).unwrap();
    assert_eq!(
        digest(&volume.open_read().unwrap()).unwrap(),
        [
            0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f,
            0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b,
            0x78, 0x52, 0xb8, 0x55,
        ],
    );
}

#[test]
fn forks_spill_only_changed_pages_and_keep_zero_overrides() {
    let length = (8 << 30) + 17;
    let base = FileVolume::new_sparse(&scratch(), length).unwrap();
    let writer = base.open_device().unwrap();
    writer.write_at(4094, b"abcd").unwrap();
    writer.write_at(length - 17, &[9; 17]).unwrap();
    drop(writer);

    let fork = base.fork().unwrap();
    let clean = base.fork().unwrap();
    fork.write_at(4095, b"\0\0X").unwrap();
    fork.write_at(4097, b"YZ").unwrap();
    let mut bytes = [0; 5];
    fork.read_at(4094, &mut bytes).unwrap();
    assert_eq!(&bytes, b"a\0\0YZ");
    clean.read_at(4094, &mut bytes).unwrap();
    assert_eq!(&bytes, b"abcd\0");

    for page in 2..258 {
        fork.write_at(page * 4096 + 127, &[3]).unwrap();
    }
    fork.write_at(length - 17, &[0; 17]).unwrap();
    fork.write_at(length - 4, &[8; 3]).unwrap();
    fork.write_at(length - 3, &[0; 2]).unwrap();
    let mut tail = [0; 17];
    fork.read_at(length - 17, &mut tail).unwrap();
    assert_eq!(tail, [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0]);
    clean.read_at(length - 17, &mut tail).unwrap();
    assert_eq!(tail, [9; 17]);
    assert!(fork.write_at(length - 1, &[1, 2]).is_err());
    fork.flush().unwrap();
    assert_eq!(fork.save_requests(), 1);
    fork.assert_storage_bounds(258);
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
crate::count_saves!();

#[cfg(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn only_durable_handles_forward_flush_to_the_filesystem() {
    let volume = FileVolume::new_sparse(&scratch(), 4096).unwrap();
    let saves = crate::test_support::saves::Saves::in_folder(volume.path().parent().unwrap());
    let buffered = volume.open_device().unwrap();
    buffered.flush().unwrap();
    saves.expect::<&str>(&[]);
    let durable = volume.open_durable_device().unwrap();
    durable.flush().unwrap();
    saves.expect(&["disk.img"]);
    assert_eq!(buffered.save_requests(), 1);
    assert_eq!(durable.save_requests(), 1);
}

#[test]
fn managed_forks_exclude_writers_until_the_last_fork_drops() {
    let volume = FileVolume::new_sparse(&scratch(), 4096).unwrap();
    let writer = volume.open_device().unwrap();
    assert!(
        volume.fork().is_err(),
        "an existing writer must prevent freezing"
    );
    writer.write_at(0, b"base").unwrap();
    drop(writer);

    let one = volume.fork().unwrap();
    let two = volume.clone().fork().unwrap();
    drop(one);
    assert!(volume.clone().open_device().is_err());
    assert!(volume.open_durable_device().is_err());
    let mut bytes = [0; 4];
    two.read_at(0, &mut bytes).unwrap();
    assert_eq!(&bytes, b"base");
    drop(two);
    assert!(volume.open_device().is_ok());
}

#[test]
fn an_existing_fixture_can_be_forked_without_copying_or_adopting_it() {
    let volume = FileVolume::new_sparse(&scratch(), 64 << 20).unwrap();
    let writer = volume.open_device().unwrap();
    writer.write_at(127, b"fixture").unwrap();
    drop(writer);

    let case = ImageFork::open(&scratch(), volume.path()).unwrap();
    case.write_at(127, b"patched").unwrap();
    let mut bytes = [0; 7];
    case.read_at(127, &mut bytes).unwrap();
    assert_eq!(&bytes, b"patched");
    drop(case);
    volume
        .open_read()
        .unwrap()
        .read_at(127, &mut bytes)
        .unwrap();
    assert_eq!(&bytes, b"fixture");
}

#[test]
fn unwinding_closes_handles_before_removing_the_image() {
    let volume = FileVolume::new_sparse(&scratch(), 4096).unwrap();
    let path = volume.path().to_owned();
    assert!(std::panic::catch_unwind(move || {
        let _reader = volume.open_read().unwrap();
        let _writer = volume.open_device().unwrap();
        drop(volume);
        panic!("test unwind");
    })
    .is_err());
    assert!(!path.exists());
    assert!(!path.parent().unwrap().exists());
}

#[cfg(windows)]
#[test]
fn cleanup_failure_names_a_windows_handle_that_blocks_deletion() {
    use std::os::windows::fs::OpenOptionsExt;
    let volume = FileVolume::new_sparse(&scratch(), 4096).unwrap();
    let path = volume.path().to_owned();
    let blocking = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&path)
        .unwrap();
    let error = std::panic::catch_unwind(move || drop(volume)).unwrap_err();
    assert!(error
        .downcast_ref::<String>()
        .unwrap()
        .contains(&*path.parent().unwrap().to_string_lossy()));
    drop(blocking);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn managed_handles_share_a_fixed_image_length() {
    let image = FileVolume::new_sparse(&scratch(), 4096).unwrap();
    let reader = image.open_read().unwrap();
    let writer = image.open_device().unwrap();
    let second = image.open_durable_device().unwrap();

    assert!(
        writer.set_len(8192).is_err(),
        "managed growth must be refused"
    );
    assert!(second.set_len(1).is_err(), "managed shrink must be refused");
    assert!(!writer.can_grow());
    assert!(!second.can_grow());
    assert!(writer.write_at(4096, &[1]).is_err());
    second.write_at(4095, &[2]).unwrap();
    let mut last = [0];
    reader.read_at(4095, &mut last).unwrap();
    assert_eq!(last, [2]);
    assert_eq!(reader.size_bytes(), 4096);
    assert_eq!(writer.size_bytes(), 4096);
    assert_eq!(second.size_bytes(), 4096);
    assert_eq!(std::fs::metadata(image.path()).unwrap().len(), 4096);
}
