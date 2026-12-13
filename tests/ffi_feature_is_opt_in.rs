//! The C ABI is a cargo feature a consumer asks for, not one it inherits.
//!
//! `src/ffi.rs` is compiled into every build, and each of its functions is
//! `#[no_mangle] extern "C"` (`fs_core_device_close`, `fs_core_file_open`,
//! `fs_core_last_error_message`, and the rest). A Rust application that links
//! two rust-fs-core versions — which is what happens while the drivers move
//! from one line to the next at different times — defines every one of those
//! symbols twice: the macOS linker accepts it, and GNU ld and lld on Linux
//! refuse (`duplicate symbol: fs_core_device_close`). Captain Salvage hit it
//! with the FAT driver on one line beside exFAT and NTFS on another, and hid
//! it with `-Wl,--allow-multiple-definition` (rust-fs-core#474, #620).
//!
//! So the C ABI belongs behind its own feature, on by the static-library and
//! C-header builds that ship it and off for every Rust consumer — the same
//! shape `cli`, `layers` and `test-support` already have. Each half is
//! refused here rather than left to a driver's build to notice:
//!
//! - the feature exists, and no Rust-consumer feature turns it on;
//! - `src/lib.rs` compiles `pub mod ffi` only behind it;
//! - `chore staticlib` builds with it on, so `include/fs_core.h` still names
//!   every `fs_core_*` function `header_names_the_built_library` reads.
//!
//! **Both files are PARSED, not scanned.** `Cargo.toml` is TOML and
//! `chores.yml` is YAML: a line scan refuses spellings both accept —
//! `ffi = []` beside `ffi = [ ]`, a quoted key, or a command written as a
//! block sequence entry. `tests/header_names_the_built_library.rs` reads
//! `chores.yml` with the same YAML parser for the same reason.
//!
//! `src/lib.rs` is the exception, and deliberately: it is Rust, and there is
//! no parser for it here. The attribute is required to sit on the line above
//! the declaration, which is how `cli`, `layers` and `test-support` are
//! already written, so the assertion has one spelling to accept.

use std::path::Path;

fn read(rel: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

fn manifest() -> toml::Table {
    read("Cargo.toml").parse().expect("Cargo.toml is not TOML")
}

/// The features a `cargo` command line turns on, however it spells them.
fn enabled_features(command: &str) -> Vec<String> {
    let args: Vec<&str> = command.split_whitespace().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if let Some(rest) = args[i].strip_prefix("--features=") {
            out.extend(rest.split(',').map(str::to_owned));
        } else if args[i] == "--features" || args[i] == "-F" {
            if let Some(value) = args.get(i + 1) {
                out.extend(value.split(',').map(str::to_owned));
            }
            i += 1;
        }
        i += 1;
    }
    out
}

/// `[features]`, and the `ffi` feature among them.
#[test]
fn there_is_an_ffi_feature_and_no_rust_consumer_feature_turns_it_on() {
    let manifest = manifest();
    let features = manifest["features"].as_table().expect("[features]");
    assert!(
        features.contains_key("ffi"),
        "Cargo.toml declares no `ffi` feature, so the C ABI is in every build"
    );

    // The features a Rust consumer asks for by name. `cli` is the CLI, and
    // `layers` and `test-support` are the driver and helper APIs; none of
    // them is a consumer of the C ABI.
    for name in ["default", "cli", "layers", "test-support"] {
        let Some(value) = features.get(name) else {
            continue;
        };
        let listed: Vec<&str> = value
            .as_array()
            .unwrap_or_else(|| panic!("[features] {name} is not an array"))
            .iter()
            .map(|v| {
                v.as_str()
                    .unwrap_or_else(|| panic!("[features] {name} holds a non-string"))
            })
            .collect();
        assert!(
            !listed.contains(&"ffi"),
            "`{name}` turns the C ABI on, and every Rust consumer of it would define \
             the `fs_core_*` symbols"
        );
    }
}

/// `src/lib.rs`, and the one line that decides whether `src/ffi.rs` is compiled.
#[test]
fn the_ffi_module_is_compiled_only_with_the_ffi_feature() {
    // A Windows checkout writes this file with CRLF, and the assertion below
    // reads the two lines as text. Normalize the line endings rather than
    // spell both, so the requirement is still that the attribute is the line
    // immediately above the declaration -- on every checkout.
    let lib = read("src/lib.rs").replace("\r\n", "\n");
    assert_eq!(
        lib.matches("pub mod ffi;").count(),
        1,
        "src/lib.rs declares `pub mod ffi` once, or not at all"
    );
    assert!(
        lib.contains("#[cfg(feature = \"ffi\")]\npub mod ffi;"),
        "`pub mod ffi;` is compiled with no `#[cfg(feature = \"ffi\")]` above it, so \
         every Rust consumer defines the `fs_core_*` symbols"
    );
}

/// `chores.yml`'s `staticlib` task: the build that ships the C ABI.
#[test]
fn the_staticlib_task_builds_with_the_ffi_feature_on() {
    use saphyr::{LoadableYamlNode, Yaml};

    let chores = read("chores.yml");
    let docs = Yaml::load_from_str(&chores).expect("chores.yml is not YAML");
    let doc = docs.first().expect("chores.yml is empty");
    // as_mapping_get, not indexing: saphyr's Index PANICS on a missing key, so
    // a task that has been renamed would abort the test rather than report
    // that the build it guards is gone.
    let cmds = doc
        .as_mapping_get("tasks")
        .and_then(|tasks| tasks.as_mapping_get("staticlib"))
        .and_then(|task| task.as_mapping_get("cmds"))
        .expect("chores.yml declares tasks.staticlib.cmds");
    let cmds = cmds
        .as_sequence()
        .expect("tasks.staticlib.cmds is a sequence");

    let build = cmds
        .iter()
        .filter_map(Yaml::as_str)
        .find(|c| c.split_whitespace().next() == Some("cargo") && c.contains("build"))
        .expect("tasks.staticlib.cmds has no cargo build");
    assert!(
        enabled_features(build).iter().any(|f| f == "ffi"),
        "the static-library build does not turn the `ffi` feature on, so the header \
         it ships names no `fs_core_*` function: {build}"
    );
}
