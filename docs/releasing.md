# Releasing

The project publishes wheels and an sdist through PyPI Trusted Publishing
(OIDC), without long-lived API tokens in repository secrets.

## Distribution matrix

`.github/workflows/release.yml` builds:

- Linux x86-64 (`manylinux`, native `ubuntu-24.04`)
- Linux AArch64 (`manylinux`, native `ubuntu-24.04-arm`)
- macOS Apple Silicon (`aarch64`, native `macos-latest`)
- macOS Intel (`x86_64`, native `macos-15-intel`)
- Windows x64 (`x86_64`, native `windows-latest`)
- Source distribution (sdist)

Each wheel is installed into a clean virtual environment on its target runner
and the test suite is executed against that built wheel before artifacts are
uploaded or published. Release verification also asserts that no private
`_test_*` concurrency hook is present, because the `test-hooks` Cargo feature is
excluded from default builds and published artifacts; the hook-specific
deterministic tests run in CI's dedicated `test-hooks` build instead. The sdist
is installed into a clean venv, checked for the same exclusion, and tested; the
main CI workflow repeats this verification on every change.

## One-time repository setup

Configure a Trusted Publisher on PyPI for the project `fission-python`:

- Owner: `fission-systems`
- Repository: `fission-python`
- Workflow name: `release.yml`
- Environment name: `pypi`

Configure the same publisher on TestPyPI with environment name `testpypi`.
Create the GitHub Actions environments `pypi` and `testpypi` in repository
settings (optionally require reviewer approval for `pypi`). No PyPI tokens are
stored in GitHub secrets.

## Release procedure

1. Update the version in both `Cargo.toml` and `pyproject.toml`, refresh
   `Cargo.lock` if dependencies changed, and update `tests/api_manifest.json`
   if the public Python API changed intentionally.
2. Update docs/README and CLI parity goldens if the pinned Fission engine
   changed.
3. Run the local checks from `docs/development.md`.
4. Commit the release preparation and push to `main` after CI passes.
5. Run the `Release` workflow manually (`workflow_dispatch`) to publish to
   TestPyPI. Verify installation in a clean environment:

   ```bash
   python -m venv /tmp/fission-testpypi
   source /tmp/fission-testpypi/bin/activate
   pip install --index-url https://test.pypi.org/simple/ \
       --extra-index-url https://pypi.org/simple/ fission-python
   python -c "import fission; print(fission.version(), fission.engine_version())"
   ```

6. Create and publish a GitHub Release for the matching tag, for example
   `v0.2.0`. Publishing the release triggers the `publish-pypi` job, which
   uploads the already-built wheel and sdist artifacts to PyPI using Trusted
   Publishing.
7. Verify the PyPI files and install the released wheel in a clean environment
   on at least one platform.

## Version compatibility policy

- `fission.version()` tracks the Python binding/SDK release.
- `fission.engine_version()` reports the linked Fission Rust engine version;
  the exact upstream commit is pinned in `Cargo.toml` and `Cargo.lock`.
- Engine updates are explicit changes: bump the pinned `rev`, refresh golden
  outputs with a matching `fission_cli`, update compatibility notes/tests, and
  run the benchmark suite before release.
