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
PACKAGE_DIR = pathlib.Path(fission.__file__).resolve().parent
STUB_PATH = PACKAGE_DIR / "_native.pyi"
FACADE_PATH = PACKAGE_DIR / "__init__.py"
MANIFEST_PATH = ROOT / "tests" / "api_manifest.json"
_NO_DEFAULT = object()
_PYO3_DEFERRED = object()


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


def _literal_default(node: ast.expr) -> Any:
    try:
        return ast.literal_eval(node)
    except (ValueError, SyntaxError):
        return ast.unparse(node)


def _ast_params(node: ast.FunctionDef, *, drop_self: bool) -> list[tuple[str, str, Any]]:
    args = node.args
    params: list[tuple[str, str, Any]] = []
    positional = list(args.posonlyargs) + list(args.args)
    defaults: list[ast.expr | None] = [None] * (len(positional) - len(args.defaults)) + list(
        args.defaults
    )
    for index, (arg, default) in enumerate(zip(positional, defaults)):
        kind = "posonly" if index < len(args.posonlyargs) else "pos_or_kw"
        value = _NO_DEFAULT if default is None else _literal_default(default)
        params.append((arg.arg, kind, value))
    if drop_self and params and params[0][0] == "self":
        params = params[1:]
    if args.vararg is not None:
        params.append((args.vararg.arg, "vararg", _NO_DEFAULT))
    for arg, default in zip(args.kwonlyargs, args.kw_defaults):
        value = _NO_DEFAULT if default is None else _literal_default(default)
        params.append((arg.arg, "kwonly", value))
    if args.kwarg is not None:
        params.append((args.kwarg.arg, "kwarg", _NO_DEFAULT))
    return params


def _runtime_params(obj: Any, *, drop_self: bool) -> list[tuple[str, str, Any]]:
    signature = inspect.signature(obj)
    kinds = {
        inspect.Parameter.POSITIONAL_ONLY: "posonly",
        inspect.Parameter.POSITIONAL_OR_KEYWORD: "pos_or_kw",
        inspect.Parameter.VAR_POSITIONAL: "vararg",
        inspect.Parameter.KEYWORD_ONLY: "kwonly",
        inspect.Parameter.VAR_KEYWORD: "kwarg",
    }
    params: list[tuple[str, str, Any]] = []
    for parameter in signature.parameters.values():
        if parameter.default is inspect.Parameter.empty:
            value: Any = _NO_DEFAULT
        elif parameter.default is Ellipsis:
            # PyO3 uses `...` in `__text_signature__` for some non-literal
            # defaults; the concrete default is verified by behavior tests.
            value = _PYO3_DEFERRED
        else:
            value = parameter.default
        params.append((parameter.name, kinds[parameter.kind], value))
    if drop_self and params and params[0][0] == "self":
        params = params[1:]
    return params


_DEFERRED_DEFAULTS = {
    ("AnalysisOptions", "__init__", "output_language"): "c",
    ("AnalysisOptions", "__init__", "max_cache_entries"): 256,
    ("AnalysisOptions", "__init__", "max_cache_bytes"): 67_108_864,
    ("Binary", "from_bytes", "name"): "memory.bin",
}


def _compare_signature(
    label: str,
    runtime_params: list[tuple[str, str, Any]],
    stub_params: list[tuple[str, str, Any]],
    *,
    owner: str | None = None,
    method: str | None = None,
) -> None:
    assert [(name, kind) for name, kind, _ in runtime_params] == [
        (name, kind) for name, kind, _ in stub_params
    ], f"{label}: parameter names/kinds mismatch"
    for (name, _kind, runtime_default), (_stub_name, _stub_kind, stub_default) in zip(
        runtime_params, stub_params
    ):
        if runtime_default is _PYO3_DEFERRED:
            key = (owner, method, name)
            assert key in _DEFERRED_DEFAULTS, f"{label}.{name}: unexpected deferred default"
            assert stub_default == _DEFERRED_DEFAULTS[key]
        else:
            assert runtime_default == stub_default, (
                f"{label}.{name}: default {runtime_default!r} != {stub_default!r}"
            )


def test_public_api_matches_checked_in_manifest() -> None:
    expected = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    assert _current_api() == expected


def test_runtime_native_signatures_match_stub() -> None:
    from fission import _native

    tree = ast.parse(STUB_PATH.read_text(encoding="utf-8"))
    for node in tree.body:
        if isinstance(node, ast.FunctionDef) and not node.name.startswith("_"):
            runtime = getattr(_native, node.name)
            _compare_signature(
                node.name,
                _runtime_params(runtime, drop_self=False),
                _ast_params(node, drop_self=False),
            )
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
                _compare_signature(
                    f"{node.name}.{item.name}",
                    runtime_params,
                    _ast_params(item, drop_self=drop_self),
                    owner=node.name,
                    method=item.name,
                )


def test_runtime_facade_signatures_match_init() -> None:
    tree = ast.parse(FACADE_PATH.read_text(encoding="utf-8"))
    for node in tree.body:
        if not isinstance(node, ast.FunctionDef):
            continue
        runtime = getattr(fission, node.name)
        _compare_signature(
            node.name,
            _runtime_params(runtime, drop_self=False),
            _ast_params(node, drop_self=False),
        )


def test_native_default_values_match_stub_behavior(sample_binary: pathlib.Path) -> None:
    options = fission.AnalysisOptions()
    assert options.output_language == "c"
    assert options.max_cache_entries == 256
    assert options.max_cache_bytes == 64 * 1024 * 1024
    assert options.include_nonuser_functions is False
    assert options.decompile_timeout_ms is None
    assert options.prehir is False
    assert options.disassembly_count == 16
    assert options.parallel_decompilation is True
    assert options.cache_ir is True
    assert options.cache_facts is True
    assert options.cache_decompilation is True
    assert options.max_parallel_decompilations is None

    load_options = fission.LoadOptions()
    assert load_options.no_unpack is False
    default_named = fission.Binary.from_bytes(sample_binary.read_bytes())
    assert default_named.info().path == "memory.bin"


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
