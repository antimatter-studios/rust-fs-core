### Added

- **A driver can list a directory in pages of bounded size.** A driver that can page in bounded memory answers true from `FileAPI::pages_directories` and implements `read_dir_page`, which returns at most the entries asked for and a `DirCursor` to resume from, and `node_identity`. The conformance checks compare its pages, order and objects with its listings. Other drivers need no change, and their `read_dir_page` is `ApiError::Unsupported`.
- `FileAPI::visit_dir` calls a visitor with each entry of a directory, page by page where the driver pages and from one `read_dir` otherwise. Path lookup uses it.
