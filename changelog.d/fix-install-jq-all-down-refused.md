### Fixed

- **`install-jq` refuses a kept copy when every host is down.** With neither the releases API nor the release storage answering, nothing outside the cache could tell a verified copy from a replaced one with a rewritten SHA-256; the copy is now refused and the job fails unless a later download recovers.
