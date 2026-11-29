//! The C ABI is opt-in: `fs_core_*` exports reach a Rust consumer only when
//! it asks for them.
//!
//! `src/ffi.rs` defines `#[no_mangle] extern "C"` functions. Compiled into
//! every build, they are defined twice in any Rust graph that links two
//! versions of this crate, and GNU ld and lld refuse the duplicate symbols
//! (#474). So the module sits behind the `ffi` feature, which turns on no
//! dependency and is not a default. The consumers that need the C ABI --
//! the static library and the C header, and the CI jobs that test them --
//! enable it by name.
//!
//! Three things are checked, each against the file it lives in: the
//! feature exists, is empty and is not a default; the module is compiled
//! only under it; and every build that exercises the module names it.

use std::path::Path;

fn read(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn ffi_is_an_empty_feature_and_not_a_default() {
    let manifest: toml::Table = read("Cargo.toml").parse().unwrap();
    let features = manifest["features"].as_table().expect("[features]");
    let ffi = features
        .get("ffi")
        .and_then(toml::Value::as_array)
        .expect("[features] ffi must be a list");
    assert!(
        ffi.is_empty(),
        "ffi turns on something: {ffi:?}; it must add no dependency"
    );
    if let Some(default) = features.get("default").and_then(toml::Value::as_array) {
        assert!(
            !default.iter().any(|v| v.as_str() == Some("ffi")),
            "ffi is a default feature; every Rust consumer would link the C ABI"
        );
    }
}

#[test]
fn the_c_abi_module_is_compiled_only_under_the_ffi_feature() {
    let lib = read("src/lib.rs");
    let lines: Vec<&str> = lib.lines().map(str::trim).collect();
    let at = lines
        .iter()
        .position(|l| *l == "pub mod ffi;")
        .expect("src/lib.rs must declare `pub mod ffi;`");
    assert!(at > 0, "`pub mod ffi;` opens the file; no cfg gates it");
    assert_eq!(
        lines[at - 1],
        r#"#[cfg(feature = "ffi")]"#,
        "`pub mod ffi;` must sit directly under the ffi cfg gate"
    );
}

#[test]
fn every_build_that_exercises_the_c_abi_names_the_ffi_feature() {
    // `cli,layers` is the feature list every test, lint and doc job already
    // names. `ffi` must ride along on each of them, or the module is not
    // compiled there and its tests fall out of the executed-test floor.
    for file in [".github/workflows/ci.yml", "chores.yml"] {
        for (n, line) in read(file).lines().enumerate() {
            if line.contains("--features cli,layers") {
                assert!(
                    line.contains("--features cli,layers,ffi"),
                    "{file}:{} runs without the ffi feature: {}",
                    n + 1,
                    line.trim()
                );
            }
        }
    }
    // The static library is the C ABI's whole reason to exist. Built
    // without ffi it exports nothing and the C header describes nothing.
    let chores = read("chores.yml");
    assert!(
        chores.contains("cargo build --release --target {{.TRIPLE}} --features ffi"),
        "chores.yml staticlib builds libfs_core.a without the ffi feature"
    );
}
