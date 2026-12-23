### Added

- **The `install-jq` action installs the newest jq, verified.** It checks the
  download against its release's own checksums, keeps the copy in
  `actions/cache`, and installs that copy, checked again, when the release
  storage is down, with a warning naming its version and the reason.
- **`keep-jq.yml` keeps a copy of jq on the default branch.** A repository
  whose runs on `main` do not install jq calls it on a schedule, so its pull
  requests have a copy to fall back on.
