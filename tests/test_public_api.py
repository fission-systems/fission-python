"""Public Python API and signature compatibility regression checks.

The checked-in manifest records exported names, public class members, and the
full signature text of the native stub and Python facade (arguments, defaults,
annotations, return types). Intentional API changes update the stub/facade and
manifest together.
"""

from __future__ import annotations

import ast
import inspect
import json
import pathlib
from typing import Any

import fission

ROOT = pathlib.Path(__file__).resolve().parents[1]
STUB_PATH = ROOT / "python" / "fission" / "_native.pyi"
FACADE_PATH = ROOT / "python" / "fission" / "__init__.py"
MANIFEST_PATH = ROOT / "tests" / "api_manifest.json"


def _normalized_segment(source: str, node: ast.AST) -> str:
    segment = ast.get_source_segment(source, node)
    if segment is None:
        raise AssertionError(f"could not extract source for {node!r}")
    return " ".join(segment.split())


def _stub_signatures() -> dict[str, Any]:
    source = STUB_PATH.read_text(encoding="utf-8")
    tree = ast.parse(source)
    classes: dict[str, dict[str, str]] = {}
    functions: dict[str, str] = {}
    attributes: dict[str, str] = {}
    for node in tree.body:
        if isinstance(node, ast.ClassDef):
            members: dict[str, str] = {}
            for item in node.body:
                if isinstance(item, (ast.FunctionDef, ast.AsyncFunctionDef)):
                    members[item.name] = _normalized_segment(source, item)
                elif isinstance(item, ast.AnnAssign) and isinstance(item.target, ast.Name):
                    members[f"attr:{item.target.id}"] = _normalized_segment(source, item)
            classes[node.name] = members
        elif isinstance(node, ast.FunctionDef):
            functions[node.name] = _normalized_segment(source, node)
        elif isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
            attributes[node.target.id] = _normalized_segment(source, node)
    return {"classes": classes, "functions": functions, "attributes": attributes}


def _facade_signatures() -> dict[str, str]:
    source = FACADE_PATH.read_text(encoding="utf-8")
    tree = ast.parse(source)
    result: dict[str, str] = {}
    for node in tree.body:
        if isinstance(node, ast.FunctionDef):
            result[node.name] = _normalized_segment(source, node)
    return result


def _current_api() -> dict[str, Any]:
    manifest: dict[str, Any] = {
        "module_exports": sorted(fission.__all__),
        "classes": {},
        "stub_signatures": _stub_signatures(),
        "facade_signatures": _facade_signatures(),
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


def build_manifest() -> dict[str, Any]:
    return _current_api()


def _ast_params(node: ast.FunctionDef, *, drop_self: bool) -> list[tuple[str, bool]]:
    args = node.args
    names = [arg.arg for arg in args.posonlyargs + args.args]
    defaults = [False] * (len(names) - len(args.defaults)) + [True] * len(args.defaults)
    params = list(zip(names, defaults))
    if drop_self and params and params[0][0] == "self":
        params = params[1:]
    if args.vararg is not None:
        params.append((f"*{args.vararg.arg}", False))
    for arg, default in zip(args.kwonlyargs, args.kw_defaults):
        params.append((arg.arg, default is not None))
    if args.kwarg is not None:
        params.append((f"**{args.kwarg.arg}", False))
    return params


def _runtime_params(obj: Any, *, drop_self: bool) -> list[tuple[str, bool]]:
    signature = inspect.signature(obj)
    params: list[tuple[str, bool]] = []
    for parameter in signature.parameters.values():
        if parameter.kind is inspect.Parameter.VAR_POSITIONAL:
            params.append((f"*{parameter.name}", False))
        elif parameter.kind is inspect.Parameter.VAR_KEYWORD:
            params.append((f"**{parameter.name}", False))
        else:
            params.append((parameter.name, parameter.default is not inspect.Parameter.empty))
    if drop_self and params and params[0][0] == "self":
        params = params[1:]
    return params


def test_public_api_matches_checked_in_manifest() -> None:
    expected = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    assert _current_api() == expected


def test_runtime_native_signatures_match_stub() -> None:
    from fission import _native

    tree = ast.parse(STUB_PATH.read_text(encoding="utf-8"))
    for node in tree.body:
        if isinstance(node, ast.FunctionDef) and not node.name.startswith("_"):
            runtime = getattr(_native, node.name)
            assert _runtime_params(runtime, drop_self=False) == _ast_params(
                node, drop_self=False
            ), node.name
        elif isinstance(node, ast.ClassDef):
            runtime_class = getattr(_native, node.name)
            for item in node.body:
                if not isinstance(item, ast.FunctionDef):
                    continue
                is_property = any(
                    isinstance(decorator, ast.Name) and decorator.id == "property"
                    for decorator in item.decorator_list
                )
                if is_property:
                    continue
                if item.name == "__init__":
                    runtime_obj = runtime_class
                    drop_self = True
                elif item.name.startswith("_"):
                    continue
                else:
                    runtime_obj = getattr(runtime_class, item.name)
                    is_static = any(
                        isinstance(decorator, ast.Name) and decorator.id == "staticmethod"
                        for decorator in item.decorator_list
                    )
                    drop_self = not is_static
                try:
                    runtime_params = _runtime_params(runtime_obj, drop_self=drop_self)
                except ValueError:
                    # Python 3.9's inspect cannot derive a signature for a
                    # PyO3 class constructor; the stub signature is still
                    # checked through its manifest entry.
                    if item.name == "__init__":
                        continue
                    raise
                assert runtime_params == _ast_params(item, drop_self=drop_self), (
                    f"{node.name}.{item.name}"
                )


def test_runtime_facade_signatures_match_init() -> None:
    tree = ast.parse(FACADE_PATH.read_text(encoding="utf-8"))
    for node in tree.body:
        if not isinstance(node, ast.FunctionDef):
            continue
        runtime = getattr(fission, node.name)
        assert _runtime_params(runtime, drop_self=False) == _ast_params(node, drop_self=False), (
            node.name
        )


def test_fission_module_is_usable_from_outside_repo(tmp_path: pathlib.Path) -> None:
    # Ensure the public facade imports cleanly from an unrelated working dir.
    import subprocess
    import sys

    completed = subprocess.run(
        [
            sys.executable,
            "-c",
            "import fission; print(fission.version(), fission.engine_version(), fission.engine_commit())",
        ],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        check=True,
    )
    assert completed.stdout.strip() == (
        f"{fission.version()} {fission.engine_version()} {fission.engine_commit()}"
    )
