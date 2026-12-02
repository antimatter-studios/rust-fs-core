### Added

- **`test_support::saves` checks which files a test asks to be saved, and does not save them** (feature `test-support`). A test turns it on for a folder of its own with `Saves::in_folder`, and `expect` names the files. Every other save in the program is made. It counts on Linux; elsewhere all saves are made.
