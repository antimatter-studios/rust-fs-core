### Fixed

- **A Windows volume that disappears is also recognised when it answers "no longer available" (os error 55) or "not ready" (21).** Only 433 and 1167 were. As with those, it is left out only if a fresh listing no longer names it. If it is still listed and still fails, the check stops with the error, as before.
- **A Windows volume that was left out and comes back is asked again.** It was never asked a second time, so a volume in use could be ignored. A volume is now left out only after two listings in a row without it.
