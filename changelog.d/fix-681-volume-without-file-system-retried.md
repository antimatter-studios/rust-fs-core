### Fixed

- **A Windows volume that has no file system yet no longer fails an unrelated transfer.** The mount check asks every mounted volume, and one that answered 1005, as a volume does before it is formatted, stopped the transfer at once. It is now asked again like a volume that is going away, and one that is still listed and still answers 1005 after the tries stops the transfer as before.
