### Added

- **`release-cli.yml` takes a `crate` input, off by default.** With `crate: true` it refuses to publish a release that has no `.crate` attached.

### Fixed

- **A driver's release becomes public only when its tools are attached.** `release-cli.yml` creates the release as a draft, or completes the draft its caller made, and publishes it after every asset is stored. It becomes latest only when no published release has a higher version. A caller that creates the release itself must create it with `--draft`, in the same change that moves its pin to this version.
