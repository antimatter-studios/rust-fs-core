### Added

- **`cargo-tool-outage` builds a cargo tool from crates.io when GitHub's
  release storage is down.** It goes before `taiki-e/install-action`, which
  only retries the host that is down, and does nothing while that host answers.

### Fixed

- **`driver-job.yml`'s semver job survives an outage of the release storage.**
  It builds `cargo-semver-checks` from crates.io instead of failing.
