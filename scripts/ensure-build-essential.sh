#!/usr/bin/env bash
# Runner images often already have the compiler and linker package.
set -euo pipefail

if [[ $(dpkg-query -W -f='${db:Status-Eflag} ${db:Status-Status}' build-essential 2>/dev/null) == 'ok installed' ]]; then
    echo "build-essential is already installed"
    exit 0
fi

sudo apt-get -o APT::Update::Error-Mode=any update
sudo apt-get install -y build-essential
