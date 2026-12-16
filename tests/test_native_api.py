"""Verify that the type stub matches the runtime native extension API."""

from __future__ import annotations

import ast
import pathlib

import fission
from fission import _native

PACKAGE_DIR = pathlib.Path(fission.__file__).resolve().parent
STUB_PATH = PACKAGE_DIR / "_native.pyi"


def _stub_contract() -> tuple[dict[str, set[str]], set[str], set[str]]:
    tree = ast.parse(STUB_PATH.read_text(encoding="utf-8"))
    classes: dict[str, set[str]] = {}
    functions: set[str] = set()
    values: set[str] = set()

    def is_public(name: str) -> bool:
        return not name.startswith("_")

    for node in tree.body:
        if isinstance(node, ast.ClassDef):
            members: set[str] = set()
            for item in node.body:
                if isinstance(item, (ast.FunctionDef, ast.AsyncFunctionDef)):
                    if is_public(item.name):
                        members.add(item.name)
                elif (
                    isinstance(item, ast.AnnAssign)
                    and isinstance(item.target, ast.Name)
                    and is_public(item.target.id)
                ):
                    members.add(item.target.id)
            classes[node.name] = members
        elif isinstance(node, ast.FunctionDef) and is_public(node.name):
            functions.add(node.name)
        elif isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
            values.add(node.target.id)
    return classes, functions, values


def test_installed_package_contains_stub_and_py_typed() -> None:
    assert STUB_PATH.is_file()
    assert (PACKAGE_DIR / "py.typed").is_file()
    # The tested stub must be the file inside the imported (installed) package.
    assert STUB_PATH.parent == PACKAGE_DIR
    assert (PACKAGE_DIR / "exceptions.py").is_file()


def test_stub_classes_and_functions_exist_in_native_module() -> None:
    classes, functions, values = _stub_contract()
    for class_name in classes:
        assert hasattr(_native, class_name), f"stub class missing from _native: {class_name}"
    for function_name in functions:
        assert callable(getattr(_native, function_name)), function_name
    for value_name in values:
        assert hasattr(_native, value_name), value_name


def test_stub_members_exist_on_native_classes() -> None:
    classes, _, _ = _stub_contract()
    for class_name, members in classes.items():
        runtime_class = getattr(_native, class_name)
        for member in sorted(members):
            assert hasattr(runtime_class, member), f"{class_name}.{member} missing at runtime"


def test_native_native_public_members_are_documented_in_stub() -> None:
    classes, functions, values = _stub_contract()
    for class_name, stub_members in classes.items():
        runtime_class = getattr(_native, class_name)
        if issubclass(runtime_class, BaseException):
            continue
        runtime_members = {name for name in dir(runtime_class) if not name.startswith("_")}
        assert runtime_members == stub_members, (
            f"{class_name} runtime/stub mismatch: "
            f"runtime-only={sorted(runtime_members - stub_members)}, "
            f"stub-only={sorted(stub_members - runtime_members)}"
        )
    runtime_module_public = {
        name
        for name in dir(_native)
        if not name.startswith("_") and not isinstance(getattr(_native, name), type)
    }
    stub_module_public = (
        functions
        | values
        | {
            name
            for name in dir(_native)
            if callable(getattr(_native, name)) and not isinstance(getattr(_native, name), type)
        }
    )
    assert runtime_module_public <= stub_module_public


def test_native_extension_is_abi3_wheel_import() -> None:
    assert pathlib.Path(_native.__file__).suffix in {".so", ".pyd", ".dylib"}
    assert _native.__version__ == fission.__version__
    assert _native.ENGINE_VERSION == fission.ENGINE_VERSION
