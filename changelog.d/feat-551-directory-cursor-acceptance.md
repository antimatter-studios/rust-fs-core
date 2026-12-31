### Changed

- **Directory listings state their native on-disk order and how callers discover paging.** `FileAPI::read_dir`, `FileAPI::read_dir_page`, `TreeSource::read_dir` and `TreeSource::read_dir_page` keep the format's on-disk order, and `pages_directories()` tells callers which formats page in bounded memory.
