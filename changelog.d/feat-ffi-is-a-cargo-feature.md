### Changed

- **The C ABI is behind an `ffi` feature a consumer asks for.** `fs_core::ffi`
  used to be compiled into every build, so a Rust application that linked two
  rust-fs-core versions — what happens while the drivers move from one line to
  the next at different times — defined every `fs_core_*` symbol twice, which
  the macOS linker accepted and GNU ld and lld on Linux refused. The
  static-library and C-header builds turn the feature on, so `include/fs_core.h`
  still names every function; no Rust consumer inherits it.
