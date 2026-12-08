#!/usr/bin/env python3
"""Rule #1 guard: no game data, build output or local notes in the repo.

Checks every tracked file (so it also catches files added in older commits of
the branch). Fails on:
  - the local notes files (context.md, agents.md, tasks.md) and target/;
  - file types that only come from game files, builds or runs;
  - any file over the size limit (the biggest legitimate files are
    hand-written replacement shaders of about 3 MB).

Usage (from the repo root):
    python .github/scripts/repo_hygiene.py
"""

from __future__ import annotations

import os
import subprocess
import sys

MAX_BYTES = 5 * 1024 * 1024

NOTES = {"context.md", "agents.md", "tasks.md"}

# Game archives and packages, binaries, compiled shaders, captures, caches and
# logs. None of these belong in the source tree.
FORBIDDEN_EXT = {
    ".rpf", ".xvd", ".xex", ".ttpf", ".pak", ".bk2",
    ".exe", ".dll", ".pdb", ".lib", ".obj", ".exp", ".sys",
    ".dxil", ".dxbc", ".cso", ".spv",
    ".dds", ".ktx", ".png", ".jpg", ".jpeg", ".tga", ".bmp",
    ".wav", ".xma", ".opus", ".ogg",
    ".log", ".dmp", ".mdmp", ".pix", ".wpix", ".tracy", ".nvdbg",
    ".zip", ".7z", ".rar",
}

# Data files that are part of the source.
ALLOWED = {"crates/larp-formats/src/bcpack-tables.bin"}
ALLOWED_EXT_EXTRA_BIN = {".bin"}


def main() -> int:
    files = subprocess.check_output(["git", "ls-files", "-z"], text=True).split("\0")
    problems = []
    for path in filter(None, files):
        low = path.lower()
        name = low.rsplit("/", 1)[-1]
        ext = os.path.splitext(name)[1]
        if path in ALLOWED:
            continue
        if "/" not in low and name in NOTES:
            problems.append(f"{path}: local notes file (never committed)")
        elif low.startswith("target/"):
            problems.append(f"{path}: build output")
        elif ext in FORBIDDEN_EXT or ext in ALLOWED_EXT_EXTRA_BIN:
            problems.append(f"{path}: {ext} files do not belong in the repo (rule #1)")
        elif os.path.isfile(path) and os.path.getsize(path) > MAX_BYTES:
            size = os.path.getsize(path) / 1024 / 1024
            problems.append(f"{path}: {size:.1f} MiB is over the {MAX_BYTES // 1024 // 1024} MiB limit")

    if problems:
        print("Repo hygiene check failed:")
        for p in problems:
            print("  " + p)
        print("\nIf a file is legitimate source, add it to ALLOWED in .github/scripts/repo_hygiene.py.")
        return 1
    print(f"OK: {len([f for f in files if f])} tracked files checked.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
