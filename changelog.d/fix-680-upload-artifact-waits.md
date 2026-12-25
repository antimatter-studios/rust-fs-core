### Added

- **The `upload-artifact` action waits for the artifact service before it
  uploads.** `actions/upload-artifact` gives up at once when its connection is
  refused, so a moment's outage failed a job whose tests had passed. The action
  waits up to 120 seconds, prints each refused attempt with its time, and then
  uploads once. A missing file is an error unless the caller says otherwise.
