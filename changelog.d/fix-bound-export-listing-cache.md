### Fixed
- The progress prepass retains at most an 8 MiB budget of directory listings and rereads uncached listings during the transfer. Exports also avoid keeping the per-file hard-link index unless link preservation was requested.
