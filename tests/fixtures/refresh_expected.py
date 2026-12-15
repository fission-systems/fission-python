#!/usr/bin/env python3
"""Refresh CLI-parity JSON snapshots from a Fission CLI 1.2.0 binary."""

from __future__ import annotations

import json
import pathlib
import subprocess
import sys

FIXTURES = {
    "elf_x64_ground_truth.elf": "0x201470",
    "pe_x64_planted.exe": "0x140001000",
    "macho_x64_calls": "0x1000005a0",
}


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} <fission_cli>", file=sys.stderr)
        return 2
    cli = sys.argv[1]
    root = pathlib.Path(__file__).parent
    out = root / "expected"
    out.mkdir(exist_ok=True)
    for name, address in FIXTURES.items():
        path = root / name
        commands = {
            "info": [cli, "info", str(path), "--json"],
            "list": [cli, "list", str(path), "--json"],
            "disasm": [cli, "disasm", str(path), "--addr", address, "--count", "5", "--json"],
            "decomp": [cli, "decomp", str(path), "--addr", address, "--json"],
        }
        for kind, command in commands.items():
            result = subprocess.run(command, capture_output=True, text=True, check=True)
            data = json.loads(result.stdout)
            target = out / f"{name}.{kind}.json"
            target.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        print(f"updated {name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
