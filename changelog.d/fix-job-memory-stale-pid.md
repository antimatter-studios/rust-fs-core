### Fixed

- The job memory sampler's `start` removes the previous sampler's pid file
  before it starts its own. The wait for the file to appear therefore waits
  for the sampler it had just made; before, a second start returned at once on
  the old file, and `report` then stopped the pid written there — a dead
  process, or, once the kernel reused the number, one that was not the sampler
  — while the sampler this run had started kept running. A CI job starts it
  once, so nothing here saw it; two runs on one host do, because the state
  file defaults to a file under `TMPDIR`, and the drivers' tests (which start
  it several times in one sandbox) met it as "the sampler N outlived the
  report" in the family's `rust-fs-xfs` run 48951861375.
