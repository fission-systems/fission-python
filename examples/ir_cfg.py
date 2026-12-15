#!/usr/bin/env python3
"""Inspect lifted p-code IR and the control-flow graph of a function.

Usage:
    python examples/ir_cfg.py <binary> [function-name|0xaddr]
"""

from __future__ import annotations

import argparse
import sys

import fission


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("target", nargs="?")
    parser.add_argument("--model", choices=["structuring", "builder"], default="structuring")
    args = parser.parse_args()

    binary = fission.load(args.binary)
    if args.target is None:
        func = binary.functions()[0]
        address = func.address
    else:
        try:
            address = fission.parse_address(args.target)
            func = binary.function(address)
        except fission.InvalidAddressError:
            func = binary.function(name=args.target)
            address = func.address

    ir = binary.ir(address)
    cfg = binary.cfg(address, model=args.model)
    print(f"{ir.name} @ {ir.address_hex}: {ir.block_count} blocks, {ir.op_count} p-code ops")
    print(f"CFG ({cfg.model}): {cfg.block_count} blocks, {cfg.edge_count} edges")

    for block in ir.blocks[:3]:
        print(f"\nblock {block.index} @ {block.start_address_hex} -> {block.successors}")
        for op in block.ops[:12]:
            inputs = ", ".join(str(v) for v in op.inputs)
            output = f"{op.output} = " if op.output is not None else ""
            print(f"  {op.address_hex}: {output}{op.opcode}({inputs})")

    print("\nCFG edges:")
    for edge in cfg.edges[:16]:
        print(f"  0x{edge.source:x} -> 0x{edge.target:x}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except fission.FissionError as error:
        print(f"error: {error}", file=sys.stderr)
        raise SystemExit(1)
