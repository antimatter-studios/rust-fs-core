#!/usr/bin/env bash
set -euo pipefail

dd if=/dev/zero of="$1" bs=1 count=4 seek="$2" conv=notrunc status=none
