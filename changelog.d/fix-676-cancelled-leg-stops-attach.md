### Fixed

- **A package leg that gets no runner stops `release-cli.yml` at once.** The attach job no longer starts after a cancelled leg, so the run completes and `gh run rerun --failed` can run the lost leg again. Before, the attach job waited for a runner although it could only fail.
