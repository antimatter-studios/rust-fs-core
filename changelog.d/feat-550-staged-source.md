### Added

- **A known-length staged source streams large file inputs in bounded memory.**
  `StagedSource` uses a regular host file in place or spools a nonseekable
  reader into an unlinked host file in `CHUNK` reads, `FileSink::preflight`
  refuses oversized input before staging, and `import_stream_known` applies the
  existing atomic publish transaction with documented replacement and
  mid-write failure semantics.
