"""Public Python API compatibility regression checks.

The checked-in manifest records the public exported names and public members of
the SDK classes. Intentional API changes must update the manifest in the same
change as the implementation and docs.
"""

from __future__ import annotations

import json
import pathlib

import fission

MANIFEST_PATH = pathlib.Path(__file__).resolve().parent / "api_manifest.json"


def _current_api() -> dict[str, object]:
    manifest: dict[str, object] = {
        "module_exports": sorted(fission.__all__),
        "classes": {},
    }
    classes = manifest["classes"]
    assert isinstance(classes, dict)
    for name in sorted(set(fission.__all__)):
        value = getattr(fission, name)
        if isinstance(value, type):
            if issubclass(value, BaseException):
                # Exception classes inherit version-dependent methods such as
                # BaseException.add_note (Python 3.11+); export membership is
                # already covered by module_exports.
                classes[name] = []
            else:
                classes[name] = sorted(
                    member for member in dir(value) if not member.startswith("_")
                )
    return manifest


def test_public_api_matches_checked_in_manifest() -> None:
    expected = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    assert _current_api() == expected


def test_fission_module_is_usable_from_outside_repo(tmp_path: pathlib.Path) -> None:
    # Ensure the public facade imports cleanly from an unrelated working dir.
    import subprocess
    import sys

    completed = subprocess.run(
        [
            sys.executable,
            "-c",
            "import fission; print(fission.version(), fission.engine_version())",
        ],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        check=True,
    )
    assert completed.stdout.strip() == f"{fission.version()} {fission.engine_version()}"
