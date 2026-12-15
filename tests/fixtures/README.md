# Test fixtures

These checked-in binaries are copied from the Apache-2.0 licensed
`fission-systems/Fission` testdata at commit
`bfcb9488ccfb412b793997202ea73814d2d739b5` so the Python test suite can cover
ELF, PE and Mach-O on every platform without requiring a C compiler:

| File | Upstream source |
|---|---|
| `elf_x64_ground_truth.elf` | `crates/fission-dir/testdata/ground_truth_fixture.elf` |
| `pe_x64_planted.exe` | `crates/fission-fuzz/testdata/planted_x64.exe` |
| `macho_x64_calls` | `crates/fission-loader/testdata/macho_x64_calls` |

`expected/` contains JSON snapshots of `fission_cli info --json`,
`fission_cli list --json`, `fission_cli disasm --json` and
`fission_cli decomp --json` for each fixture (Fission CLI 1.2.0). The CLI
parity tests compare the SDK's structured results against these snapshots so
drift between the CLI contract and the SDK is caught deterministically.

To refresh them from a local Fission CLI 1.2.0 build:

```bash
python tests/fixtures/refresh_expected.py /path/to/fission_cli
```
