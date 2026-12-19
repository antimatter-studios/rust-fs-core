### Fixed

- **`--expect` leaves an existing harness sibling at the named commit.** An existing sibling on `main` behind the named commit fast-forwards to that commit rather than to `origin/main`'s newer tip, and a detached sibling is moved to it, so the checkout is the commit verified against `refs/tags/latest`.
