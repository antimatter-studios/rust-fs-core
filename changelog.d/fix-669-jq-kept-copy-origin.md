### Fixed

- **`install-jq` refuses a kept copy its release does not vouch for.** The copy
  was checked against a SHA-256 from the same cache entry, so replacing both
  went unnoticed. It must now match the digest the releases API publishes, or
  the release's `sha256sum.txt`. When neither host answers, the copy is still
  installed, with a warning that nothing outside the cache vouches for it.
