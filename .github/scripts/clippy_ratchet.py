#!/usr/bin/env python3
"""Run clippy and fail only on warnings that are not in the baseline.

The workspace has warnings from before CI existed (see
`.github/clippy-baseline.json`), so `-D warnings` cannot be the gate yet. This
check counts warnings per (file, lint) and fails if any count goes above the
baseline. When you fix old warnings, run with `--update` so the baseline
shrinks and they cannot come back.

Usage (from the repo root, on Windows; the code is Windows-only):
    python .github/scripts/clippy_ratchet.py
    python .github/scripts/clippy_ratchet.py --update
    python .github/scripts/clippy_ratchet.py -- --features larp/diagnostics

Arguments after `--` go to `cargo clippy` in place of the defaults.
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import subprocess
import sys

DEFAULT_ARGS = ["--workspace", "--release", "--all-targets"]
BASELINE = os.path.join(os.path.dirname(__file__), "..", "clippy-baseline.json")


def collect(cargo_args: list[str]):
    cmd = ["cargo", "clippy", *cargo_args, "--message-format=json"]
    print("$", " ".join(cmd), flush=True)
    proc = subprocess.Popen(
        cmd, stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace"
    )
    seen = set()
    counts: collections.Counter[str] = collections.Counter()
    rendered: dict[str, list[str]] = collections.defaultdict(list)
    errors = 0
    assert proc.stdout is not None
    for line in proc.stdout:
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if msg.get("reason") != "compiler-message":
            continue
        m = msg["message"]
        if m["level"] == "error":
            errors += 1
            sys.stdout.write(m.get("rendered") or m["message"])
            continue
        if m["level"] != "warning" or not m.get("spans"):
            continue
        span = next((s for s in m["spans"] if s.get("is_primary")), m["spans"][0])
        file = span["file_name"].replace("\\", "/")
        code = (m.get("code") or {}).get("code") or m["message"]
        # The same warning comes once for the lib and once for its test
        # target; count it once.
        ident = (file, span["line_start"], span["column_start"], code)
        if ident in seen:
            continue
        seen.add(ident)
        key = f"{file}::{code}"
        counts[key] += 1
        rendered[key].append(m.get("rendered") or m["message"])
    rc = proc.wait()
    if rc != 0 or errors:
        raise SystemExit(f"cargo clippy failed (exit {rc}, {errors} error(s))")
    return counts, rendered


def main() -> int:
    argv = sys.argv[1:]
    cargo_args = DEFAULT_ARGS
    if "--" in argv:
        i = argv.index("--")
        argv, cargo_args = argv[:i], argv[i + 1 :]
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--update", action="store_true", help="rewrite the baseline")
    args = ap.parse_args(argv)

    counts, rendered = collect(cargo_args)

    if args.update:
        with open(BASELINE, "w", encoding="utf-8", newline="\n") as f:
            json.dump(dict(sorted(counts.items())), f, indent=2)
            f.write("\n")
        print(f"Baseline written: {sum(counts.values())} warning(s) in {len(counts)} group(s).")
        return 0

    with open(BASELINE, encoding="utf-8") as f:
        base: dict[str, int] = json.load(f)

    over = {k: n for k, n in counts.items() if n > base.get(k, 0)}
    fixed = {k: base[k] - counts.get(k, 0) for k in base if counts.get(k, 0) < base[k]}
    print(f"clippy warnings: baseline {sum(base.values())}, now {sum(counts.values())}")

    if fixed:
        print(f"\n{sum(fixed.values())} baseline warning(s) are gone. Run with --update to lock that in.")

    if not over:
        print("OK: no new clippy warnings.")
        return 0

    print("\nNew clippy warnings (file::lint  now > baseline):")
    for k, n in sorted(over.items()):
        print(f"  {k}  {n} > {base.get(k, 0)}")
        for r in rendered[k]:
            print("\n".join("      " + l for l in r.rstrip().splitlines()))
    return 1


if __name__ == "__main__":
    sys.exit(main())
