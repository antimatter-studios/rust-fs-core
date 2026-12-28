//! Tree transfers checked against real host files and the platform SHA-256 tool.
#![cfg(feature = "cli")]

use fs_core::cli::clap::Command as Cmd;
use fs_core::cli::transfer::{
    self, ExportRequest, Output, TreeEntry, TreeKind, TreeMetadata, TreeOptions, TreeSource,
};
use fs_core::cli::{CliError, Json, Outcome};
use std::ffi::OsString;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "macos")]
use crate::support::image_create;

#[cfg(target_os = "macos")]
use crate::support::image_detach;

#[cfg(target_os = "macos")]
use crate::support::hdiutil_attachment;

struct Host {
    root: PathBuf,
    malicious: bool,
}
impl TreeSource for Host {
    fn metadata(&mut self, path: &Path) -> Result<TreeMetadata, CliError> {
        let m = fs::symlink_metadata(self.root.join(path))
            .map_err(|e| CliError::failed(e.to_string()))?;
        let mut id = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut id);
        Ok(TreeMetadata {
            kind: if m.is_dir() {
                TreeKind::Directory
            } else if m.is_file() {
                TreeKind::File
            } else {
                TreeKind::Other
            },
            size: m.len(),
            inode: id.finish(),
            accessed: m.accessed().ok(),
            modified: m.modified().ok(),
        })
    }
    fn read_dir(&mut self, path: &Path) -> Result<Vec<TreeEntry>, CliError> {
        let mut entries = Vec::new();
        for e in fs::read_dir(self.root.join(path)).map_err(|e| CliError::failed(e.to_string()))? {
            let name = e.unwrap().file_name();
            entries.push(TreeEntry {
                metadata: self.metadata(&path.join(&name))?,
                name,
            });
        }
        if self.malicious && path.as_os_str().is_empty() {
            let mut names = vec!["", ".", "..", "a/b", "a\\b", "nul\0name"];
            if cfg!(windows) {
                names.extend([".. ", "file.", "file:stream"]);
            }
            for name in names {
                entries.push(TreeEntry {
                    name: name.into(),
                    metadata: self.metadata(Path::new("good"))?,
                });
            }
            entries.push(TreeEntry {
                name: "special".into(),
                metadata: TreeMetadata {
                    kind: TreeKind::Other,
                    ..self.metadata(Path::new("good"))?
                },
            });
        }
        Ok(entries)
    }
    fn read_file_at(
        &mut self,
        path: &Path,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, CliError> {
        if path == Path::new("broken") {
            return Err(CliError::failed("unreadable source blocks"));
        }
        let mut f = fs::File::open(self.root.join(path)).unwrap();
        f.seek(SeekFrom::Start(offset)).unwrap();
        Ok(f.read(buf).unwrap())
    }
}
fn scratch(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let p = std::env::temp_dir().join(format!("core-tree-{}-{tag}", std::process::id()));
    let src = p.join("source");
    fs::create_dir_all(&src).unwrap();
    let dest = p.join("dest");
    (p, src, dest)
}
fn request(dest: &Path, replace: bool) -> ExportRequest {
    ExportRequest {
        path: OsString::new(),
        output: Output::File(dest.into()),
        replace,
    }
}
fn options() -> TreeOptions {
    TreeOptions {
        recursive: true,
        verify: true,
        ..TreeOptions::default()
    }
}
fn run(src: &Path, dest: &Path, replace: bool) -> Outcome {
    let mut host = Host {
        root: src.into(),
        malicious: false,
    };
    transfer::export_tree(&request(dest, replace), &mut host, options()).unwrap()
}
fn count(report: &Json, status: &str) -> u64 {
    match report.get(status).unwrap() {
        Json::UInt(n) => *n,
        _ => panic!("count"),
    }
}
fn digest(p: &Path) -> String {
    let out = if cfg!(windows) {
        Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "(Get-FileHash -Algorithm SHA256 -LiteralPath '{}').Hash",
                p.display()
            ))
            .output()
            .expect("install PowerShell for SHA256 oracle")
    } else {
        Command::new("shasum")
            .args(["-a", "256"])
            .arg(p)
            .output()
            .expect("install Perl shasum for SHA256 oracle")
    };
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_ascii_lowercase()
}
#[test]
fn a_deep_tree_matches_host_digests_file_by_file() {
    let (root, src, dest) = scratch("deep");
    let mut relative = PathBuf::new();
    let mut files = Vec::new();
    for i in 0..24 {
        relative.push(format!("d{i}"));
        fs::create_dir(src.join(&relative)).unwrap();
        let f = relative.join("payload");
        fs::write(src.join(&f), vec![i as u8; 8193 + i]).unwrap();
        files.push(f);
    }
    let result = run(&src, &dest, false);
    assert_eq!(result.code, 0);
    assert_eq!(count(result.report.as_ref().unwrap(), "completed"), 49);
    for f in files {
        assert_eq!(digest(&src.join(&f)), digest(&dest.join(&f)));
    }
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn unsafe_names_and_failed_files_leave_completed_siblings_and_a_nonzero_report() {
    let (root, src, dest) = scratch("partial");
    fs::write(src.join("good"), b"good").unwrap();
    fs::write(src.join("broken"), b"bad").unwrap();
    let mut host = Host {
        root: src,
        malicious: true,
    };
    let result = transfer::export_tree(&request(&dest, false), &mut host, options()).unwrap();
    assert_eq!(result.code, 5);
    let report = result.report.unwrap();
    assert_eq!(count(&report, "completed"), 2);
    assert_eq!(count(&report, "refused"), if cfg!(windows) { 9 } else { 6 });
    assert_eq!(count(&report, "failed"), 1);
    assert_eq!(count(&report, "skipped"), 1);
    let text = report.to_compact();
    for reason in [
        "unreadable source blocks",
        "unsafe entry name",
        "unsupported entry type",
        "merged_directories",
    ] {
        assert!(text.contains(reason), "{text}");
    }
    assert_eq!(
        crate::bounded::small_file(dest.join("good")).unwrap(),
        b"good"
    );
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
    assert!(!root.join("good").exists());
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn existing_directories_merge_but_files_require_replace() {
    let (root, src, dest) = scratch("merge");
    fs::create_dir(&dest).unwrap();
    fs::create_dir(src.join("sub")).unwrap();
    fs::create_dir(dest.join("sub")).unwrap();
    fs::write(src.join("sub/file"), b"new").unwrap();
    fs::write(dest.join("sub/file"), b"old").unwrap();
    fs::write(dest.join("keep"), b"keep").unwrap();
    let refused = run(&src, &dest, false);
    assert_eq!(refused.code, 5);
    assert_eq!(count(refused.report.as_ref().unwrap(), "refused"), 1);
    assert_eq!(
        crate::bounded::small_file(dest.join("sub/file")).unwrap(),
        b"old"
    );
    let replaced = run(&src, &dest, true);
    assert_eq!(replaced.code, 0);
    let report = replaced.report.unwrap();
    assert_eq!(count(&report, "merged_directories"), 2);
    assert_eq!(
        crate::bounded::small_file(dest.join("sub/file")).unwrap(),
        b"new"
    );
    assert_eq!(
        crate::bounded::small_file(dest.join("keep")).unwrap(),
        b"keep"
    );
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn directories_need_recursive_and_depth_is_bounded() {
    let (root, src, dest) = scratch("depth");
    fs::create_dir(src.join("sub")).unwrap();
    fs::write(src.join("sub/file"), b"x").unwrap();
    let mut host = Host {
        root: src,
        malicious: false,
    };
    let e = transfer::export_tree(&request(&dest, false), &mut host, TreeOptions::default())
        .unwrap_err();
    assert!(e.message.contains("--recursive"));
    assert!(!dest.exists());
    let bounded = TreeOptions {
        max_depth: 1,
        ..options()
    };
    let result = transfer::export_tree(&request(&dest, false), &mut host, bounded).unwrap();
    assert_eq!(result.code, 5);
    assert_eq!(count(result.report.as_ref().unwrap(), "failed"), 1);
    assert!(!dest.join("sub/file").exists());
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn tree_arguments_document_defaults_and_merge_policy() {
    let cmd = || Cmd::new("export").args(transfer::export_args_with_tree());
    let mut help = cmd();
    let help = help.render_long_help().to_string();
    for word in ["--recursive", "--max-depth", "64", "merged"] {
        assert!(help.contains(word), "{help}");
    }
    let argv = "export / out --recursive --max-depth 3 --verify";
    let m = cmd().try_get_matches_from(argv.split_whitespace()).unwrap();
    let o = TreeOptions::from_matches(&m).unwrap();
    assert!(o.recursive && o.verify);
    assert_eq!(o.max_depth, 3);
    let m = cmd().try_get_matches_from(["export", "/", "out"]).unwrap();
    assert_eq!(
        TreeOptions::from_matches(&m).unwrap(),
        TreeOptions::default()
    );
}
#[cfg(unix)]
#[test]
fn an_existing_destination_symlink_cannot_redirect_the_tree() {
    let (root, src, dest) = scratch("symlink");
    let outside = root.join("outside");
    for p in [&dest, &outside] {
        fs::create_dir(p).unwrap();
    }
    fs::create_dir(src.join("sub")).unwrap();
    fs::write(src.join("sub/file"), b"x").unwrap();
    std::os::unix::fs::symlink(&outside, dest.join("sub")).unwrap();
    let result = run(&src, &dest, true);
    assert_eq!(result.code, 5);
    assert!(!outside.join("file").exists());
    fs::remove_dir_all(root).unwrap();
}

// An ordered driver fixture can expose both spellings even when the host
// holding the test checkout cannot. Destination lookup remains the OS oracle.
struct NamedTree {
    entries: Vec<(PathBuf, TreeKind)>,
    reads: Vec<PathBuf>,
    listings: Vec<PathBuf>,
}
impl NamedTree {
    fn new(entries: &[(&str, TreeKind)]) -> Self {
        Self {
            entries: entries.iter().map(|(p, k)| (p.into(), *k)).collect(),
            reads: Vec::new(),
            listings: Vec::new(),
        }
    }
    fn export(&mut self, dest: &Path, replace: bool) -> Outcome {
        transfer::export_tree(&request(dest, replace), self, options()).unwrap()
    }
}
impl TreeSource for NamedTree {
    fn metadata(&mut self, path: &Path) -> Result<TreeMetadata, CliError> {
        let (kind, inode) = if path.as_os_str().is_empty() {
            (TreeKind::Directory, 0)
        } else {
            let i = self.entries.iter().position(|(p, _)| p == path).unwrap();
            (self.entries[i].1, i as u64 + 1)
        };
        Ok(TreeMetadata {
            kind,
            size: path.to_str().unwrap().len() as u64,
            inode,
            accessed: None,
            modified: None,
        })
    }
    fn read_dir(&mut self, path: &Path) -> Result<Vec<TreeEntry>, CliError> {
        self.listings.push(path.into());
        let paths: Vec<_> = self
            .entries
            .iter()
            .filter(|(p, _)| p.parent() == Some(path))
            .map(|(p, _)| p.clone())
            .collect();
        paths
            .into_iter()
            .map(|p| {
                Ok(TreeEntry {
                    name: p.file_name().unwrap().into(),
                    metadata: self.metadata(&p)?,
                })
            })
            .collect()
    }
    fn read_file_at(
        &mut self,
        path: &Path,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, CliError> {
        self.reads.push(path.into());
        let portable = path.to_str().unwrap().replace('\\', "/");
        let data = portable.as_bytes();
        let data = &data[offset as usize..];
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        Ok(n)
    }
}
/// A path inside the image is joined with `/` on every host (#489): a driver
/// looks it up as given, so a Windows separator names nothing. The strings are
/// compared, because two `Path`s that differ only in separator are equal on
/// Windows.
#[test]
fn nested_image_paths_reach_the_source_and_the_report_with_forward_slashes() {
    let (root, _, dest) = scratch("image-separators");
    let mut tree = NamedTree::new(&[
        ("d", TreeKind::Directory),
        ("d/e", TreeKind::Directory),
        ("d/e/f", TreeKind::File),
    ]);
    let out = tree.export(&dest, true);
    let report = out.report.unwrap().to_compact();
    assert_eq!(out.code, 0, "{report}");
    let asked = |paths: &[PathBuf]| -> Vec<String> {
        paths
            .iter()
            .map(|path| path.to_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(asked(&tree.listings), ["", "d", "d/e"]);
    assert_eq!(asked(&tree.reads), ["d/e/f"]);
    assert!(report.contains(r#""path": "d/e/f""#), "{report}");
    fs::remove_dir_all(root).unwrap();
}
fn folds_case(dest: &Path) -> bool {
    fs::create_dir_all(dest).unwrap();
    let name = dest.join("CaseOracle");
    fs::write(&name, b"oracle").unwrap();
    let folds = dest.join("cASEoRACLE").try_exists().unwrap();
    if folds {
        assert_eq!(
            crate::bounded::small_file(dest.join("cASEoRACLE")).unwrap(),
            b"oracle"
        );
    }
    fs::remove_file(name).unwrap();
    folds
}
fn check_case_pair(dest: &Path, folding: bool, replace: bool) {
    assert_eq!(folds_case(dest), folding, "fixture has wrong case behavior");
    let mut tree = NamedTree::new(&[("README", TreeKind::File), ("readme", TreeKind::File)]);
    let saves = crate::saves::Saves::in_folder(dest);
    let out = tree.export(dest, replace);
    saves.expect(if folding {
        &[".README.#-#.partial", ""][..]
    } else {
        &[".README.#-#.partial", "", ".readme.#-#.partial", ""]
    });
    let report = out.report.unwrap();
    assert_eq!(
        out.code,
        if folding { 5 } else { 0 },
        "{}",
        report.to_compact()
    );
    assert_eq!(count(&report, "refused"), u64::from(folding));
    assert_eq!(count(&report, "failed"), 0);
    assert_eq!(
        crate::bounded::small_file(dest.join("README")).unwrap(),
        b"README"
    );
    assert_eq!(
        fs::read_dir(dest).unwrap().count(),
        if folding { 1 } else { 2 }
    );
    if folding {
        assert!(report.to_compact().contains("collides with README"));
        assert_eq!(tree.reads, [PathBuf::from("README")]);
    } else {
        assert_eq!(
            crate::bounded::small_file(dest.join("readme")).unwrap(),
            b"readme"
        );
    }
}
#[test]
fn case_variants_follow_the_destination_filesystem_with_and_without_replace() {
    let (root, _, dest) = scratch("case-pair");
    let folding = folds_case(&dest);
    for replace in [false, true] {
        check_case_pair(&dest.join(format!("replace-{replace}")), folding, replace);
    }
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn every_later_collision_names_the_first_source_entry() {
    let (root, _, dest) = scratch("case-many");
    let folding = folds_case(&dest);
    let mut tree = NamedTree::new(&[
        ("README", TreeKind::File),
        ("readme", TreeKind::File),
        ("ReadMe", TreeKind::File),
        ("sibling", TreeKind::File),
    ]);
    let saves = crate::saves::Saves::in_folder(&dest);
    let out = tree.export(&dest, true);
    let mut expected = vec![".README.#-#.partial", ""];
    if !folding {
        expected.extend([".readme.#-#.partial", "", ".ReadMe.#-#.partial", ""]);
    }
    expected.extend([".sibling.#-#.partial", ""]);
    saves.expect(&expected);
    drop(saves);
    let report = out.report.unwrap();
    assert_eq!(count(&report, "refused"), if folding { 2 } else { 0 });
    assert_eq!(
        crate::bounded::small_file(dest.join("README")).unwrap(),
        b"README"
    );
    assert_eq!(
        crate::bounded::small_file(dest.join("sibling")).unwrap(),
        b"sibling"
    );
    if folding {
        assert_eq!(
            report.to_compact().matches("collides with README").count(),
            2
        );
    }
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn colliding_directories_are_refused_before_their_children_are_listed() {
    let (root, _, dest) = scratch("case-dirs");
    let folding = folds_case(&dest);
    let mut tree = NamedTree::new(&[
        ("DIR", TreeKind::Directory),
        ("dir", TreeKind::Directory),
        ("DIR/first", TreeKind::File),
        ("dir/second", TreeKind::File),
    ]);
    let out = tree.export(&dest, true);
    assert_eq!(
        count(out.report.as_ref().unwrap(), "refused"),
        u64::from(folding)
    );
    assert_eq!(
        crate::bounded::small_file(dest.join("DIR/first")).unwrap(),
        b"DIR/first"
    );
    assert_eq!(tree.listings.contains(&PathBuf::from("dir")), !folding);
    assert_eq!(dest.join("dir/second").exists(), !folding);
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn collisions_are_scoped_to_each_destination_directory() {
    let (root, _, dest) = scratch("case-scope");
    let mut tree = NamedTree::new(&[
        ("one", TreeKind::Directory),
        ("two", TreeKind::Directory),
        ("one/README", TreeKind::File),
        ("two/readme", TreeKind::File),
    ]);
    assert_eq!(tree.export(&dest, true).code, 0);
    assert_eq!(
        crate::bounded::small_file(dest.join("one/README")).unwrap(),
        b"one/README"
    );
    assert_eq!(
        crate::bounded::small_file(dest.join("two/readme")).unwrap(),
        b"two/readme"
    );
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn duplicate_source_names_are_refused_even_on_case_sensitive_destinations() {
    let (root, _, dest) = scratch("case-duplicate");
    let mut tree = NamedTree::new(&[("same", TreeKind::File), ("same", TreeKind::File)]);
    let out = tree.export(&dest, true);
    let report = out.report.unwrap();
    assert_eq!(out.code, 5);
    assert_eq!(count(&report, "refused"), 1);
    assert!(report.to_compact().contains("collides with same"));
    assert_eq!(tree.reads, [PathBuf::from("same")]);
    assert_eq!(
        crate::bounded::small_file(dest.join("same")).unwrap(),
        b"same"
    );
    fs::remove_dir_all(root).unwrap();
}

/// The case oracle's own mounted image, and what removes it.
#[cfg(target_os = "macos")]
struct CaseVolume {
    // Held for their drops, in this order. The first detaches the node attach
    // reported, on every exit. The second owns the image file and the record
    // from which a later run reclaims it when this one is killed (#483).
    _volume: image_detach::AttachedImage,
    _owned: hdiutil_attachment::OwnedImage,
    image: PathBuf,
    mount: PathBuf,
}

#[cfg(target_os = "macos")]
fn case_volume(filesystem: &str, root: PathBuf) -> CaseVolume {
    // Creating the owner first reclaims what a dead run left attached. It is
    // declared before the volume, so it drops after it.
    let mut owned = hdiutil_attachment::OwnedImage::new("mounted", "oracle.sparseimage");
    // The whole-disk node `hdiutil attach` reported for this image. Only that
    // node is detached, so no other attached image is touched. `AttachedImage`
    // detaches it on every exit, including an assertion failure below.
    let mut volume =
        image_detach::AttachedImage::new(std::ffi::OsStr::new("/usr/bin/hdiutil"), root.clone());
    let image = owned.path.clone();
    let mount = root.join("mount");
    fs::create_dir(&mount).unwrap();
    let create = [
        "create",
        "-size",
        "32m",
        "-type",
        "SPARSE",
        "-fs",
        filesystem,
        "-volname",
        "core-case-oracle",
    ]
    .map(std::ffi::OsStr::new);
    image_create::create(std::ffi::OsStr::new("/usr/bin/hdiutil"), &create, &image)
        .unwrap_or_else(|error| panic!("hdiutil create is required for the case oracle: {error}"));
    let out = owned.attach(
        Command::new("hdiutil")
            .args(["attach", "-nobrowse", "-noautoopen", "-mountpoint"])
            .arg(&mount)
            .arg(&image),
    );
    assert!(out.status.success(), "attach failed: {out:?}");
    let device = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .find(|word| word.starts_with("/dev/disk"))
        .map(str::to_owned);
    volume.attached(image.clone(), mount.clone(), device.clone());
    assert!(device.is_some(), "attach named no device: {out:?}");
    CaseVolume {
        _volume: volume,
        _owned: owned,
        image,
        mount,
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mounted_case_folding_and_sensitive_images_decide_collision_policy() {
    for (filesystem, folding) in [("HFS+", true), ("Case-sensitive HFS+", false)] {
        let (root, _, _) = scratch(if folding {
            "hfs-folding"
        } else {
            "hfs-sensitive"
        });
        let volume = case_volume(filesystem, root);
        let mount = &volume.mount;
        for replace in [false, true] {
            check_case_pair(&mount.join(format!("replace-{replace}")), folding, replace);
        }
        assert!(
            times::check_precision(mount, &mount.join("times")),
            "HFS+ must exercise timestamp precision loss"
        );
    }
}

/// A run killed while its case image is attached runs no `Drop` (#483). The
/// next run reclaims that image, and no other.
#[cfg(target_os = "macos")]
mod killed_case_oracle {
    use super::*;
    use std::process::{Child, Stdio};
    use std::time::{Duration, Instant};

    const CHILD_TEST: &str = "transfer_tree::killed_case_oracle::case_oracle_child";
    const READY: &str = "FS_CORE_CASE_CHILD_READY";
    const MODE: &str = "FS_CORE_CASE_CHILD_MODE";
    const BOUND: Duration = Duration::from_secs(90);
    /// How long a run's image may take to appear in `hdiutil info` after the
    /// child reports the attach.
    const LISTING_LIMIT: Duration = Duration::from_secs(30);

    /// Asks `listed` until it answers true or `limit` has passed, and returns
    /// the last answer.
    fn await_listing(limit: Duration, mut listed: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if listed() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The whole-disk node `hdiutil info` lists for exactly this image.
    fn attached(image: &Path) -> Option<String> {
        let output = Command::new("/usr/bin/hdiutil")
            .arg("info")
            .output()
            .unwrap();
        assert!(output.status.success(), "hdiutil info failed: {output:?}");
        String::from_utf8(output.stdout)
            .unwrap()
            .split("================================================")
            .find(|record| {
                record.lines().any(|line| {
                    line.strip_prefix("image-path")
                        .and_then(|field| field.split_once(": "))
                        .is_some_and(|(_, path)| Path::new(path.trim()) == image)
                })
            })?
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .find(|word| word.starts_with("/dev/disk"))
            .map(str::to_owned)
    }

    /// One child run holding one case image. Dropping it ends the child and
    /// detaches its image if it is still attached, whatever the test found.
    struct Run {
        child: Child,
        image: PathBuf,
    }

    impl Run {
        fn start(root: &Path, label: &str, mode: &str) -> Self {
            let ready = root.join(format!("{label}.ready"));
            let log = root.join(format!("{label}.log"));
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD_TEST, "--nocapture"])
                .env("TMPDIR", root)
                .env(READY, &ready)
                .env(MODE, mode)
                .stdout(Stdio::from(fs::File::create(&log).unwrap()))
                .stderr(Stdio::from(
                    fs::File::options().append(true).open(&log).unwrap(),
                ))
                .spawn()
                .unwrap();
            let deadline = Instant::now() + BOUND;
            loop {
                if let Ok(image) = fs::read_to_string(&ready) {
                    let run = Self {
                        child,
                        image: PathBuf::from(image),
                    };
                    // A child's attach can return before `hdiutil info` in
                    // this process lists the image, so a run that stays
                    // attached is handed out only once it is listed.
                    if mode == "wait" {
                        assert!(
                            await_listing(LISTING_LIMIT, || attached(&run.image).is_some()),
                            "hdiutil info did not list {} within {LISTING_LIMIT:?}",
                            run.image.display()
                        );
                    }
                    return run;
                }
                let exited = child.try_wait().unwrap();
                if exited.is_some() || Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!(
                        "the {label} run attached no image ({exited:?}): {}",
                        fs::read_to_string(&log).unwrap()
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn succeeds(&mut self) {
            let deadline = Instant::now() + BOUND;
            loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    assert!(status.success(), "the child run failed: {status}");
                    return;
                }
                assert!(Instant::now() < deadline, "the child run did not exit");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    impl Drop for Run {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            if let Some(device) = attached(&self.image) {
                let output = Command::new("/usr/bin/hdiutil")
                    .args(["detach", "-force", &device])
                    .output()
                    .unwrap();
                if !output.status.success() {
                    eprintln!("could not detach this test's own image {device}: {output:?}");
                }
            }
        }
    }

    /// What the runs below execute. Without their environment there is no run
    /// to be.
    #[test]
    fn case_oracle_child() {
        let Some(ready) = std::env::var_os(READY) else {
            return;
        };
        let mode = std::env::var(MODE).unwrap();
        let (root, _, _) = scratch("killed-case");
        let volume = case_volume("HFS+", root);
        // Renamed into place, so the parent never reads half a path.
        let partial = PathBuf::from(&ready).with_extension("partial");
        fs::write(&partial, volume.image.to_str().unwrap()).unwrap();
        fs::rename(partial, &ready).unwrap();
        if mode == "wait" {
            // Bounded, so a child nothing killed ends and detaches by itself.
            std::thread::sleep(BOUND * 2);
        }
    }

    #[test]
    fn the_next_run_reclaims_a_killed_runs_case_image_and_no_other() {
        let root = std::env::temp_dir().join(format!("core-case-kill-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let mut killed = Run::start(&root, "killed", "wait");
        let live = Run::start(&root, "live", "wait");
        killed.child.kill().expect("SIGKILL the run");
        assert!(!killed.child.wait().unwrap().success());
        assert!(
            attached(&killed.image).is_some(),
            "the killed run left nothing attached, so this proves nothing"
        );
        let mut next = Run::start(&root, "next", "drop");
        next.succeeds();
        assert_eq!(
            attached(&killed.image),
            None,
            "the next run left the killed run's image attached"
        );
        assert!(
            attached(&live.image).is_some(),
            "the next run detached a live run's image"
        );
        assert_eq!(
            attached(&next.image),
            None,
            "a finished run stayed attached"
        );
        drop((killed, live, next));
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn link_arguments_are_opt_in_and_accept_only_links() {
    use transfer::LinkOptions;
    let cmd = || Cmd::new("export").args(transfer::export_args_with_links());
    let m = cmd()
        .try_get_matches_from(["export", "/", "out", "--preserve=links"])
        .unwrap();
    assert!(LinkOptions::from_matches(&m).unwrap().preserve_links);
    let m = cmd().try_get_matches_from(["export", "/", "out"]).unwrap();
    assert_eq!(
        LinkOptions::from_matches(&m).unwrap(),
        LinkOptions::default()
    );
    assert!(cmd()
        .try_get_matches_from(["export", "/", "out", "--preserve=all"])
        .is_err());
    let m = Cmd::new("export")
        .args(transfer::export_args_with_tree())
        .try_get_matches_from(["export", "/", "out"])
        .unwrap();
    assert_eq!(
        LinkOptions::from_matches(&m).unwrap(),
        LinkOptions::default()
    );
}

mod times {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use transfer::{LinkOptions, TimeOptions};

    fn matches(args: &[&str]) -> fs_core::cli::clap::ArgMatches {
        Cmd::new("export")
            .args(transfer::export_args_with_times())
            .try_get_matches_from(args)
            .unwrap()
    }
    fn export(host: &mut dyn TreeSource, dest: &Path, preserve: bool) -> Outcome {
        transfer::export_tree_with_times(
            &request(dest, false),
            host,
            options(),
            LinkOptions::default(),
            TimeOptions {
                preserve_times: preserve,
            },
        )
        .unwrap()
    }
    fn set_times(p: &Path, accessed: SystemTime, modified: SystemTime) {
        let mut opts = fs::OpenOptions::new();
        opts.read(true).write(true);
        #[cfg(unix)]
        if p.is_dir() {
            opts.write(false);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.access_mode(0x180).custom_flags(0x02000000);
        }
        opts.open(p)
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_accessed(accessed)
                    .set_modified(modified),
            )
            .unwrap();
    }
    fn host(root: &Path) -> Host {
        Host {
            root: root.into(),
            malicious: false,
        }
    }
    struct ClockTree {
        inner: NamedTree,
        time: Option<SystemTime>,
    }
    impl TreeSource for ClockTree {
        fn metadata(&mut self, p: &Path) -> Result<TreeMetadata, CliError> {
            let mut m = self.inner.metadata(p)?;
            m.accessed = self.time;
            m.modified = self.time;
            Ok(m)
        }
        fn read_dir(&mut self, p: &Path) -> Result<Vec<TreeEntry>, CliError> {
            let mut entries = self.inner.read_dir(p)?;
            for e in &mut entries {
                e.metadata = self.metadata(&p.join(&e.name))?;
            }
            Ok(entries)
        }
        fn read_file_at(
            &mut self,
            p: &Path,
            offset: u64,
            buf: &mut [u8],
        ) -> Result<usize, CliError> {
            self.inner.read_file_at(p, offset, buf)
        }
    }
    fn clock(time: Option<SystemTime>) -> ClockTree {
        ClockTree {
            inner: NamedTree::new(&[("payload", TreeKind::File)]),
            time,
        }
    }

    #[test]
    fn time_arguments_are_opt_in_and_combine_with_links() {
        for args in [
            vec!["export", "/", "out", "--preserve=times,links"],
            vec!["export", "/", "out", "--preserve=times", "--preserve=links"],
        ] {
            let m = matches(&args);
            assert!(TimeOptions::from_matches(&m).unwrap().preserve_times);
            assert!(LinkOptions::from_matches(&m).unwrap().preserve_links);
        }
        let m = matches(&["export", "/", "out", "--preserve=times"]);
        assert!(!LinkOptions::from_matches(&m).unwrap().preserve_links);
        let m = matches(&["export", "/", "out", "--preserve=links"]);
        assert!(!TimeOptions::from_matches(&m).unwrap().preserve_times);
        let m = matches(&["export", "/", "out"]);
        assert_eq!(
            TimeOptions::from_matches(&m).unwrap(),
            TimeOptions::default()
        );
        let m = Cmd::new("export")
            .args(transfer::export_args_with_tree())
            .try_get_matches_from(["export", "/", "out"])
            .unwrap();
        assert_eq!(
            TimeOptions::from_matches(&m).unwrap(),
            TimeOptions::default()
        );
    }

    #[test]
    fn file_and_directory_times_match_the_host_after_all_children_are_published() {
        let (root, src, dest) = scratch("times-tree");
        fs::create_dir(src.join("sub")).unwrap();
        fs::write(src.join("sub/payload"), b"content").unwrap();
        let accessed = UNIX_EPOCH + Duration::from_secs(946684800);
        let modified = accessed + Duration::from_secs(3600);
        for name in ["sub/payload", "sub", ""] {
            set_times(&src.join(name), accessed, modified);
        }
        let expected: Vec<_> = ["", "sub", "sub/payload"]
            .into_iter()
            .map(|name| {
                let m = fs::metadata(src.join(name)).unwrap();
                (name, m.accessed().unwrap(), m.modified().unwrap())
            })
            .collect();
        let out = export(&mut host(&src), &dest, true);
        assert_eq!(out.code, 0, "{:?}", out.report);
        assert_eq!(count(out.report.as_ref().unwrap(), "completed"), 3);
        for (name, a, m) in expected {
            let actual = fs::metadata(dest.join(name)).unwrap();
            assert_eq!(actual.accessed().unwrap(), a, "access time of {name}");
            assert_eq!(actual.modified().unwrap(), m, "modification time of {name}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn default_exports_leave_times_to_the_host() {
        let (root, _, dest) = scratch("times-default");
        let old = UNIX_EPOCH + Duration::from_secs(946684800);
        let out = export(&mut clock(Some(old)), &dest, false);
        assert_eq!(out.code, 0);
        for name in ["", "payload"] {
            let m = fs::metadata(dest.join(name)).unwrap();
            assert_ne!(m.modified().unwrap(), old);
            assert_ne!(m.accessed().unwrap(), old);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pre_epoch_times_are_reported_for_each_item() {
        let (root, _, dest) = scratch("times-negative");
        let time = UNIX_EPOCH - Duration::from_secs(1);
        let out = export(&mut clock(Some(time)), &dest, true);
        let report = out.report.unwrap();
        assert!(report.to_compact().contains("pre-epoch"), "{report:?}");
        assert_eq!(count(&report, "completed") + count(&report, "failed"), 2);
        if out.code == 0 {
            for name in ["", "payload"] {
                let m = fs::metadata(dest.join(name)).unwrap();
                assert_eq!(m.modified().unwrap(), time);
                assert_eq!(m.accessed().unwrap(), time);
            }
        }
        assert!(dest.join("payload").is_file());
        fs::remove_dir_all(root).unwrap();
    }

    pub(super) fn check_precision(root: &Path, dest: &Path) -> bool {
        let time = UNIX_EPOCH + Duration::new(946684800, 1);
        let probe = root.join("oracle");
        fs::write(&probe, b"oracle").unwrap();
        set_times(&probe, time, time);
        let oracle = fs::metadata(&probe).unwrap();
        let out = export(&mut clock(Some(time)), dest, true);
        let report = out.report.unwrap();
        let loses_precision =
            oracle.modified().unwrap() != time || oracle.accessed().unwrap() != time;
        assert_eq!(out.code, u8::from(loses_precision), "{report:?}");
        assert_eq!(count(&report, "failed"), u64::from(loses_precision) * 2);
        assert_eq!(
            report.to_compact().contains("not preserved exactly"),
            loses_precision,
            "{report:?}"
        );
        for name in ["", "payload"] {
            let actual = fs::metadata(dest.join(name)).unwrap();
            assert_eq!(actual.modified().unwrap(), oracle.modified().unwrap());
            assert_eq!(actual.accessed().unwrap(), oracle.accessed().unwrap());
        }
        loses_precision
    }

    #[test]
    fn destination_precision_loss_is_reported_instead_of_silent_rounding() {
        let (root, _, dest) = scratch("times-resolution");
        check_precision(&root, &dest);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unavailable_source_times_are_reported_without_inventing_values() {
        let (root, _, dest) = scratch("times-unavailable");
        let out = export(&mut clock(None), &dest, true);
        assert_eq!(out.code, 0);
        let report = out.report.unwrap();
        assert_eq!(
            report
                .to_compact()
                .matches("source times unavailable")
                .count(),
            2
        );
        assert!(dest.join("payload").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_revisited_directory_is_reported_as_loop_without_another_listing() {
    struct LoopTree(usize);
    impl TreeSource for LoopTree {
        fn metadata(&mut self, _: &Path) -> Result<TreeMetadata, CliError> {
            Ok(TreeMetadata {
                kind: TreeKind::Directory,
                size: 0,
                inode: 7,
                accessed: None,
                modified: None,
            })
        }
        fn read_dir(&mut self, _: &Path) -> Result<Vec<TreeEntry>, CliError> {
            self.0 += 1;
            assert_eq!(self.0, 1, "the repeated inode was enumerated");
            Ok(vec![TreeEntry {
                name: "again".into(),
                metadata: self.metadata(Path::new(""))?,
            }])
        }
        fn read_file_at(&mut self, _: &Path, _: u64, _: &mut [u8]) -> Result<usize, CliError> {
            panic!("a directory cannot be read as a file")
        }
    }
    let (root, _, dest) = scratch("links-loop");
    for preserve_links in [false, true] {
        let dest = dest.with_extension(preserve_links.to_string());
        let mut source = LoopTree(0);
        let out = transfer::export_tree_with_links(
            &request(&dest, false),
            &mut source,
            options(),
            transfer::LinkOptions { preserve_links },
        )
        .unwrap();
        assert_eq!(out.code, 5);
        let report = out.report.unwrap();
        assert_eq!(count(&report, "refused"), 1);
        assert!(report.to_compact().contains("loop"));
        assert_eq!(source.0, 1);
        assert!(!dest.join("again").exists());
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
mod links {
    use super::*;
    use std::os::unix::{
        ffi::OsStringExt,
        fs::{symlink, MetadataExt},
    };

    struct LinksHost {
        host: Host,
        reads: usize,
    }
    impl TreeSource for LinksHost {
        fn metadata(&mut self, p: &Path) -> Result<TreeMetadata, CliError> {
            let mut m = self.host.metadata(p)?;
            m.inode = fs::symlink_metadata(self.host.root.join(p)).unwrap().ino();
            Ok(m)
        }
        fn read_dir(&mut self, p: &Path) -> Result<Vec<TreeEntry>, CliError> {
            let mut entries = self.host.read_dir(p)?;
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            for entry in &mut entries {
                entry.metadata = self.metadata(&p.join(&entry.name))?;
            }
            Ok(entries)
        }
        fn symbolic_link(&mut self, p: &Path) -> Result<Option<transfer::SymbolicLink>, CliError> {
            let p = self.host.root.join(p);
            if fs::symlink_metadata(&p).unwrap().file_type().is_symlink() {
                Ok(Some(transfer::SymbolicLink {
                    target: fs::read_link(p).unwrap(),
                    target_is_directory: false,
                }))
            } else {
                Ok(None)
            }
        }
        fn read_file_at(
            &mut self,
            p: &Path,
            offset: u64,
            buf: &mut [u8],
        ) -> Result<usize, CliError> {
            self.reads += 1;
            self.host.read_file_at(p, offset, buf)
        }
    }
    fn source(root: &Path) -> LinksHost {
        LinksHost {
            host: Host {
                root: root.into(),
                malicious: false,
            },
            reads: 0,
        }
    }
    fn export(host: &mut LinksHost, dest: &Path, replace: bool) -> Outcome {
        transfer::export_tree_with_links(
            &request(dest, replace),
            host,
            options(),
            transfer::LinkOptions {
                preserve_links: true,
            },
        )
        .unwrap()
    }
    fn hard_links(src: &Path) {
        fs::create_dir(src.join("sub")).unwrap();
        fs::write(src.join("a"), b"shared data").unwrap();
        fs::hard_link(src.join("a"), src.join("b")).unwrap();
        fs::hard_link(src.join("a"), src.join("sub/c")).unwrap();
    }

    #[test]
    fn three_names_share_one_destination_inode_and_one_source_read() {
        let (root, src, dest) = scratch("links-hard");
        hard_links(&src);
        let mut host = source(&src);
        let out = export(&mut host, &dest, false);
        assert_eq!(out.code, 0, "{:?}", out.report);
        assert_eq!(host.reads, 1);
        let first = fs::metadata(dest.join("a")).unwrap();
        assert_eq!(first.nlink(), 3);
        for name in ["a", "b", "sub/c"] {
            let m = fs::metadata(dest.join(name)).unwrap();
            assert_eq!((m.dev(), m.ino()), (first.dev(), first.ino()));
            assert_eq!(
                crate::bounded::small_file(dest.join(name)).unwrap(),
                b"shared data"
            );
        }
        assert!(out
            .report
            .unwrap()
            .to_compact()
            .contains("hard link preserved"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn default_copies_hard_links_separately_and_refuses_symbolic_links() {
        let (root, src, dest) = scratch("links-default");
        hard_links(&src);
        symlink("a", src.join("symbolic")).unwrap();
        let mut host = source(&src);
        let out = transfer::export_tree(&request(&dest, false), &mut host, options()).unwrap();
        assert_eq!(out.code, 5);
        let report = out.report.unwrap();
        assert_eq!(count(&report, "refused"), 1);
        assert!(report
            .to_compact()
            .contains("hard link copied as separate file"));
        assert!(report.to_compact().contains("--preserve=links"));
        assert_eq!(host.reads, 3);
        for name in ["a", "b", "sub/c"] {
            assert_eq!(fs::metadata(dest.join(name)).unwrap().nlink(), 1);
        }
        assert!(fs::symlink_metadata(dest.join("symbolic")).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn symbolic_targets_remain_byte_identical_and_escape_warnings_do_not_follow_them() {
        let (root, src, dest) = scratch("links-symbolic");
        fs::create_dir(src.join("sub")).unwrap();
        let targets = [
            ("relative", PathBuf::from("missing")),
            ("absolute", root.join("outside")),
            ("escape", PathBuf::from("../outside")),
            ("sub/inside", PathBuf::from("../missing")),
            (
                "raw",
                PathBuf::from(OsString::from_vec(b"missing-\xff".to_vec())),
            ),
        ];
        for (name, target) in &targets {
            symlink(target, src.join(name)).unwrap();
        }
        let mut host = source(&src);
        let out = export(&mut host, &dest, false);
        assert_eq!(out.code, 0, "{:?}", out.report);
        assert_eq!(host.reads, 0);
        for (name, target) in &targets {
            assert_eq!(fs::read_link(dest.join(name)).unwrap(), *target);
        }
        let text = out.report.unwrap().to_compact();
        assert_eq!(text.matches("target escapes DEST").count(), 2, "{text}");
        assert!(!root.join("outside").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_folder_of_a_copied_link_is_asked_to_be_saved() {
        let (root, src, dest) = scratch("links-saves");
        symlink("missing", src.join("symbolic")).unwrap();
        let saves = crate::saves::Saves::in_folder(&root);
        let out = export(&mut source(&src), &dest, false);
        assert_eq!(out.code, 0, "{:?}", out.report);
        saves.expect(&["dest"]);
        drop(saves);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn replace_publishes_both_link_types_over_existing_regular_files() {
        let (root, src, dest) = scratch("links-replace");
        hard_links(&src);
        symlink("missing", src.join("symbolic")).unwrap();
        fs::create_dir(&dest).unwrap();
        for name in ["a", "b", "symbolic"] {
            fs::write(dest.join(name), b"old").unwrap();
        }
        let out = export(&mut source(&src), &dest, true);
        assert_eq!(out.code, 0, "{:?}", out.report);
        assert_eq!(fs::metadata(dest.join("a")).unwrap().nlink(), 3);
        assert_eq!(
            fs::read_link(dest.join("symbolic")).unwrap(),
            Path::new("missing")
        );
        assert_eq!(
            fs::read_dir(&dest).unwrap().count(),
            4,
            "staging entries leaked"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn links_never_replace_unasked_or_redirect_through_destination_symlinks() {
        let (root, src, dest) = scratch("links-refusal");
        hard_links(&src);
        symlink("missing", src.join("symbolic")).unwrap();
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("b"), b"keep").unwrap();
        fs::create_dir(dest.join("symbolic")).unwrap();
        let out = export(&mut source(&src), &dest, false);
        assert_eq!(count(out.report.as_ref().unwrap(), "refused"), 2);
        assert_eq!(crate::bounded::small_file(dest.join("b")).unwrap(), b"keep");
        fs::remove_file(dest.join("b")).unwrap();
        symlink(root.join("outside"), dest.join("b")).unwrap();
        let out = export(&mut source(&src), &dest, true);
        assert_eq!(count(out.report.as_ref().unwrap(), "refused"), 2);
        assert!(!root.join("outside").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_first_copy_does_not_become_a_hard_link_anchor() {
        let (root, src, dest) = scratch("links-failed");
        fs::write(src.join("broken"), b"shared data").unwrap();
        fs::hard_link(src.join("broken"), src.join("good")).unwrap();
        fs::hard_link(src.join("broken"), src.join("last")).unwrap();
        let mut host = source(&src);
        let out = export(&mut host, &dest, false);
        assert_eq!(out.code, 5);
        assert_eq!(count(out.report.as_ref().unwrap(), "failed"), 1);
        assert_eq!(host.reads, 2);
        assert!(!dest.join("broken").exists());
        assert_eq!(fs::metadata(dest.join("good")).unwrap().nlink(), 2);
        assert_eq!(
            crate::bounded::small_file(dest.join("last")).unwrap(),
            b"shared data"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn name_probes_are_not_predictable_from_pid_and_counter() {
    let (root, src, dest) = scratch("probe-squat");
    fs::create_dir(&dest).unwrap();
    fs::write(src.join("file"), b"data").unwrap();
    let pid = std::process::id();
    for n in 0..1000u32 {
        fs::create_dir(dest.join(format!(".core-name-probe-{pid}-{n}"))).unwrap();
    }
    let result = run(&src, &dest, false);
    assert_eq!(result.code, 0);
    assert_eq!(
        crate::bounded::small_file(dest.join("file")).unwrap(),
        b"data"
    );
    fs::remove_dir_all(root).unwrap();
}
