### Added

- **`scripts/nosync-run.sh` runs a cargo command whose test programs force nothing to the disk**, Linux only. It is only for tests that start command-line tools, in files a repository has read and found to prove nothing about a save. The library it loads is built from source for the run and is never part of the crate. `scripts/nosync-check.sh` holds a repository's lists of the files that run so and of the files that prove saves.
