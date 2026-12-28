//! Real Linux kernel mounts are the oracle; no missing prerequisite is a pass.
//!
//! A mounted case runs in a process of its own, in a private mount namespace,
//! so that nothing needs cleaning up by path or by device number. Root makes
//! the loop devices there, formats and mounts them, then becomes the user who
//! started the run and starts the case. The images and the mounts are in the
//! namespace alone, on a tmpfs, and go when its last process does. Each loop
//! device is autoclear from the call that creates it, so it goes with its last
//! mount and descriptor. The kernel does all of that however the run ends.
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

extern "C" {
    fn fcntl(fd: i32, command: i32, ...) -> i32;
    fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
}

/// Set in the two phases that run in the namespace: `root`, then `user`.
const PHASE: &str = "TRANSFER_LOCK_PHASE";
const USER_PATH: &str = "TRANSFER_LOCK_PATH";
const USER_HOME: &str = "TRANSFER_LOCK_HOME";
const STATE: &str = "TRANSFER_LOCK_STATE";
/// How a deliberately unfinished run ends; see the case that uses it.
pub const ENDING: &str = "TRANSFER_LOCK_ENDING";
/// Only the namespace has this tmpfs; the host's /dev/shm is left as it was.
const SCRATCH: &str = "/dev/shm";
const CASE_LIMIT: Duration = Duration::from_secs(300);
const RELEASE_LIMIT: Duration = Duration::from_secs(60);

fn phase() -> Option<String> {
    std::env::var(PHASE).ok()
}

/// Whether this is the run itself, before it has entered a namespace.
pub fn outside() -> bool {
    phase().is_none()
}

/// Why `tool` did not do its part, naming the limit behind an inotify failure.
pub fn failure(tool: &str, stderr: &str) -> String {
    let mut reason = format!("Linux mount oracle requires {tool}: {}", stderr.trim());
    if stderr.contains("Too many open files") {
        let limit = fs::read_to_string("/proc/sys/fs/inotify/max_user_instances");
        reason.push_str(&format!(
            "\nthis machine cannot run {tool}: too few file descriptors, or root already uses \
             every inotify instance fs.inotify.max_user_instances allows it ({})",
            limit.as_deref().unwrap_or("unreadable").trim()
        ));
    }
    reason
}

/// Runs a tool as root, for a minute at most.
fn run(tool: &str, args: &[&OsStr]) -> Output {
    let bounded = ["timeout", "--kill-after=10", "60", tool];
    let mut command = if phase().as_deref() == Some("root") {
        Command::new(bounded[0])
    } else {
        let mut sudo = Command::new("sudo");
        sudo.args(["-n", bounded[0]]);
        sudo
    };
    let output = command
        .args(&bounded[1..])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|err| panic!("Linux mount oracle requires sudo -n {tool}: {err}"));
    assert!(
        output.status.success(),
        "{} ({})",
        failure(tool, &String::from_utf8_lossy(&output.stderr)),
        output.status
    );
    output
}

/// What a case needs, made by root in this order.
pub enum Need {
    /// ext4 on `image`, whole or in a partition.
    Volume { partitioned: bool },
    /// One Btrfs over `member0` and `member1`.
    Btrfs,
    /// One ZFS pool over `vdev0` and `vdev1`.
    Zfs,
    /// `unrelated`, attached and used by nothing.
    Unrelated,
}

/// What the root phase made, as the user phase finds it.
pub struct Host {
    pub root: PathBuf,
    loops: VecDeque<Loop>,
    pool: Option<Pool>,
}

/// Runs the calling case in a namespace that holds `needs`. Returns the host in
/// the process that is to go on with the case, and `None` in the run itself,
/// once that process has passed.
pub fn enter(test: &str, needs: &[Need]) -> Option<Host> {
    match phase().as_deref() {
        None => {
            let _host_state = super::HOST_STATE
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            outside_phase(test);
            None
        }
        Some("root") => root_phase(test, needs),
        Some(_) => Some(user_phase()),
    }
}

