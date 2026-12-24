### Added

- **`scripts/io-mark.sh` says what a CI step cost the disks.** Called between steps, it prints what the step wrote, how long it took, its write requests per second, and the share of that time the whole machine stalled on I/O. It says so when a figure cannot be measured, never fails, and can be called for a step its time limit stopped.
