"""Locate the Moondata runtime for the development launcher and its tests."""

import json
import os
import subprocess
import sys
from pathlib import Path


def moonframe_root():
    if os.environ.get("MOONFRAME_ROOT"):
        return Path(os.environ["MOONFRAME_ROOT"]).resolve()
    version = subprocess.check_output(["rustc", "-vV"], text=True, timeout=15)
    host = next(line.split()[1] for line in version.splitlines() if line.startswith("host:"))
    command = [
        "cargo", "metadata", "--locked", "--format-version", "1",
        "--filter-platform", host, "--features", "sheprd-gpui/moondata",
    ]
    if "--offline" in sys.argv:
        command.append("--offline")
    packages = json.loads(subprocess.check_output(command, timeout=60))["packages"]
    package = next(p for p in packages if p["name"] == "moonframe")
    return Path(package["manifest_path"]).parents[2]


if __name__ == "__main__":
    root = moonframe_root()
    if not (root / "runtimes/moondata/provider.py").is_file():
        sys.exit("Set MOONFRAME_ROOT to a Moonframe checkout with Moondata")
    print(root)
