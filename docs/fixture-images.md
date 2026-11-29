# On-demand test images

On Linux with Python 3.11 or newer and GNU coreutils, run:

```sh
python3 scripts/fixture-image.py --manifest path/to/disks.toml --cache /path/to/cache fixture-name
```

A manifest is trusted test code. Each `[disk.NAME]` entry declares either
`image` and `sha256` for an exact stored image, or a `script` invoked with the
output path and optional `args`. A recipe with `from` receives a sparse writable
copy of its parent at the output path. Relative paths and the recipe's working
directory are relative to the manifest. Declare other recipe inputs in
`inputs` and tool version commands in `tools` so changes invalidate the cache.

The resolver prints image paths in the order requested. Generated images are
read-only and are published after a successful recipe. Tests that write must
make their own sparse copy. Give the same cache directory to parallel tests
to share builds. Use a run-specific directory for a disposable cache or
retain it on the Linux guest for warm runs. Remove a cache only after its
users finish.

The XFS proof uses a fresh `mkfs.xfs` seed with one checksum shared by both
arms. It compares the eager three-image build with a cold and a warm
one-image request, then verifies all three generated images byte for byte.
It logs cache allocation and elapsed time before the remaining images are
requested. The seed has its own timing and directory. The XFS tools check that
the seed is sound and that the damaged primary magic prevents identification.
