### Fixed

- **release-cli uploads the release notes after the tag-version fragment writes them.** A caller passing `version-from-tag: true` no longer stops on a missing `notes/release-notes.md` before the step that writes it, so `attach` runs and the linux-arm64 tarball is published with the other legs.
