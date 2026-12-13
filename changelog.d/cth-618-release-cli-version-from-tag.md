### Added

- **`release-cli.yml` releases a repository whose tags are the version.** A
  caller passing `version-from-tag: true` has each packaging leg write the
  tag's version into its checkout before the build, so the tools answer
  `--version` with the tag, and takes the release notes from the tagged pull
  request's `changelog.d/` fragment instead of a `CHANGELOG.md` section. Off by
  default, so every current caller is unchanged. `release-set-version.sh` also
  finds Python 3 named `python`, as a Windows runner's Git Bash may have it.