fn outside_phase(test: &str) {
    let ending = std::env::var(ENDING).ok();
    let mut command = Command::new("sudo");
    command.args(["-n", "env", &format!("{PHASE}=root")]);
    for (name, value) in [
        (USER_PATH, std::env::var("PATH").ok()),
        (USER_HOME, std::env::var("HOME").ok()),
        (ENDING, ending.clone()),
        ("LLVM_PROFILE_FILE", std::env::var("LLVM_PROFILE_FILE").ok()),
    ] {
        if let Some(value) = value {
            command.arg(format!("{name}={value}"));
        }
    }
    let streams = || match ending {
        Some(_) => Stdio::inherit(),
        None => Stdio::piped(),
    };
    let mut child = command
        .args(["unshare", "--mount", "--propagation", "slave"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", &format!("transfer_exclusive::{test}")])
        .arg("--nocapture")
        // Held open by this process alone: its end is what stops the case.
        .stdin(Stdio::piped())
        .stdout(streams())
        .stderr(streams())
        .spawn()
        .expect("Linux mount oracle requires sudo -n unshare (util-linux package)");
    let held = child.stdin.take();
    let output = finish(child, CASE_LIMIT);
    drop(held);
    let output = output.unwrap_or_else(|| panic!("{test} did not end within {CASE_LIMIT:?}"));
    if ending.is_some() {
        println!("\nended={}", ended(output.status));
    } else if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("test result: ok. 1 passed"), "{test}: {text}");
    }
    assert!(
        output.status.success(),
        "{test} in its namespace: {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Drains both streams while it waits, and gives up at the limit.
fn finish(child: Child, limit: Duration) -> Option<Output> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || send.send(child.wait_with_output()));
    receive.recv_timeout(limit).ok().map(Result::unwrap)
}

// sudo ends by the signal that ended its command, or exits with 128 and it.
fn ended(status: ExitStatus) -> String {
    match (status.signal(), status.code()) {
        (Some(signal), _) => format!("signal {signal}"),
        (None, Some(code)) if code > 128 => format!("signal {}", code - 128),
        (None, code) => format!("code {}", code.unwrap()),
    }
}

fn owner() -> (u32, u32) {
    let id = |name| {
        let value = std::env::var(name).unwrap_or_else(|_| panic!("sudo did not set {name}"));
        value.parse::<u32>().unwrap()
    };
    (id("SUDO_UID"), id("SUDO_GID"))
}

fn give(path: &Path) {
    let (uid, gid) = owner();
    std::os::unix::fs::chown(path, Some(uid), Some(gid)).unwrap();
}

