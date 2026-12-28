### Fixed

- Local exports stage privately with unpredictable names, preserve a replaced destination's mode, ownership where permitted and access ACL, and verify and publish from the open file instead of reopening a staging path.
- The C ABI rejects read and write requests whose length exceeds `isize::MAX` or whose offset plus length overflows `u64` as `OutOfBounds` before constructing a slice.
- The Linux mount-state probe resolves `zpool` only from fixed absolute locations instead of `PATH`.
