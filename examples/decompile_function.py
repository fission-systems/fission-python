#!/usr/bin/env python3
"""Decompile one function by name or address.

Usage:
    python examples/decompile_function.py <binary> <name|0xaddr> [--prehir]
"""

from __future__ import annotations

import argparse
import sys

import fission


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("target", help="function name or address (0x...)")
    parser.add_argument("--prehir", action="store_true")
    parser.add_argument("--language", choices=["c", "go", "rust"], default="c")
    args = parser.parse_args()

    options = fission.AnalysisOptions(prehir=args.prehir, output_language=args.language)
    binary = fission.load(args.binary, options=options)

    try:
        address = fission.parse_address(args.target)
        result = binary.decompile(address)
    except fission.InvalidAddressError:
        result = binary.decompile(name=args.target)

    print(f"// {result.name} @ {result.address_hex} [{result.code_language}]")
    if result.fell_back and result.fallback_reason:
        print(f"// fallback: {result.fallback_reason}")
    print(result.code)
    if result.code_prehir:
        print("\n// --- PreHIR ---")
        print(result.code_prehir)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except fission.FissionError as error:
        print(f"error: {error}", file=sys.stderr)
        raise SystemExit(1)
