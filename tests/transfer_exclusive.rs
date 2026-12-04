//! The operating system's locks, held by another process, are the oracle.
#![cfg(feature = "cli")]

use std::fs::{self, File};
#[cfg(target_os = "linux")]
use std::io::BufRead;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use fs_core::cli::transfer::{self, Destination, FileSink, FileSource, ImageLock};
use fs_core::cli::CliError;

#[cfg(unix)]
use crate::support::fork_holder;

#[cfg(unix)]
#[test]
fn dropped_guards_release_locks_while_a_forked_child_is_alive() {
    for exclusive in [true, false] {
        let dir = Scratch::new("fork-holder");
        let guard = if exclusive {
            ImageLock::for_import(&dir.image()).unwrap()
        } else {
            ImageLock::for_export(&dir.image(), &mut Vec::new())
                .unwrap()
                .unwrap()
        };
        let child = fork_holder::ForkHolder::new();
        drop(guard);
        // A separate open description must acquire the OS lock immediately,
        // even while the child retains its inherited copy of the old one.
        let contender = File::open(dir.image()).unwrap();
        let result = contender.try_lock();
        drop(child);
        result.unwrap();
    }
}

// Keep loop attach/detach transitions out of unrelated guard assertions.
// Each child process has its own mutex and never constructs Scratch.
static HOST_STATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
struct Scratch {
    root: PathBuf,
    _host_state: std::sync::MutexGuard<'static, ()>,
}
impl Scratch {
    fn new(tag: &str) -> Self {
        let host_state = HOST_STATE.lock().unwrap_or_else(|err| err.into_inner());
        let dir = std::env::temp_dir();
        // A path the kernel reports is compared with this one.
        #[cfg(target_os = "linux")]
        let dir = dir.canonicalize().unwrap();
        let dir = dir.join(format!("transfer-lock-{}-{tag}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("image"), b"image bytes").unwrap();
        Self {
            root: dir,
            _host_state: host_state,
        }
    }
    /// The folder a mounted case's namespace holds its images in.
    #[cfg(target_os = "linux")]
    fn of(host: &mounted_loop::Host) -> Self {
        Self {
            root: host.root.clone(),
            _host_state: HOST_STATE.lock().unwrap_or_else(|err| err.into_inner()),
        }
    }
    fn image(&self) -> PathBuf {
        self.root.join("image")
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let removed = fs::remove_dir_all(&self.root);
        // A second panic would abort the run and lose the first one's message.
        if !std::thread::panicking() {
            removed.unwrap();
        }
    }
}

// Re-enter the same test in a separate process. The parent uses std's native
// whole-file locks; only the child uses the transfer guard under test.
fn child(test: &str, image: &Path) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    let test = format!("transfer_exclusive::{test}");
    cmd.args(["--exact", &test, "--nocapture"])
        .env("TRANSFER_LOCK_CHILD_IMAGE", image)
        .stdin(Stdio::null());
    cmd
}

// A sink over the image that an import must never reach: a refusal has to
// come before staging, so staging here is the defect under test.
struct Unreachable(PathBuf);
impl FileSink for Unreachable {
    fn image_path(&self) -> Option<&Path> {
        Some(&self.0)
    }
    fn stage(&mut self, _: &Path, _: bool) -> Result<(), CliError> {
        panic!("import staged into {} past its refusal", self.0.display())
    }
    fn write_at(&mut self, _: u64, _: &[u8]) -> Result<(), CliError> {
        unreachable!()
    }
    fn persist(&mut self) -> Result<(), CliError> {
        unreachable!()
    }
    fn read_at(&mut self, _: u64, _: &mut [u8]) -> Result<usize, CliError> {
        unreachable!()
    }
    fn publish(&mut self, _: bool) -> Result<bool, CliError> {
        unreachable!()
    }
    fn abort(&mut self) -> Result<(), CliError> {
        Ok(())
    }
}

// The child half of every refused import: stdin goes through the real import
// entry point, which must refuse before it stages or reads, and the refusal's
// exit code becomes the child's.
fn import_stdin_into(image: &Path) -> ! {
    let mut sink = Unreachable(image.into());
    let err = transfer::import_file(
        &mut std::io::stdin().lock(),
        Some(&mut sink),
        Path::new("imported"),
        false,
    )
    .expect_err("an import into a held or mounted image was accepted");
    eprintln!("{}", err.message);
    std::process::exit(i32::from(err.code));
}

#[test]
fn another_process_refuses_import_before_reading_its_input() {
    if let Some(image) = std::env::var_os("TRANSFER_LOCK_CHILD_IMAGE") {
        import_stdin_into(Path::new(&image));
    }
    let dir = Scratch::new("import");
    let held = File::options()
        .read(true)
        .write(true)
        .open(dir.image())
        .unwrap();
    held.lock().unwrap();
    let input_path = dir.root.join("input");
    fs::write(&input_path, b"producer bytes still unread").unwrap();
    let mut input = File::open(input_path).unwrap();
    let output = child(
        "another_process_refuses_import_before_reading_its_input",
        &dir.image(),
    )
    .stdin(Stdio::from(input.try_clone().unwrap()))
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("lock"));
    assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");
    drop(held);
    assert_eq!(
        crate::bounded::small_file(dir.image()).unwrap(),
        b"image bytes"
    );
}

