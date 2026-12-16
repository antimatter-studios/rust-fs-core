### Fixed

- A Windows mount check treats a volume that answers `ERROR_INVALID_PARAMETER` (87) as gone only when a fresh listing no longer names it, so a virtual disk being attached or detached no longer fails an unrelated transfer.
