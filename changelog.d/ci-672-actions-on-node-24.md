### Added

- **A check that no action targets a deprecated Node.js.** `scripts/check-actions-node24.sh`, run in place, reads a repository's `.github` and names each action older than its first Node.js 24 release (#672).

### Changed

- **The shared workflows and `install-chore` run on Node.js 24.** `release-cli.yml`, `driver-job.yml` and `install-chore` use `cache` v6.1.0, `upload-artifact` v7.0.2 and `download-artifact` v8.0.2, which need runner 2.327.1 or newer. A downloaded artifact whose hash does not match now fails the job instead of warning (#672).
