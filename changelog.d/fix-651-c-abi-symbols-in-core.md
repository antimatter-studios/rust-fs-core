### Changed

- **The C ABI symbol check lives in rust-fs-core.** Drivers run `../rust-fs-core/scripts/check-c-abi-symbols.sh` in place, and `family-check.sh` refuses a committed copy (#651).
