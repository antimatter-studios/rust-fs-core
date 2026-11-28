### Added

- **Shared scripts for releases versioned by tags.** `release-version.sh`,
  `release-tag.sh`, `release-set-version.sh`, `release-notes.sh` and
  `changelog-publish.sh` tag each merged `feat:` or `fix:` pull request, start
  its release, write the version into the CI checkout and generate the notes and
  the changelog, with no release commit. No repository uses them until it
  adopts them (`docs/release-by-tag.md`).
- **The semver check can take its bump from the pull request title.** Set
  `SEMVER_CHECK_PR_TITLE`; without it the check reads `Cargo.toml` as before.