#[test]
fn readers_coexist_and_exclude_a_writer_until_the_guards_drop() {
    let dir = Scratch::new("readers");
    let mut warnings = Vec::new();
    let first = ImageLock::for_export(&dir.image(), &mut warnings)
        .unwrap()
        .unwrap();
    let second = ImageLock::for_export(&dir.image(), &mut warnings)
        .unwrap()
        .unwrap();
    assert!(warnings.is_empty());
    let err = ImageLock::for_import(&dir.image()).unwrap_err();
    assert_eq!(err.code, 1);
    drop(first);
    assert!(ImageLock::for_import(&dir.image()).is_err());
    drop(second);
    let writer = ImageLock::for_import(&dir.image()).unwrap();
    assert!(ImageLock::for_import(&dir.image()).is_err());
    drop(writer);
    drop(ImageLock::for_import(&dir.image()).unwrap());
}

struct Source {
    image: PathBuf,
    reads: usize,
}
impl FileSource for Source {
    fn image_path(&self) -> Option<&Path> {
        Some(&self.image)
    }
    fn size(&self) -> u64 {
        3
    }
    fn read_at(&mut self, _: u64, buf: &mut [u8]) -> Result<usize, CliError> {
        self.reads += 1;
        buf[..3].copy_from_slice(b"abc");
        Ok(3)
    }
}

#[test]
fn export_against_another_writer_continues_and_warns_on_stderr() {
    if let Some(image) = std::env::var_os("TRANSFER_LOCK_CHILD_IMAGE") {
        let mut source = Source {
            image: image.into(),
            reads: 0,
        };
        let mut bytes = Vec::new();
        let copied = transfer::export_file(&mut source, Destination::Writer(&mut bytes)).unwrap();
        assert_eq!(bytes, b"abc");
        assert_eq!(copied.bytes, 3);
        assert_eq!(source.reads, 1);
        return;
    }
    let dir = Scratch::new("export");
    let held = File::options()
        .read(true)
        .write(true)
        .open(dir.image())
        .unwrap();
    held.lock().unwrap();
    let output = child(
        "export_against_another_writer_continues_and_warns_on_stderr",
        &dir.image(),
    )
    .output()
    .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("warning"), "{stderr}");
    assert!(stderr.contains("may be changing"), "{stderr}");
    drop(held);
}