fn root_phase(test: &str, needs: &[Need]) -> ! {
    run(
        "mount",
        &[
            "-t".as_ref(),
            "tmpfs".as_ref(),
            "-o".as_ref(),
            "mode=1777,size=512m".as_ref(),
            "tmpfs".as_ref(),
            SCRATCH.as_ref(),
        ],
    );
    fs::create_dir(Path::new(SCRATCH).join("nodes")).unwrap();
    let root = Path::new(SCRATCH).join(format!("transfer-lock-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    give(&root);
    let mut loops = Vec::new();
    let mut pool = None;
    for need in needs {
        match need {
            Need::Volume { partitioned } => make_volume(&root, *partitioned, &mut loops),
            Need::Btrfs => make_btrfs(&root, &mut loops),
            Need::Zfs => pool = Some(make_zfs(&root, &mut loops)),
            Need::Unrelated => loops.push(attach(&root.join("unrelated"), SMALL, false)),
        }
    }
    let state: Vec<String> = loops
        .iter()
        .map(|one| {
            format!(
                "loop {} {}",
                one.descriptor.as_raw_fd(),
                one.image.display()
            )
        })
        .chain(
            pool.iter()
                .map(|pool| format!("pool {} {}", pool.guid, pool.name)),
        )
        .collect();
    let (uid, gid) = owner();
    let mut command = Command::new("setpriv");
    command
        .arg(format!("--reuid={uid}"))
        .arg(format!("--regid={gid}"))
        .arg("--init-groups")
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", &format!("transfer_exclusive::{test}")])
        .arg("--nocapture")
        .env(PHASE, "user")
        .env("TMPDIR", SCRATCH)
        .env(STATE, format!("{}\n{}", root.display(), state.join("\n")));
    for (name, value) in [("PATH", USER_PATH), ("HOME", USER_HOME)] {
        if let Some(value) = std::env::var_os(value) {
            command.env(name, value);
        }
    }
    // The devices' descriptors go with it, and keep them attached.
    // Only returns, and then destroys the pool, if it could not start.
    let err = command.exec();
    panic!("Linux mount oracle requires setpriv (util-linux package): {err}");
}

fn user_phase() -> Host {
    // The run holds the other end and writes nothing, so this ends with it.
    std::thread::spawn(|| {
        let _ = std::io::stdin().read(&mut [0]);
        std::process::exit(1);
    });
    let state = std::env::var(STATE).unwrap();
    let mut lines = state.lines();
    let mut host = Host {
        root: lines.next().unwrap().into(),
        loops: VecDeque::new(),
        pool: None,
    };
    for line in lines.filter(|line| !line.is_empty()) {
        let mut words = line.splitn(3, ' ');
        let mut word = || words.next().unwrap();
        match word() {
            "loop" => {
                let descriptor = word().parse().unwrap();
                // SAFETY: the root phase left this descriptor open for this
                // process, which takes each one once. Closed at the next exec,
                // so a child of the case does not hold the device.
                let descriptor = unsafe {
                    assert_eq!(fcntl(descriptor, 2, 1), 0);
                    OwnedFd::from_raw_fd(descriptor)
                };
                host.loops.push_back(Loop::over(descriptor, word().into()));
            }
            _ => {
                host.pool = Some(Pool {
                    guid: word().into(),
                    name: word().into(),
                    imported: true,
                })
            }
        }
    }
    host
}

const SMALL: u64 = 16 * 1024 * 1024;

/// An attached loop device, for as long as its descriptor is open.
pub struct Loop {
    pub device: PathBuf,
    descriptor: OwnedFd,
    image: PathBuf,
}
impl Loop {
    fn over(descriptor: OwnedFd, image: PathBuf) -> Self {
        let path = format!("/proc/self/fd/{}", descriptor.as_raw_fd());
        let number = fs::metadata(path).unwrap().rdev();
        // glibc's split of a device number; a loop device's is always small.
        let (major, minor) = (number >> 8 & 0xfff, number & 0xff | number >> 12 & !0xff);
        let name = fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")).unwrap();
        Self {
            device: Path::new("/dev").join(name.file_name().unwrap()),
            descriptor,
            image,
        }
    }
    fn sysfs(&self, file: &str) -> Option<String> {
        let block = Path::new("/sys/block").join(self.device.file_name().unwrap());
        let text = fs::read_to_string(block.join("loop").join(file)).ok()?;
        Some(text.trim_end().to_string())
    }
    fn attached(&self) -> bool {
        self.sysfs("backing_file").as_deref() == self.image.to_str()
    }
    pub fn unrelated(host: &mut Host) -> Self {
        host.loops.pop_front().unwrap()
    }
}
// Where the case goes on, so that no device outlives it into the next one.
impl Drop for Loop {
    fn drop(&mut self) {
        if phase().as_deref() == Some("root") || std::thread::panicking() {
            return;
        }
        let null = File::open("/dev/null").unwrap();
        drop(std::mem::replace(&mut self.descriptor, null.into()));
        // Another opener, such as udev, can hold the device for a moment more.
        let deadline = Instant::now() + RELEASE_LIMIT;
        while self.attached() {
            assert!(
                Instant::now() < deadline,
                "{} is still attached",
                self.device.display()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Attaches a free loop device to a new or existing image. One call takes the
/// device and makes it autoclear, and fails if anyone else has it, so there is
/// never a device that is not ours to act on, nor one that would stay behind.
fn attach(image: &Path, size: u64, partitioned: bool) -> Loop {
    const LOOP_CONFIGURE: std::ffi::c_ulong = 0x4C0A;
    const LOOP_CTL_GET_FREE: std::ffi::c_ulong = 0x4C82;
    const LO_FLAGS_AUTOCLEAR: u32 = 4;
    const LO_FLAGS_PARTSCAN: u32 = 8;
    let backing = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(image)
        .unwrap();
    backing.set_len(size).unwrap();
    give(image);
    // struct loop_config: fd, block_size, struct loop_info64 (its flags are at
    // byte 52), and a reserved tail.
    let mut config = [0u64; 304 / 8];
    let flags = LO_FLAGS_AUTOCLEAR | if partitioned { LO_FLAGS_PARTSCAN } else { 0 };
    let mut put = |at: usize, value: u32| {
        // SAFETY: both offsets are in the array, at a multiple of four.
        unsafe { config.as_mut_ptr().cast::<u32>().add(at / 4).write(value) }
    };
    put(0, backing.as_raw_fd() as u32);
    put(8 + 52, flags);
    let control =
        File::open("/dev/loop-control").expect("Linux mount oracle requires loop devices");
    for _ in 0..100 {
        // SAFETY: LOOP_CTL_GET_FREE takes no argument.
        let number = unsafe { ioctl(control.as_raw_fd(), LOOP_CTL_GET_FREE) };
        let error = std::io::Error::last_os_error();
        assert!(number >= 0, "no free loop device: {error}");
        let device = PathBuf::from(format!("/dev/loop{number}"));
        let descriptor = File::options()
            .read(true)
            .write(true)
            .open(&device)
            .unwrap();
        // SAFETY: the argument is a whole struct loop_config.
        let taken = unsafe { ioctl(descriptor.as_raw_fd(), LOOP_CONFIGURE, config.as_mut_ptr()) };
        if taken != 0 {
            let error = std::io::Error::last_os_error();
            // EBUSY: another run took this one first.
            assert_eq!(error.raw_os_error(), Some(16), "LOOP_CONFIGURE: {error}");
            continue;
        }
        // Every tool of this phase inherits it, so that while one that was given
        // the device's name is running, the name cannot become another's.
        // SAFETY: clears FD_CLOEXEC (F_SETFD) on a descriptor this owns.
        assert_eq!(unsafe { fcntl(descriptor.as_raw_fd(), 2, 0) }, 0);
        let attached = Loop::over(descriptor.into(), image.into());
        assert_eq!(attached.device, device);
        assert_eq!(attached.sysfs("autoclear").as_deref(), Some("1"));
        assert!(attached.attached(), "{device:?} is not over {image:?}");
        private_node(&device);
        return attached;
    }
    panic!("other runs took every free loop device");
}

/// Puts a node that any user can open over a device's, in this namespace alone,
/// so no shared node's mode changes and udev cannot change this one's.
fn private_node(device: &Path) {
    let metadata = fs::metadata(device).unwrap();
    let number = metadata.rdev();
    let (major, minor) = (number >> 8 & 0xfff, number & 0xff | number >> 12 & !0xff);
    let kind = if metadata.file_type().is_block_device() {
        "b"
    } else {
        "c"
    };
    let node = Path::new(SCRATCH)
        .join("nodes")
        .join(device.file_name().unwrap());
    run(
        "mknod",
        &[
            "--mode=0666".as_ref(),
            node.as_os_str(),
            kind.as_ref(),
            major.to_string().as_ref(),
            minor.to_string().as_ref(),
        ],
    );
    run(
        "mount",
        &["--bind".as_ref(), node.as_os_str(), device.as_os_str()],
    );
}

fn make_volume(root: &Path, partitioned: bool, loops: &mut Vec<Loop>) {
    let image = root.join("image");
    File::create(&image).unwrap().set_len(SMALL).unwrap();
    if partitioned {
        let table = root.join("partitions");
        fs::write(&table, "label: dos\n\nstart=2048, type=83\n").unwrap();
        let script = r#"exec sfdisk --quiet "$1" < "$2""#;
        run(
            "sh",
            &[
                "-c".as_ref(),
                script.as_ref(),
                "sfdisk".as_ref(),
                image.as_os_str(),
                table.as_os_str(),
            ],
        );
        fs::remove_file(table).unwrap();
    }
    let attached = attach(&image, SMALL, partitioned);
    let mut filesystem = attached.device.clone();
    if partitioned {
        filesystem = PathBuf::from(format!("{}p1", filesystem.display()));
    }
    run(
        "mkfs.ext4",
        &["-q".as_ref(), "-F".as_ref(), filesystem.as_os_str()],
    );
    let mount = root.join("mount");
    fs::create_dir(&mount).unwrap();
    run("mount", &[filesystem.as_os_str(), mount.as_os_str()]);
    loops.push(attached);
}

fn make_btrfs(root: &Path, loops: &mut Vec<Loop>) {
    // Sparse; above mkfs.btrfs's per-device minimum for the default profile.
    let members = ["member0", "member1"].map(|name| attach(&root.join(name), 256 << 20, false));
    super::during_setup(root);
    let [first, second] = [&members[0].device, &members[1].device];
    run(
        "mkfs.btrfs",
        &[
            "-q".as_ref(),
            "-f".as_ref(),
            first.as_os_str(),
            second.as_os_str(),
        ],
    );
    let mount = root.join("btrfs-mount");
    fs::create_dir(&mount).unwrap();
    let option = format!("device={}", second.display());
    run(
        "mount",
        &[
            "-t".as_ref(),
            "btrfs".as_ref(),
            "-o".as_ref(),
            option.as_ref(),
            first.as_os_str(),
            mount.as_os_str(),
        ],
    );
    loops.extend(members);
}

/// A mounted filesystem. A case that does not finish leaves it to the kernel,
/// which unmounts it with the namespace.
struct Mount {
    path: PathBuf,
    mounted: bool,
}
impl Mount {
    fn over(path: PathBuf) -> Self {
        Self {
            path,
            mounted: true,
        }
    }
    fn remount(&self, readonly: bool) {
        run(
            "mount",
            &[
                "-o".as_ref(),
                if readonly { "remount,ro" } else { "remount,rw" }.as_ref(),
                self.path.as_os_str(),
            ],
        );
    }
    fn unmount(&mut self) {
        run("umount", &[self.path.as_os_str()]);
        self.mounted = false;
    }
}
impl Drop for Mount {
    fn drop(&mut self) {
        if self.mounted && !std::thread::panicking() {
            self.unmount();
        }
    }
}

// Fields drop in order, so each mount goes before the devices under it.
pub struct Volume {
    mount: Mount,
    pub device: PathBuf,
    _attached: Loop,
}
impl Volume {
    pub fn new(host: &mut Host) -> Self {
        let attached = host.loops.pop_front().unwrap();
        Self {
            mount: Mount::over(host.root.join("mount")),
            device: attached.device.clone(),
            _attached: attached,
        }
    }
    pub fn remount(&mut self, readonly: bool) {
        self.mount.remount(readonly);
    }
    pub fn unmount(&mut self) {
        self.mount.unmount();
    }
}

/// One Btrfs filesystem spanning a loop device per image; the kernel reports
/// it under a synthetic device ID and names only one member as its source.
pub struct Btrfs {
    mount: Mount,
    pub devices: Vec<PathBuf>,
    _loops: Vec<Loop>,
}
impl Btrfs {
    pub fn new(host: &mut Host) -> Self {
        let loops: Vec<_> = host.loops.drain(..2).collect();
        Self {
            mount: Mount::over(host.root.join("btrfs-mount")),
            devices: loops.iter().map(|one| one.device.clone()).collect(),
            _loops: loops,
        }
    }
    pub fn remount(&mut self, readonly: bool) {
        self.mount.remount(readonly);
    }
    pub fn unmount(&mut self) {
        self.mount.unmount();
    }
}

const ZFS_CONTROL: &str = "/dev/zfs";

/// Loads the ZFS module, and fails by name if the host already has a pool:
/// what the caller goes on to assert is what a host with no pool does.
pub fn zfs_module_with_no_pool() {
    run("modprobe", &["zfs".as_ref()]);
    let pools = run(
        "zpool",
        &[
            "list".as_ref(),
            "-H".as_ref(),
            "-o".as_ref(),
            "name".as_ref(),
        ],
    );
    assert!(
        pools.stdout.is_empty(),
        "this Linux mount oracle requires a host with no imported ZFS pool: {pools:?}"
    );
}

/// A refusing `zpool` installed at the trusted absolute location the probe
/// resolves, inside the calling case's private mount namespace. Dropping it
/// restores the real tool before the case exports or destroys its pool.
pub struct RefusingZpool {
    target: PathBuf,
}
impl Drop for RefusingZpool {
    fn drop(&mut self) {
        run("umount", &[self.target.as_os_str()]);
    }
}

/// Arranges a `zpool` that refuses as the real one does when `/dev/zfs` is not
/// open to this user. The probe resolves `zpool` from fixed absolute locations,
/// not `PATH`, so the fixture shadows the trusted path in the namespace alone.
pub fn refusing_zpool(root: &Path) -> RefusingZpool {
    let target = [
        "/usr/sbin/zpool",
        "/sbin/zpool",
        "/usr/bin/zpool",
        "/bin/zpool",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|candidate| fs::metadata(candidate).is_ok_and(|m| m.is_file()))
    .expect("the ZFS guest oracle requires a real zpool in a trusted location");
    let fake = root.join("refusing-zpool");
    fs::write(
        &fake,
        "#!/bin/sh\necho 'Permission denied the ZFS utilities must be run as root.' >&2\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    run(
        "mount",
        &["--bind".as_ref(), fake.as_os_str(), target.as_os_str()],
    );
    RefusingZpool { target }
}

/// An imported pool is the kernel's, not the namespace's, so a killed case
/// leaves it imported; a case that ends any other way destroys it, if the pool
/// of this name is still the one that was made.
struct Pool {
    name: String,
    guid: String,
    imported: bool,
}
impl Pool {
    fn guid(name: &str) -> String {
        let output = run(
            "zpool",
            &["get", "-H", "-p", "-o", "value", "guid", name].map(OsStr::new),
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        if !self.imported {
            return;
        }
        // A second panic would abort the run and lose the first one's message.
        let destroyed = std::panic::catch_unwind(|| {
            assert_eq!(Self::guid(&self.name), self.guid);
            run("zpool", &["destroy", "-f", &self.name].map(OsStr::new));
        });
        if let (Err(panic), false) = (destroyed, std::thread::panicking()) {
            std::panic::resume_unwind(panic);
        }
    }
}

fn make_zfs(root: &Path, loops: &mut Vec<Loop>) -> Pool {
    run("modprobe", &["zfs".as_ref()]);
    // These cases read the vdev list as the user, which takes a node that the
    // user can open; what a refused list does has its own case.
    private_node(Path::new(ZFS_CONTROL));
    // Sparse; above zpool's 64 MiB per-vdev minimum.
    let vdevs = ["vdev0", "vdev1"].map(|name| attach(&root.join(name), 128 << 20, false));
    let mut unique = [0; 8];
    File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut unique)
        .unwrap();
    let name = format!("fscore{:016x}", u64::from_ne_bytes(unique));
    // Creating it mounts nothing, so it cannot fail with the pool left behind.
    let mut args = ["create", "-f", "-m", "none", "-o", "cachefile=none", &name]
        .map(OsStr::new)
        .to_vec();
    args.extend(vdevs.iter().map(|one| one.device.as_os_str()));
    run("zpool", &args);
    let pool = Pool {
        guid: Pool::guid(&name),
        name,
        imported: true,
    };
    let mountpoint = format!("mountpoint={}", root.join("zfs-mount").display());
    run("zfs", &["set", &mountpoint, &pool.name].map(OsStr::new));
    loops.extend(vdevs);
    pool
}

/// One ZFS pool striped over a loop device per image, its root dataset
/// mounted; the kernel reports the dataset by pool name, not by any member.
pub struct Zfs {
    pool: Pool,
    pub devices: Vec<PathBuf>,
    _loops: Vec<Loop>,
}
impl Zfs {
    pub fn new(host: &mut Host) -> Self {
        let loops: Vec<_> = host.loops.drain(..2).collect();
        Self {
            pool: host.pool.take().unwrap(),
            devices: loops.iter().map(|one| one.device.clone()).collect(),
            _loops: loops,
        }
    }
    pub fn name(&self) -> &str {
        &self.pool.name
    }
    pub fn set_readonly(&mut self, readonly: bool) {
        let property = format!("readonly={}", if readonly { "on" } else { "off" });
        run(
            "zfs",
            &["set".as_ref(), property.as_ref(), self.pool.name.as_ref()],
        );
    }
    pub fn export(&mut self) {
        run("zpool", &["export".as_ref(), self.pool.name.as_ref()]);
        self.pool.imported = false;
    }
}
