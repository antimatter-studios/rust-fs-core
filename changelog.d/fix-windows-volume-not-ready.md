### Fixed

- **A Windows volume that disappears is also recognised when it answers "no longer available" (os error 55) or "not ready" (21).** Only 433 and 1167 were. As with those, it is left out only if a fresh listing no longer names it. If it is still listed and still fails, the check stops with the error, as before.
