#!/usr/bin/env python3
"""Resolve named Linux test images from a trusted TOML recipe manifest."""

import argparse
import fcntl
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


class Images:
    def __init__(self, manifest, cache):
        self.root = manifest.resolve().parent
        self.entries = tomllib.loads(manifest.read_text(encoding="utf-8"))["disk"]
        self.cache = cache.resolve()
        self.resolved = {}

    def resolve(self, name, parents=()):
        if name in self.resolved:
            return self.resolved[name]
        if name in parents:
            raise ValueError(f"fixture dependency cycle: {' -> '.join((*parents, name))}")
        try:
            path, key = self.build(name, (*parents, name))
        except (KeyError, OSError, ValueError, subprocess.CalledProcessError) as error:
            raise ValueError(f"{name}: {error}") from error
        self.resolved[name] = (path, key)
        return path, key

    def build(self, name, parents):
        if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]*", name):
            raise ValueError("invalid fixture name")
        entry = self.entries[name]
        if "image" in entry:
            if entry.keys() != {"image", "sha256"}:
                raise ValueError("stored fixtures require image and sha256")
            path = (self.root / entry["image"]).resolve()
            key = sha256(path)
            if key != entry["sha256"]:
                raise ValueError(f"{path} SHA-256 is {key}, expected {entry['sha256']}")
            return path, key

        if entry.keys() - {"script", "args", "from", "inputs", "tools"}:
            raise ValueError("unknown recipe field")
        script = self.root / entry["script"]
        parent, parent_key = self.resolve(entry["from"], parents) if "from" in entry else (None, None)
        fingerprint = {
            "format": 1,
            "recipe": entry,
            "script": sha256(script),
            "parent": parent_key,
            "copy_tool": subprocess.check_output(["cp", "--version"]).hex() if parent else None,
            "inputs": [sha256(self.root / path) for path in entry.get("inputs", [])],
            "tools": [
                subprocess.check_output(command, cwd=self.root, stderr=subprocess.STDOUT).hex()
                for command in entry.get("tools", [])
            ],
        }
        key = hashlib.sha256(json.dumps(fingerprint, sort_keys=True).encode()).hexdigest()
        self.cache.mkdir(parents=True, exist_ok=True)
        destination = self.cache / f"{key}-{name}.img"
        with destination.with_suffix(".lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            if not destination.exists():
                with tempfile.TemporaryDirectory(prefix=f".{name}-", dir=self.cache) as staging:
                    output = Path(staging) / "image"
                    if parent is not None:
                        subprocess.run(
                            ["cp", "--reflink=auto", "--sparse=always", parent, output],
                            check=True,
                        )
                        output.chmod(0o600)
                    subprocess.run(
                        ["bash", script, output, *entry.get("args", [])],
                        cwd=self.root,
                        stdout=2,
                        check=True,
                    )
                    if output.is_symlink() or not output.is_file() or not output.stat().st_size:
                        raise ValueError("recipe did not produce a regular nonempty image")
                    output.chmod(0o444)
                    output.replace(destination)
        return destination, key


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--cache", type=Path, required=True)
    parser.add_argument("names", nargs="+")
    args = parser.parse_args()
    try:
        images = Images(args.manifest, args.cache)
        for name in args.names:
            path, _ = images.resolve(name)
            print(path)
    except (KeyError, OSError, TypeError, ValueError) as error:
        parser.exit(1, f"fixture-image: {error}\n")


if __name__ == "__main__":
    main()
