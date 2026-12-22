### Added

- **`keep-chore.yml` keeps a copy of chore on the default branch.** A
  repository whose runs on `main` are rare calls it on a schedule, so its pull
  requests have a copy to fall back on.

### Fixed

- **`install-chore` survives an outage of the release storage.** A verified
  tarball is kept in `actions/cache`, and when the newest release cannot be
  named or downloaded the most recent kept copy is checked against its SHA-256
  and installed, with a warning naming its version and the reason.
