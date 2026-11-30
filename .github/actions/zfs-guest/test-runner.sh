#!/usr/bin/env bash
set -euo pipefail

case "${1##*/}" in
    fs_core-*|file_device_edge_cases-*)
        # These binaries check that mode 0444 prevents opening a file for
        # writing. Test binaries that write to the host share keep DAC override.
        exec setpriv --bounding-set=-dac_override -- "$@"
        ;;
esac
exec "$@"
