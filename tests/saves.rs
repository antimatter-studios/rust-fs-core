//! The shared save counter, used from its own source so that this program needs no cargo
//! feature. See `src/test_support/saves.rs`.

#[cfg(any(
    feature = "cli",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
#[path = "../src/test_support/saves.rs"]
pub mod shared;

#[cfg(any(
    feature = "cli",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
pub use shared::Saves;

#[cfg(any(
    feature = "cli",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
crate::count_saves!(crate::saves::shared);

/// A test about a power cut, a crash or a torn write makes its saves.
#[test]
fn no_durability_test_counts_its_saves() {
    let words = ["torn", "persist", "crash", "kill", "power"];
    let mut counting = 0;
    for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests")).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") || path.ends_with("saves.rs") {
            continue;
        }
        let mut test = String::new();
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            if let Some(rest) = line.trim_start().strip_prefix("fn ") {
                test = rest.split('(').next().unwrap().to_string();
            }
            if line.contains("Saves::in_folder(") {
                counting += 1;
                let about = words.iter().find(|word| test.contains(**word));
                assert_eq!(about, None, "{}: {test}", path.display());
            }
        }
    }
    assert!(counting > 2, "only {counting} found");
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod counted {
    use super::Saves;
    use std::fs::File;
    use std::path::PathBuf;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let name = format!("core-saves-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            std::fs::create_dir(&path).unwrap();
            Folder(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The kernel refuses to save a pipe, so failure shows that a real save was asked for.
    fn saves_are_real(why: &str) {
        let (reader, _writer) = std::io::pipe().unwrap();
        let file = File::from(std::os::fd::OwnedFd::from(reader));
        assert!(file.sync_all().is_err(), "{why}: fsync");
        assert!(file.sync_data().is_err(), "{why}: fdatasync");
    }

    #[test]
    fn names_are_noted_in_order_and_from_any_thread() {
        let folder = Folder::new("names");
        saves_are_real("before");
        let saves = Saves::in_folder(&folder.0);
        saves_are_real("while a folder is counted");
        let path = folder.0.join("b.partial");
        std::thread::spawn(move || {
            let file = File::create(&path).unwrap();
            file.sync_all().unwrap();
            std::fs::remove_file(path).unwrap();
            file.sync_data().unwrap();
        })
        .join()
        .unwrap();
        File::create(folder.0.join(".x-12-345.partial"))
            .unwrap()
            .sync_all()
            .unwrap();
        File::open(&folder.0).unwrap().sync_all().unwrap();
        saves.expect(&["b.partial", "b.partial", ".x-#-#.partial", ""]);
        saves.expect::<&str>(&[]);
        drop(saves);
        saves_are_real("after");
    }

    #[test]
    fn two_folders_do_not_see_each_other() {
        let (one, two) = (Folder::new("one"), Folder::new("two"));
        let (first, second) = (Saves::in_folder(&one.0), Saves::in_folder(&two.0));
        File::create(one.0.join("file"))
            .unwrap()
            .sync_all()
            .unwrap();
        second.expect::<&str>(&[]);
        first.expect(&["file"]);
    }

    #[test]
    #[should_panic(expected = "are counted by two tests")]
    fn a_folder_inside_a_counted_one_is_refused() {
        let folder = Folder::new("outer");
        let _outer = Saves::in_folder(&folder.0);
        let inner = folder.0.join("inner");
        std::fs::create_dir(&inner).unwrap();
        let _inner = Saves::in_folder(&inner);
    }

    #[test]
    #[should_panic(expected = "what was asked to be saved")]
    fn a_missing_save_fails_the_test() {
        let folder = Folder::new("missing");
        Saves::in_folder(&folder.0).expect(&["file"]);
    }

    #[test]
    #[should_panic(expected = "saves nobody expected")]
    fn a_save_nobody_expected_fails_the_test() {
        let folder = Folder::new("extra");
        let _saves = Saves::in_folder(&folder.0);
        File::open(&folder.0).unwrap().sync_all().unwrap();
    }

    #[test]
    fn a_device_flush_asks_for_one_save() {
        use fs_core::{BlockDevice, FileDevice};
        let folder = Folder::new("device");
        std::fs::write(folder.0.join("disk"), [0; 512]).unwrap();
        let device = FileDevice::open_rw(folder.0.join("disk")).unwrap();
        let saves = Saves::in_folder(&folder.0);
        device.flush().unwrap();
        saves.expect(&["disk"]);
    }
}
