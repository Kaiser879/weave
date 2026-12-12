#!/usr/bin/env python3
"""Run the complete local M0/M1 gate and retain its direct output."""

from datetime import datetime, timezone
from pathlib import Path
import platform
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
COMMANDS = [
    ["cargo", "fmt", "--check"],
    ["cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings"],
    ["cargo", "test", "--locked", "--", "--include-ignored"],
    ["cargo", "build", "--locked"],
    [str(ROOT / "target/debug/weave"), "backend-probe", "--editor"],
    [sys.executable, "experiments/tmux_probe.py"],
    [sys.executable, "scripts/capture_prototype.py"],
]


def main():
    evidence = ROOT / "target/verification/prototype-verification.txt"
    evidence.parent.mkdir(parents=True, exist_ok=True)
    with evidence.open("w") as log:
        def record(text):
            print(text, flush=True)
            log.write(text + "\n")
            log.flush()

        record(f"Started {datetime.now(timezone.utc).isoformat()}")
        record(platform.platform())
        for command in COMMANDS:
            record("\n$ " + " ".join(command))
            result = subprocess.run(
                command, cwd=ROOT, stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT, text=True, timeout=120,
            )
            record(result.stdout.rstrip())
            if result.returncode:
                record(f"FAIL exit={result.returncode}")
                return result.returncode
            record("PASS")
        for name, size, options in [
            ("minimal-100x25", "100x25", ["--minimal"]),
            ("minimal-three-columns", "100x25", ["--minimal", "--script", "workspace-full,right,spawn"]),
            ("framed-80x24", "80x24", []),
            ("framed-160x48", "160x48", []),
            ("resize-history", "100x25", ["--script", "workspace-full,right,spawn,consume,expel,workspace-zoom,resize-80x24,restore"]),
        ]:
            command = [str(ROOT / "target/debug/weave"), "prototype", "--snapshot", size, "--geometry", *options]
            output = subprocess.check_output(command, cwd=ROOT, text=True, timeout=10)
            (ROOT / f"target/verification/prototype-captures/{name}.tsv").write_text(output)
        record("\nVERIFIED backend probes and prototype checks.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
