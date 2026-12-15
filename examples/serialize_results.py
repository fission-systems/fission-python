#!/usr/bin/env python3
"""Serialize Fission analysis results to JSON.

Usage:
    python examples/serialize_results.py <binary> [--output out.json]
"""

from __future__ import annotations

import argparse
import json
import pathlib
import sys

import fission


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("--output")
    args = parser.parse_args()

    with fission.load(args.binary) as binary:
        info = binary.info()
        functions = binary.functions()
        if not functions:
            payload = {"info": info.to_dict(), "functions": []}
        else:
            address = functions[0].address
            payload = {
                "info": info.to_dict(),
                "functions": [fn.to_dict() for fn in functions[:10]],
                "disassembly": [
                    insn.to_dict() for insn in binary.disassemble(address, count=8)
                ],
                "cfg": binary.cfg(address).to_dict(),
                "decompilation": binary.decompile(address).to_dict(),
            }

    text = json.dumps(payload, indent=2, ensure_ascii=False)
    if args.output:
        pathlib.Path(args.output).write_text(text + "\n", encoding="utf-8")
        print(f"Wrote {args.output}")
    else:
        print(text)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except fission.FissionError as error:
        print(f"error: {error}", file=sys.stderr)
        raise SystemExit(1)
