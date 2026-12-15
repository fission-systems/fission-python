#!/usr/bin/env python3
"""Basic Fission Python SDK walkthrough.

Usage:
    python examples/basic_analysis.py /path/to/binary
"""

from __future__ import annotations

import sys

import fission


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} <binary>", file=sys.stderr)
        return 2

    binary = fission.load(sys.argv[1])
    info = binary.info()
    print(f"Path:       {info.path}")
    print(f"Format:     {info.format} ({info.arch}, {info.bits}-bit)")
    print(f"Entry:      {info.entry}")
    print(f"Image base: {info.image_base_hex}")
    print(
        f"Functions:  {info.function_count} ({info.import_count} imports, {info.export_count} exports)"
    )

    functions = binary.functions()
    if not functions:
        print("No functions discovered.")
        return 0

    first = functions[0]
    print(f"\nFirst function: {first.name} @ {first.address_hex} ({first.size} bytes)")

    print("\nDisassembly:")
    for instruction in binary.disassemble(first.address, count=8):
        print(f"  {instruction.address_hex:>10}  {instruction.bytes_hex:<24}  {instruction.text}")

    try:
        result = binary.decompile(first.address)
    except fission.FissionError as error:
        print(f"\nDecompilation failed: {error}")
        return 1
    print(f"\nDecompilation of {result.name}:")
    print(result.code)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
