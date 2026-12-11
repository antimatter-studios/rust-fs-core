### Fixed

- **The macOS image teardown waits for Spotlight before giving up.** A
  freshly mounted HFS+ image is busy while `mds` indexes it, and that holds
  `hdiutil detach` for seconds. The test helper retried for about 1.2 s before
  `-force`, so a test that had passed every assertion could still fail in its
  own cleanup with `hdiutil: couldn't eject "disk5" - Resource busy`, and the
  image stayed attached. Twelve attempts with the same growing backoff are
  about 15 s, and `-force` still starts at the fourth.
