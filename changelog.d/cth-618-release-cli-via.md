### Fixed

- `release-cli.yml` installs the C toolchain with `ci-ensure-packages.sh --via sudo` on each package leg, so a caller pinning a core that no longer elevates on its own (0.6.0 and later) no longer fails `apt-get update` as the runner's user.
