#!/usr/bin/env python3
"""Fail only on rustfmt diffs that a change adds.

Most of the code was written by hand, before `rustfmt.toml` was enforced, so
`cargo fmt --check` on the whole tree reports thousands of diffs. Rewriting
all of them at once would make every port from upstream or a fork conflict.
This check runs rustfmt on the base revision and on the working tree, and
fails if the working tree has a diff that the base does not. In practice:
code you add or touch must be formatted; code you leave alone may stay as is.

A diff is compared by its file and its removed/added lines only (not its line
number or context lines), so code that only moved, or new code next to an old
unformatted block, does not count as new.

Usage (from the repo root):
    python .github/scripts/fmt_ratchet.py --base origin/Development
    python .github/scripts/fmt_ratchet.py --base main --show
"""

from __future__ import annotations

import argparse
import collections
import os
import re
import shutil
import subprocess
import sys
import tempfile

DIFF_HEADER = re.compile(r"^Diff in (.+?):(\d+):\s*$")


def run_fmt(root: str) -> str:
    """`cargo fmt --check` output for the workspace at `root`."""
    proc = subprocess.run(
        ["cargo", "fmt", "--all", "--", "--check", "--color", "never"],
        cwd=root,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    # Exit 1 just means "diffs found". Anything else (parse error, missing
    # toolchain) is a real failure.
    if proc.returncode not in (0, 1):
        sys.stderr.write(proc.stderr)
        raise SystemExit(f"cargo fmt failed in {root} (exit {proc.returncode})")
    return proc.stdout


def rel(path: str, root: str) -> str:
    if path.startswith("\\\\?\\"):
        path = path[4:]
    try:
        # realpath on both sides: on Windows the temp dir can come back as an
        # 8.3 short name while rustfmt prints the long one.
        path = os.path.relpath(os.path.realpath(path), os.path.realpath(root))
    except ValueError:
        pass
    return path.replace("\\", "/")


def hunks(output: str, root: str):
    """Yield (file, line, changed_lines, full_text) for each rustfmt diff."""
    file = line = None
    body: list[str] = []

    def flush():
        if file is not None:
            changed = tuple(l.rstrip() for l in body if l[:1] in "+-")
            return (file, line, changed, "\n".join(body))
        return None

    for raw in output.splitlines():
        m = DIFF_HEADER.match(raw)
        if m:
            h = flush()
            if h:
                yield h
            file, line, body = rel(m.group(1), root), int(m.group(2)), []
        elif file is not None:
            body.append(raw)
    h = flush()
    if h:
        yield h


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--base", required=True, help="git revision to compare against")
    ap.add_argument("--show", action="store_true", help="print the full new diffs")
    args = ap.parse_args()

    root = subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip()
    base_sha = subprocess.check_output(["git", "rev-parse", args.base], text=True, cwd=root).strip()

    tmp = tempfile.mkdtemp(prefix="fmt-base-")
    try:
        subprocess.run(
            ["git", "worktree", "add", "--detach", "--quiet", tmp, base_sha],
            cwd=root,
            check=True,
        )
        base_out = run_fmt(tmp)
        base = collections.Counter((f, c) for f, _, c, _ in hunks(base_out, tmp))
    finally:
        subprocess.run(["git", "worktree", "remove", "--force", tmp], cwd=root)
        shutil.rmtree(tmp, ignore_errors=True)

    head_out = run_fmt(root)
    new = []
    for f, line, changed, text in hunks(head_out, root):
        key = (f, changed)
        if base[key] > 0:
            base[key] -= 1
        else:
            new.append((f, line, text))

    total_base = sum(1 for _ in hunks(base_out, tmp))
    total_head = sum(1 for _ in hunks(head_out, root))
    print(f"rustfmt diffs: base {base_sha[:10]} = {total_base}, working tree = {total_head}")

    if not new:
        print("OK: no new formatting diffs.")
        return 0

    print(f"\n{len(new)} new formatting diff(s). Format the code you added or touched:")
    for f, line, text in new:
        print(f"  {f}:{line}")
        if args.show or os.environ.get("CI"):
            print("\n".join("      " + l for l in text.splitlines()))
    print(
        "\nTip: `rustfmt --edition 2024 <file>` formats a whole file; for a file that is"
        "\notherwise unformatted, apply only the hunks listed above by hand."
    )
    return 1


if __name__ == "__main__":
    sys.exit(main())
