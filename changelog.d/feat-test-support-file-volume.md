### Added

- **`test_support::FileVolume` keeps a test's volume on disk, never in memory** (feature `test-support`). It is a sparse file of a fixed length in the temporary directory (marked sparse on Windows too), opened as a `FileDevice` and removed when dropped. `snapshot()` is a sparse copy on disk, and `differences()` / `same_as()` compare two volumes a mebibyte at a time. `read()` refuses anything past 16 MiB: a test reads structures, never an image. The family's suites held 300 MiB volumes as in-memory sector maps, 923 MB in one test process on the Windows runner.