#[test]
fn export_holds_its_shared_lock_during_source_reads() {
    struct CheckedSource(Source);
    impl FileSource for CheckedSource {
        fn image_path(&self) -> Option<&Path> {
            self.0.image_path()
        }
        fn size(&self) -> u64 {
            self.0.size()
        }
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, CliError> {
            let contender = File::options()
                .read(true)
                .write(true)
                .open(&self.0.image)
                .unwrap();
            assert!(matches!(
                contender.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            self.0.read_at(offset, buf)
        }
    }
    let dir = Scratch::new("during-read");
    let mut source = CheckedSource(Source {
        image: dir.image(),
        reads: 0,
    });
    transfer::export_file(&mut source, Destination::Writer(&mut Vec::new())).unwrap();
    drop(ImageLock::for_import(&dir.image()).unwrap());
}

#[test]
fn missing_images_fail_closed_before_export_reads() {
    let dir = Scratch::new("missing");
    let image = dir.root.join("missing");
    assert_eq!(ImageLock::for_import(&image).unwrap_err().code, 1);
    let mut source = Source { image, reads: 0 };
    assert_eq!(
        transfer::export_file(&mut source, Destination::Writer(&mut Vec::new()))
            .unwrap_err()
            .code,
        1
    );
    assert_eq!(source.reads, 0);
}

#[test]
fn contention_warning_failures_are_reported() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let dir = Scratch::new("warning");
    let held = File::options()
        .read(true)
        .write(true)
        .open(dir.image())
        .unwrap();
    held.lock().unwrap();
    assert_eq!(
        ImageLock::for_export(&dir.image(), &mut Broken)
            .unwrap_err()
            .code,
        1
    );
    drop(held);
}

#[test]
fn an_import_guard_allows_the_drivers_separate_handle_to_write() {
    let dir = Scratch::new("driver-io");
    let guard = ImageLock::for_import(&dir.image()).unwrap();
    let mut target = File::options()
        .read(true)
        .write(true)
        .open(dir.image())
        .unwrap();
    target.write_all(b"new").unwrap();
    target.sync_all().unwrap();
    assert_eq!(
        crate::bounded::small_file(dir.image()).unwrap(),
        b"newge bytes"
    );
    assert!(matches!(
        target.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(guard);
    target.try_lock().unwrap();
    drop(target);
}

#[cfg(target_os = "linux")]
#[path = "support/mounted_loop.rs"]
mod mounted_loop;

#[cfg(target_os = "linux")]
#[test]
fn host_mounted_images_and_devices_refuse_import_with_input_unread() {
    if let Some(image) = std::env::var_os("TRANSFER_LOCK_CHILD_IMAGE") {
        import_stdin_into(Path::new(&image));
    }
    let Some(mut host) = mounted_loop::enter(
        "host_mounted_images_and_devices_refuse_import_with_input_unread",
        &[mounted_loop::Need::Volume { partitioned: true }],
    ) else {
        return;
    };
    let dir = Scratch::of(&host);
    let mut volume = mounted_loop::Volume::new(&mut host);
    let alias = dir.root.join("image alias");
    fs::hard_link(dir.image(), &alias).unwrap();
    for readonly in [false, true] {
        volume.remount(readonly);
        for image in [&dir.image(), &volume.device, &alias] {
            let input_path = dir.root.join("input");
            fs::write(&input_path, b"producer bytes still unread").unwrap();
            let mut input = File::open(input_path).unwrap();
            let output = child(
                "host_mounted_images_and_devices_refuse_import_with_input_unread",
                image,
            )
            .stdin(Stdio::from(input.try_clone().unwrap()))
            .output()
            .unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("mounted"));
            assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");
        }
    }
    volume.unmount();
    drop(ImageLock::for_import(&dir.image()).unwrap());
    drop(ImageLock::for_import(&volume.device).unwrap());
}

#[cfg(target_os = "linux")]
#[test]
fn host_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not() {
    if let Some(image) = std::env::var_os("TRANSFER_LOCK_CHILD_IMAGE") {
        let mut source = Source {
            image: image.into(),
            reads: 0,
        };
        let mut bytes = Vec::new();
        transfer::export_file(&mut source, Destination::Writer(&mut bytes)).unwrap();
        assert_eq!(bytes, b"abc");
        return;
    }
    let Some(mut host) = mounted_loop::enter(
        "host_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not",
        &[mounted_loop::Need::Volume { partitioned: false }],
    ) else {
        return;
    };
    let dir = Scratch::of(&host);
    let mut volume = mounted_loop::Volume::new(&mut host);
    for readonly in [false, true] {
        volume.remount(readonly);
        for image in [&dir.image(), &volume.device] {
            let output = child(
                "host_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not",
                image,
            )
            .output()
            .unwrap();
            assert!(output.status.success(), "{output:?}");
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert_eq!(stderr.contains("mounted read-write"), !readonly, "{stderr}");
            assert_eq!(stderr.contains("may be changing"), !readonly, "{stderr}");
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn failed_host_mount_probes_refuse_import_with_input_unread() {
    let dir = Scratch::new("probe-failure");
    let input_path = dir.root.join("input");
    fs::write(&input_path, b"producer bytes still unread").unwrap();
    let mut input = File::open(input_path).unwrap();
    let output = child(
        "host_mounted_images_and_devices_refuse_import_with_input_unread",
        Path::new("/dev/zero"),
    )
    .stdin(Stdio::from(input.try_clone().unwrap()))
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot determine host mount state"));
    assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");
}

#[cfg(target_os = "linux")]
#[test]
fn btrfs_members_refuse_import_and_unrelated_devices_stay_usable() {
    let Some(mut host) = mounted_loop::enter(
        "btrfs_members_refuse_import_and_unrelated_devices_stay_usable",
        &[mounted_loop::Need::Btrfs, mounted_loop::Need::Unrelated],
    ) else {
        return;
    };
    let dir = Scratch::of(&host);
    let images = [dir.root.join("member0"), dir.root.join("member1")];
    let mut volume = mounted_loop::Btrfs::new(&mut host);
    let unrelated_image = dir.root.join("unrelated");
    let unrelated = mounted_loop::Loop::unrelated(&mut host);
    for readonly in [false, true] {
        volume.remount(readonly);
        for image in images.iter().chain(&volume.devices) {
            let input_path = dir.root.join("input");
            fs::write(&input_path, b"producer bytes still unread").unwrap();
            let mut input = File::open(input_path).unwrap();
            let output = child(
                "host_mounted_images_and_devices_refuse_import_with_input_unread",
                image,
            )
            .stdin(Stdio::from(input.try_clone().unwrap()))
            .output()
            .unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("mounted"));
            assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");

            let output = child(
                "host_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not",
                image,
            )
            .output()
            .unwrap();
            assert!(output.status.success(), "{output:?}");
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert_eq!(stderr.contains("mounted read-write"), !readonly, "{stderr}");
        }
        // A mounted Btrfs elsewhere on the host says nothing about these.
        drop(ImageLock::for_import(&unrelated.device).unwrap());
        drop(ImageLock::for_import(&unrelated_image).unwrap());
    }
    volume.unmount();
    for image in images.iter().chain(&volume.devices) {
        drop(ImageLock::for_import(image).unwrap());
    }
}

#[cfg(target_os = "linux")]
extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
    fn prctl(option: i32, ...) -> i32;
}

#[cfg(target_os = "linux")]
fn kill_this_process() -> ! {
    // SAFETY: SIGKILL to this process; nothing runs after it.
    unsafe { kill(std::process::id() as i32, 9) };
    unreachable!()
}

/// The folder's name, the mount namespace and the loop devices and mounts of
/// this process's namespace that are the folder's. Found by one that sees them.
#[cfg(target_os = "linux")]
fn report(root: &Path) -> String {
    let name = root.file_name().unwrap().to_str().unwrap();
    let namespace = fs::read_link("/proc/self/ns/mnt").unwrap();
    let namespace = namespace.display();
    let loops = loops_over(name).join(",");
    let mounts = mounts_in(name).join(",");
    format!("\nready={name} {namespace} loops:{loops} mounts:{mounts}")
}

/// The image of each loop device that is over a file in the folder. The path
/// is as the reader's namespace sees it, so only the folder's name is common.
#[cfg(target_os = "linux")]
fn loops_over(folder: &str) -> Vec<String> {
    let mut found = Vec::new();
    for block in fs::read_dir("/sys/block").unwrap() {
        let file = block.unwrap().path().join("loop/backing_file");
        if let Ok(file) = fs::read_to_string(file) {
            if let Some((_, image)) = file.trim_end().split_once(&format!("/{folder}/")) {
                found.push(image.to_string());
            }
        }
    }
    found.sort();
    found
}

/// Each mount point of this namespace that is in the folder.
#[cfg(target_os = "linux")]
fn mounts_in(folder: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in fs::read_to_string("/proc/self/mountinfo").unwrap().lines() {
        let mut point = line.split(' ').nth(4).unwrap().to_string();
        for (escape, plain) in [
            ("\\040", " "),
            ("\\011", "\t"),
            ("\\012", "\n"),
            ("\\134", "\\"),
        ] {
            point = point.replace(escape, plain);
        }
        if let Some((_, inside)) = point.split_once(&format!("/{folder}/")) {
            found.push(inside.to_string());
        }
    }
    found.sort();
    found
}

/// A mount or folder of a run that is on the host, where there is never one.
#[cfg(target_os = "linux")]
fn outside_the_namespace(folder: &str) -> Vec<String> {
    let mut found = mounts_in(folder);
    for temp in [std::env::temp_dir(), PathBuf::from("/dev/shm")] {
        if temp.join(folder).exists() {
            found.push(format!("{folder} in {}", temp.display()));
        }
    }
    found
}

/// What of a run the host still has: a loop device, a process in its namespace
/// (which is all that keeps its mounts and its tmpfs), or a mount or folder
/// outside the namespace, where there is never one.
#[cfg(target_os = "linux")]
fn leftovers(folder: &str, namespace: &str) -> Vec<String> {
    let mut found = loops_over(folder);
    found.extend(outside_the_namespace(folder));
    let processes = Command::new("sudo")
        .args(["-n", "sh", "-c", "readlink /proc/[0-9]*/ns/mnt || :"])
        .output()
        .unwrap();
    assert!(processes.status.success(), "{processes:?}");
    let processes = String::from_utf8(processes.stdout).unwrap();
    assert!(processes.contains("mnt:["), "no namespace was listed");
    if processes.lines().any(|line| line == namespace) {
        found.push(format!("a process in {namespace}"));
    }
    found
}

/// The root phase calls this with two devices attached and one volume mounted.
#[cfg(target_os = "linux")]
fn during_setup(root: &Path) {
    match std::env::var(mounted_loop::ENDING).as_deref() {
        Ok("setup-killed") => {
            println!("{}", report(root));
            kill_this_process();
        }
        Ok("setup-run-killed") => {
            println!("{}", report(root));
            // Until the run is gone; setup then goes on without it.
            let _ = std::io::Read::read(&mut std::io::stdin(), &mut [0]);
        }
        _ => {}
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_run_that_is_killed_aborts_or_panics_leaves_no_loop_device_mount_or_folder() {
    const TEST: &str =
        "a_run_that_is_killed_aborts_or_panics_leaves_no_loop_device_mount_or_folder";
    if let Ok(ending) = std::env::var(mounted_loop::ENDING) {
        let Some(mut host) = mounted_loop::enter(
            TEST,
            &[
                mounted_loop::Need::Volume { partitioned: true },
                mounted_loop::Need::Btrfs,
                mounted_loop::Need::Unrelated,
            ],
        ) else {
            return;
        };
        let dir = Scratch::of(&host);
        let _volume = mounted_loop::Volume::new(&mut host);
        let _btrfs = mounted_loop::Btrfs::new(&mut host);
        let _unrelated = mounted_loop::Loop::unrelated(&mut host);
        println!("{}", report(&dir.root));
        match ending.as_str() {
            "killed" => kill_this_process(),
            "abort" => {
                // No core dump, whatever the host does with them.
                // SAFETY: PR_SET_DUMPABLE takes one integer.
                unsafe { prctl(4, 0 as std::ffi::c_ulong) };
                std::process::abort()
            }
            "panic" => panic!("the panic under test"),
            _ => loop {
                std::thread::park();
            },
        }
    }
    let _host_state = HOST_STATE.lock().unwrap_or_else(|err| err.into_inner());
    let whole = "loops:image,member0,member1,unrelated mounts:btrfs-mount,mount";
    let part = "loops:image,member0,member1 mounts:mount";
    // `run-killed` is SIGKILL to the run; the others end the case inside it.
    for (ending, resources, inside) in [
        ("run-killed", whole, None),
        ("setup-run-killed", part, None),
        ("setup-killed", part, Some("signal 9")),
        ("killed", whole, Some("signal 9")),
        ("abort", whole, Some("signal 6")),
        ("panic", whole, Some("code 101")),
    ] {
        let mut run = child(TEST, Path::new("unused"))
            .env(mounted_loop::ENDING, ending)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut errors = run.stderr.take().unwrap();
        let errors = std::thread::spawn(move || {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut errors, &mut text).unwrap();
            text
        });
        let mut ready: Option<String> = None;
        let mut ended = None;
        // Whatever the run leaves holds the pipe open, so the wait has a limit.
        let output = std::io::BufReader::new(run.stdout.take().unwrap());
        let (send, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || output.lines().try_for_each(|line| send.send(line.unwrap())));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        loop {
            use std::sync::mpsc::RecvTimeoutError;
            let line = match lines
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                Ok(line) => line,
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let _ = run.kill();
                    panic!("{ending} did not end in two minutes: {ready:?}")
                }
            };
            if let Some(report) = line.strip_prefix("ready=") {
                // Killing the run can let setup finish and report again.
                // Keep the snapshot that triggered the kill.
                if ready.is_some() {
                    continue;
                }
                ready = Some(report.to_string());
                if inside.is_none() {
                    let found = outside_the_namespace(report.split(' ').next().unwrap());
                    assert!(found.is_empty(), "the host has {found:?}");
                    run.kill().unwrap();
                }
            }
            if let Some(how) = line.strip_prefix("ended=") {
                ended = Some(how.to_string());
            }
        }
        let status = run.wait().unwrap();
        let errors = errors.join().unwrap();
        let ready = ready.unwrap_or_else(|| panic!("{ending} did not start: {errors}"));
        assert_eq!(ended.as_deref(), inside, "{ending}: {errors}");
        match inside {
            None => {
                use std::os::unix::process::ExitStatusExt;
                assert_eq!(status.signal(), Some(9), "{ending}: {errors}");
            }
            Some(_) => assert_eq!(status.code(), Some(101), "{ending}: {errors}"),
        }
        assert_eq!(
            errors.contains("the panic under test"),
            ending == "panic",
            "{ending}: {errors}"
        );
        let (folder, rest) = ready.split_once(' ').unwrap();
        let (namespace, made) = rest.split_once(' ').unwrap();
        assert_eq!(made, resources, "{ending} did not make what it should");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut left = leftovers(folder, namespace);
        while !left.is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
            left = leftovers(folder, namespace);
        }
        assert!(left.is_empty(), "{ending} left {left:#?}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn an_exhausted_inotify_limit_is_named_as_the_reason_a_tool_failed() {
    let stderr = "Failed to set up inotify watch: Too many open files\n";
    let reason = mounted_loop::failure("udevadm", stderr);
    assert!(reason.contains("udevadm"), "{reason}");
    assert!(reason.contains(stderr.trim()), "{reason}");
    assert!(reason.contains("fs.inotify.max_user_instances"), "{reason}");
    let other = mounted_loop::failure("mount", "wrong fs type");
    assert!(!other.contains("inotify"), "{other}");
}

#[cfg(target_os = "linux")]
#[test]
fn zfs_pool_members_refuse_import_and_unrelated_devices_stay_usable() {
    let Some(mut host) = mounted_loop::enter(
        "zfs_pool_members_refuse_import_and_unrelated_devices_stay_usable",
        &[mounted_loop::Need::Zfs, mounted_loop::Need::Unrelated],
    ) else {
        return;
    };
    let dir = Scratch::of(&host);
    let images = [dir.root.join("vdev0"), dir.root.join("vdev1")];
    let mut pool = mounted_loop::Zfs::new(&mut host);
    let unrelated_image = dir.root.join("unrelated");
    let unrelated = mounted_loop::Loop::unrelated(&mut host);
    for readonly in [false, true] {
        pool.set_readonly(readonly);
        for image in images.iter().chain(&pool.devices) {
            let input_path = dir.root.join("input");
            fs::write(&input_path, b"producer bytes still unread").unwrap();
            let mut input = File::open(input_path).unwrap();
            let output = child(
                "host_mounted_images_and_devices_refuse_import_with_input_unread",
                image,
            )
            .stdin(Stdio::from(input.try_clone().unwrap()))
            .output()
            .unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("mounted"));
            assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");

            let output = child(
                "host_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not",
                image,
            )
            .output()
            .unwrap();
            assert!(output.status.success(), "{output:?}");
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert_eq!(stderr.contains("mounted read-write"), !readonly, "{stderr}");
        }
        // An imported pool elsewhere on the host says nothing about these.
        drop(ImageLock::for_import(&unrelated.device).unwrap());
        drop(ImageLock::for_import(&unrelated_image).unwrap());
    }
    pool.export();
    for image in images.iter().chain(&pool.devices) {
        drop(ImageLock::for_import(image).unwrap());
    }
}

/// A `PATH` whose `zpool` answers as the real one does when `/dev/zfs` is not
/// open to this user. Everything else the probe reads is the real kernel's.
#[cfg(target_os = "linux")]
fn path_with_refusing_zpool(root: &Path) -> std::ffi::OsString {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let zpool = bin.join("zpool");
    fs::write(
        &zpool,
        "#!/bin/sh\necho 'Permission denied the ZFS utilities must be run as root.' >&2\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&zpool, fs::Permissions::from_mode(0o755)).unwrap();
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited))).unwrap()
}

