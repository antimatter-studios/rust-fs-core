#!/usr/bin/env bash
set -euo pipefail

truncate -s 400M "$1"
mkfs.xfs -f -d agcount=4 -L fixtureproof "$1"
