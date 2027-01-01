### Fixed

- **`release-tag.sh` names the missing `workflows` permission when a tag push is refused for touching `.github/workflows/`.** The refusal no longer tells the operator to fetch the tags and run again when the token lacks the permission; `docs/release-by-tag.md` records that the tag-pushing token must be a GitHub App installation token with Workflows: Read and write, or a classic PAT with the `workflow` scope.
