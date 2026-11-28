### Added

- `PrimitiveAPI::alternate_copies` lets drivers list a structure's journal,
  log or mirror copies with their locations and recorded sequence or time.
  The primitive conformance suite checks that each listed copy reads through
  `read_extent`.
