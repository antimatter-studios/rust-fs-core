### Added

- **A tree export lists a wide folder in pages of bounded size.** A source that can page in bounded memory answers true from `TreeSource::pages_directories` and implements `read_dir_page`, which returns a `TreePage` of at most the children asked for and a `TreeCursor` to resume from. The export and its progress totals then hold one page per folder level instead of whole folders, plus 16 bytes per 256 children to compare the two readings a wide folder gets. A folder whose second reading fails or differs is reported as failed, and nothing of the page that differs is copied. Other sources need no change.
- `TreeSource::visit_dir` calls a visitor with each child of a folder, page by page where the source pages and from one `read_dir` otherwise.