#[cfg(target_os = "linux")]
const KSTAT_ZFS: &str = "/proc/spl/kstat/zfs";

#[cfg(target_os = "linux")]
fn kstat_directories() -> Vec<std::ffi::OsString> {
    let mut found = Vec::new();
    for entry in fs::read_dir(KSTAT_ZFS).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            found.push(entry.file_name());
        }
    }
    found
}

#[cfg(target_os = "linux")]
#[test]
fn a_refusing_zpool_does_not_refuse_a_transfer_when_no_pool_is_imported() {
    if let Some(image) = std::env::var_os("TRANSFER_LOCK_CHILD_IMAGE") {
        drop(ImageLock::for_import(Path::new(&image)).unwrap());
        return;
    }
    let dir = Scratch::new("zpool-refused-no-pool");
    mounted_loop::zfs_module_with_no_pool();
    let output = child(
        "a_refusing_zpool_does_not_refuse_a_transfer_when_no_pool_is_imported",
        &dir.image(),
    )
    .env("PATH", path_with_refusing_zpool(&dir.root))
    .output()
    .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_refusing_zpool_still_refuses_every_transfer_while_a_pool_is_imported() {
    if mounted_loop::outside() {
        mounted_loop::zfs_module_with_no_pool();
    }
    let Some(mut host) = mounted_loop::enter(
        "a_refusing_zpool_still_refuses_every_transfer_while_a_pool_is_imported",
        &[mounted_loop::Need::Zfs, mounted_loop::Need::Unrelated],
    ) else {
        return;
    };
    let dir = Scratch::of(&host);
    let images = [dir.root.join("vdev0"), dir.root.join("vdev1")];
    let mut pool = mounted_loop::Zfs::new(&mut host);
    let unrelated_image = dir.root.join("unrelated");
    let unrelated = mounted_loop::Loop::unrelated(&mut host);
    let path = path_with_refusing_zpool(&dir.root);
    // Without the vdev list, nothing shows which images are outside the pool.
    for image in images
        .iter()
        .chain(&pool.devices)
        .chain([&unrelated_image, &unrelated.device])
    {
        let input_path = dir.root.join("input");
        fs::write(&input_path, b"producer bytes still unread").unwrap();
        let mut input = File::open(input_path).unwrap();
        let output = child(
            "host_mounted_images_and_devices_refuse_import_with_input_unread",
            image,
        )
        .env("PATH", &path)
        .stdin(Stdio::from(input.try_clone().unwrap()))
        .output()
        .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("cannot determine host mount state"),
            "{stderr}"
        );
        assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");
    }
    // What this process can read, as the user it runs as, is what tells an
    // imported pool from none: a kernel fact, with no ZFS tool involved.
    assert!(Path::new(KSTAT_ZFS).join("arcstats").is_file());
    assert_eq!(
        kstat_directories(),
        vec![std::ffi::OsString::from(pool.name())]
    );
    pool.export();
    assert!(Path::new(KSTAT_ZFS).join("arcstats").is_file());
    assert_eq!(kstat_directories(), Vec::<std::ffi::OsString>::new());
}

