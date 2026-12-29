### Added

- **A check that no action targets a deprecated Node.js.** `scripts/check-actions-node24.sh`, run in place, reads a repository's `.github` and names each action older than its first Node.js 24 release (#672).

### Changed

- **Every action under `.github` runs on Node.js 24.** `checkout` moves to v7.0.1, `cache` to v6.1.0, `upload-artifact` to v7.0.2 and `download-artifact` to v8.0.2, which need runner 2.327.1 or newer; the shared workflows and composite actions pin exact commits with their release beside them, and the repository's own workflows use the current major tags (#672).
- **A downloaded artifact whose hash does not match now fails the job instead of warning** (#672).
