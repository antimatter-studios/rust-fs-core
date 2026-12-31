### Added

- **A tag-versioned release's features page is rendered from its tags and fragments.** `scripts/features-publish.sh [COMMIT]` applies the commit's `features.d/` fragments to the frozen `docs/features.md` and maps each `Unreleased (#N)` to the `vX.Y.Z` tag on pull request N's commit, leaving the committed page untouched; `docs/release-by-tag.md` records the publication step.