#[cfg(target_os = "macos")]
#[path = "support/mounted_hdiutil.rs"]
mod mounted_hdiutil;

#[cfg(target_os = "macos")]
#[test]
fn macos_attached_images_and_devices_refuse_import_with_input_unread() {
    if let Some(image) = std::env::var_os("TRANSFER_LOCK_CHILD_IMAGE") {
        import_stdin_into(Path::new(&image));
    }
    if !mounted_hdiutil::host() {
        return;
    }
    let dir = Scratch::new("hdiutil-import");
    let mut volume = mounted_hdiutil::Volume::new(&dir.root, true);
    let alias = dir.root.join("image alias");
    fs::hard_link(&volume.image, &alias).unwrap();
    for readonly in [false, true] {
        volume.remount(readonly);
        for image in [&volume.image, &volume.device, &alias] {
            let input_path = dir.root.join("input");
            fs::write(&input_path, b"producer bytes still unread").unwrap();
            let mut input = File::open(input_path).unwrap();
            let output = child(
                "macos_attached_images_and_devices_refuse_import_with_input_unread",
                image,
            )
            .stdin(Stdio::from(input.try_clone().unwrap()))
            .output()
            .unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("mounted"));
            assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");
        }
    }
    // Attached but unmounted is not mounted; after detach the image is free.
    volume.unmount();
    drop(ImageLock::for_import(&volume.device).unwrap());
    volume.detach();
    drop(ImageLock::for_import(&volume.image).unwrap());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not() {
    if let Some(image) = std::env::var_os("TRANSFER_LOCK_CHILD_IMAGE") {
        let mut source = Source {
            image: image.into(),
            reads: 0,
        };
        let mut bytes = Vec::new();
        transfer::export_file(&mut source, Destination::Writer(&mut bytes)).unwrap();
        assert_eq!(bytes, b"abc");
        return;
    }
    if !mounted_hdiutil::host() {
        return;
    }
    let dir = Scratch::new("hdiutil-export");
    let mut volume = mounted_hdiutil::Volume::new(&dir.root, false);
    for readonly in [false, true] {
        volume.remount(readonly);
        // The mounted raw device is held exclusively by DiskImages, so it
        // cannot be opened for export. The image path remains readable and
        // exercises the mount warning without racing that host lock.
        // The mounted raw device is held exclusively by DiskImages, so it
        // cannot be opened for export. The image path remains readable and
        // exercises the mount warning without racing that host lock.
        let output = child(
            "macos_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not",
            &volume.image,
        )
        .output()
        .unwrap();
        assert!(output.status.success(), "{output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        // DiskImages may hold its own lock on an attached image, which
        // warns separately; only the mount warning tracks the mount mode.
        assert_eq!(stderr.contains("mounted read-write"), !readonly, "{stderr}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_failed_host_mount_probes_refuse_import_with_input_unread() {
    let dir = Scratch::new("hdiutil-probe-failure");
    let input_path = dir.root.join("input");
    fs::write(&input_path, b"producer bytes still unread").unwrap();
    let mut input = File::open(input_path).unwrap();
    let output = child(
        "macos_attached_images_and_devices_refuse_import_with_input_unread",
        Path::new("/dev/zero"),
    )
    .stdin(Stdio::from(input.try_clone().unwrap()))
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot determine host mount state"));
    assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");
}

#[cfg(windows)]
#[path = "support/mounted_vdisk.rs"]
mod mounted_vdisk;

#[cfg(windows)]
#[test]
fn windows_attached_images_and_volumes_refuse_import_with_input_unread() {
    if let Some(image) = std::env::var_os("TRANSFER_LOCK_CHILD_IMAGE") {
        import_stdin_into(Path::new(&image));
    }
    if !mounted_vdisk::host() {
        return;
    }
    let dir = Scratch::new("vdisk-import");
    let mut volume = mounted_vdisk::Volume::new(&dir.root);
    for readonly in [false, true] {
        volume.reattach(readonly);
        for image in [&volume.image, &volume.drive, &volume.volume] {
            let input_path = dir.root.join("input");
            fs::write(&input_path, b"producer bytes still unread").unwrap();
            let mut input = File::open(input_path).unwrap();
            let output = child(
                "windows_attached_images_and_volumes_refuse_import_with_input_unread",
                image,
            )
            .stdin(Stdio::from(input.try_clone().unwrap()))
            .output()
            .unwrap();
            assert_eq!(output.status.code(), Some(1), "{image:?}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("mounted"),
                "{image:?}: {output:?}"
            );
            assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");
        }
    }
    // After detach the image is an ordinary file again.
    volume.detach();
    drop(ImageLock::for_import(&volume.image).unwrap());
}

#[cfg(windows)]
#[test]
fn windows_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not() {
    if let Some(image) = std::env::var_os("TRANSFER_LOCK_CHILD_IMAGE") {
        let mut source = Source {
            image: image.into(),
            reads: 0,
        };
        let mut bytes = Vec::new();
        transfer::export_file(&mut source, Destination::Writer(&mut bytes)).unwrap();
        assert_eq!(bytes, b"abc");
        return;
    }
    if !mounted_vdisk::host() {
        return;
    }
    let dir = Scratch::new("vdisk-export");
    let mut volume = mounted_vdisk::Volume::new(&dir.root);
    for readonly in [false, true] {
        volume.reattach(readonly);
        // Windows cannot share-lock the exposed device paths while mounted;
        // the import oracle above checks drive and physical-disk detection.
        let image = &volume.image;
        let output = child(
            "windows_read_write_mounts_warn_on_export_stderr_and_read_only_mounts_do_not",
            image,
        )
        .output()
        .unwrap();
        assert!(output.status.success(), "{image:?}: {output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            stderr.contains("mounted read-write"),
            !readonly,
            "{image:?}: {stderr}"
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_failed_host_mount_probes_refuse_import_with_input_unread() {
    let dir = Scratch::new("vdisk-probe-failure");
    let input_path = dir.root.join("input");
    fs::write(&input_path, b"producer bytes still unread").unwrap();
    let mut input = File::open(input_path).unwrap();
    // NUL opens, but it is neither a drive nor a volume, so the probe fails.
    let output = child(
        "windows_attached_images_and_volumes_refuse_import_with_input_unread",
        Path::new(r"\\.\NUL"),
    )
    .stdin(Stdio::from(input.try_clone().unwrap()))
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot check Windows mounts"));
    assert_eq!(input.stream_position().unwrap(), 0, "producer was drained");
}
