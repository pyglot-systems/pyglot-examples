#!/usr/bin/env python3
"""Validate a Cargo consumer against a local Pyglot checkout without editing its pin.

The consumer is copied to a disposable directory before Cargo runs. Cargo metadata
may then resolve the Git dependency through a local path patch and regenerate only
the copied lockfile; the requested build/test runs locked against that resolution.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
from typing import Any


PYGLOT_GIT_URL = "https://github.com/pyglot-systems/pyglot"
_IGNORED_DIRECTORIES = {".git", ".jj", "target", "__pycache__", ".venv"}


class ValidationError(RuntimeError):
    """Raised when local-core validation cannot prove the requested dependency."""


def _walk_source(root: Path):
    """Yield source entries without following links or entering generated metadata."""
    for current, directories, filenames in os.walk(root, followlinks=False):
        current_path = Path(current)
        kept = []
        for name in directories:
            path = current_path / name
            if name in _IGNORED_DIRECTORIES:
                continue
            if path.is_symlink():
                raise ValidationError(f"refusing symlink in disposable consumer source: {path}")
            kept.append(name)
        directories[:] = kept
        for name in filenames:
            path = current_path / name
            if path.is_symlink():
                raise ValidationError(f"refusing symlink in disposable consumer source: {path}")
            yield path


def _manifest_relative_to(root: Path, manifest_path: str | Path) -> Path:
    candidate = Path(manifest_path)
    if candidate.is_absolute():
        resolved = candidate.resolve(strict=True)
    else:
        resolved = (root / candidate).resolve(strict=True)
    try:
        return resolved.relative_to(root)
    except ValueError as exc:
        raise ValidationError("consumer manifest must be inside --source-root") from exc


def _manifest_identity(core_path: Path) -> tuple[Path, str, str]:
    manifest = (core_path / "Cargo.toml").resolve(strict=True)
    try:
        with manifest.open("rb") as stream:
            metadata = tomllib.load(stream)
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise ValidationError(f"cannot read local Pyglot manifest {manifest}: {exc}") from exc
    package = metadata.get("package")
    if not isinstance(package, dict) or package.get("name") != "pyglot":
        raise ValidationError(f"local core manifest must declare package.name = 'pyglot': {manifest}")
    version = package.get("version")
    if not isinstance(version, str) or not version:
        raise ValidationError(f"local Pyglot manifest has no concrete package version: {manifest}")
    return manifest, "pyglot", version


def _configured_toolchain(source: Path) -> str | None:
    for directory in (source, *source.parents):
        manifest = directory / "rust-toolchain.toml"
        if not manifest.is_file():
            continue
        try:
            with manifest.open("rb") as stream:
                config = tomllib.load(stream)
        except (OSError, tomllib.TOMLDecodeError) as exc:
            raise ValidationError(f"cannot read Rust toolchain config {manifest}: {exc}") from exc
        toolchain = config.get("toolchain")
        channel = toolchain.get("channel") if isinstance(toolchain, dict) else None
        if isinstance(channel, str) and channel:
            return channel
        return None
    return None


def _snapshot_manifests(root: Path) -> dict[str, str]:
    snapshot = {}
    for path in _walk_source(root):
        if path.name in {"Cargo.toml", "Cargo.lock"}:
            relative = path.relative_to(root).as_posix()
            snapshot[relative] = hashlib.sha256(path.read_bytes()).hexdigest()
    return snapshot


def _cargo_config(core_path: Path) -> str:
    # JSON's string escaping is valid TOML basic-string escaping for the path value.
    return f'patch."{PYGLOT_GIT_URL}".pyglot.path={json.dumps(str(core_path))}'


def _run_cargo(argv: list[str], *, cwd: Path, env: dict[str, str], timeout: float,
               phase: str) -> subprocess.CompletedProcess[str]:
    try:
        result = subprocess.run(argv, cwd=cwd, env=env, text=True, capture_output=True,
                                timeout=timeout, check=False, shell=False)
    except subprocess.TimeoutExpired as exc:
        raise ValidationError(f"cargo {phase} timed out after {timeout:g}s") from exc
    except OSError as exc:
        raise ValidationError(f"could not start cargo {phase}: {exc}") from exc
    if result.returncode != 0:
        details = result.stderr.strip() or result.stdout.strip()
        raise ValidationError(f"cargo {phase} exited {result.returncode}: {details}")
    return result


def _prove_local_dependency(metadata: Any, *, package_name: str, consumer_manifest: Path,
                            core_manifest: Path, core_version: str) -> None:
    if not isinstance(metadata, dict) or not isinstance(metadata.get("packages"), list):
        raise ValidationError("cargo metadata response is missing packages")
    workspace_members = metadata.get("workspace_members")
    resolution = metadata.get("resolve")
    if not isinstance(workspace_members, list) or not isinstance(resolution, dict):
        raise ValidationError("cargo metadata response is missing workspace membership or resolution")

    packages = metadata["packages"]
    consumer_matches = [
        package for package in packages
        if isinstance(package, dict)
        and package.get("name") == package_name
        and package.get("id") in workspace_members
        and Path(str(package.get("manifest_path", ""))).resolve() == consumer_manifest
    ]
    if len(consumer_matches) != 1:
        raise ValidationError(
            f"expected exactly one workspace package {package_name!r} at {consumer_manifest}, "
            f"found {len(consumer_matches)}"
        )
    consumer = consumer_matches[0]
    nodes = resolution.get("nodes")
    if not isinstance(nodes, list):
        raise ValidationError("cargo metadata resolution has no dependency nodes")
    consumer_nodes = [node for node in nodes if isinstance(node, dict) and node.get("id") == consumer["id"]]
    if len(consumer_nodes) != 1:
        raise ValidationError(f"cargo metadata has no unique resolved node for {package_name!r}")
    resolved_dependencies = consumer_nodes[0].get("deps")
    if not isinstance(resolved_dependencies, list):
        raise ValidationError(f"cargo metadata has no dependency list for {package_name!r}")
    direct_pyglot = [
        dependency for dependency in resolved_dependencies
        if isinstance(dependency, dict) and dependency.get("name") == "pyglot"
    ]
    if len(direct_pyglot) != 1:
        raise ValidationError(f"{package_name!r} must resolve exactly one direct dependency named pyglot")

    resolved_id = direct_pyglot[0].get("pkg")
    resolved_packages = [package for package in packages
                         if isinstance(package, dict) and package.get("id") == resolved_id]
    if len(resolved_packages) != 1:
        raise ValidationError("resolved direct pyglot dependency is absent from cargo metadata packages")
    resolved = resolved_packages[0]
    if resolved.get("name") != "pyglot":
        raise ValidationError("direct pyglot dependency resolved to a package with a different name")
    if "source" not in resolved or resolved["source"] is not None:
        raise ValidationError("direct pyglot dependency did not resolve from a local path (source must be null)")
    resolved_manifest = Path(str(resolved.get("manifest_path", ""))).resolve()
    if resolved_manifest != core_manifest:
        raise ValidationError(
            f"direct pyglot dependency resolved to {resolved_manifest}, expected {core_manifest}"
        )
    if resolved.get("version") != core_version:
        raise ValidationError(
            f"direct pyglot version is {resolved.get('version')!r}, expected local core {core_version!r}"
        )


def validate_consumer(*, source_root: str | Path, manifest_path: str | Path,
                      package: str, core_path: str | Path, action: str = "test",
                      cargo: str = "cargo", timeout: float = 900) -> dict[str, str]:
    """Validate one package against a local core using only disposable consumer files.

    `manifest_path` is relative to `source_root` (or an absolute path within it).
    Cargo metadata resolves the path patch first, then `cargo test` or `cargo build`
    runs with `--locked` against the regenerated disposable lockfile. Raises
    `ValidationError` for malformed inputs, metadata mismatches, Cargo errors, or
    timeout. The original source tree and all of its manifests/lockfiles are read-only.
    """
    if action not in {"test", "build"}:
        raise ValidationError("action must be 'test' or 'build'")
    if not isinstance(package, str) or not package.strip():
        raise ValidationError("package name must not be empty")
    if not math.isfinite(timeout) or timeout <= 0:
        raise ValidationError("timeout must be a finite positive number")

    source = Path(source_root).resolve(strict=True)
    if not source.is_dir():
        raise ValidationError(f"consumer source root is not a directory: {source}")
    manifest_relative = _manifest_relative_to(source, manifest_path)
    original_manifest = source / manifest_relative
    if original_manifest.name != "Cargo.toml" or not original_manifest.is_file():
        raise ValidationError(f"consumer manifest must be an existing Cargo.toml: {original_manifest}")
    core = Path(core_path).resolve(strict=True)
    if not core.is_dir():
        raise ValidationError(f"local Pyglot core path is not a directory: {core}")
    core_manifest, _, core_version = _manifest_identity(core)
    before = _snapshot_manifests(source)

    try:
        with tempfile.TemporaryDirectory(prefix="pyglot-local-core-") as temporary:
            temporary_root = Path(temporary)
            copied_source = temporary_root / "consumer"
            shutil.copytree(source, copied_source, ignore=shutil.ignore_patterns(*_IGNORED_DIRECTORIES))
            copied_manifest = copied_source / manifest_relative
            if not copied_manifest.is_file():
                raise ValidationError(f"consumer manifest was not copied: {copied_manifest}")

            env = os.environ.copy()
            if "RUSTUP_TOOLCHAIN" not in env:
                channel = _configured_toolchain(source)
                if channel:
                    env["RUSTUP_TOOLCHAIN"] = channel
            target_directory = temporary_root / "cargo-target"
            env["CARGO_TARGET_DIR"] = str(target_directory)
            config = _cargo_config(core)
            metadata_argv = [cargo, "--config", config, "metadata", "--format-version", "1",
                             "--manifest-path", str(copied_manifest)]
            metadata_result = _run_cargo(metadata_argv, cwd=copied_source, env=env,
                                         timeout=timeout, phase="metadata")
            try:
                metadata = json.loads(metadata_result.stdout)
            except json.JSONDecodeError as exc:
                raise ValidationError(f"cargo metadata returned invalid JSON: {exc}") from exc
            _prove_local_dependency(metadata, package_name=package,
                                     consumer_manifest=copied_manifest.resolve(),
                                     core_manifest=core_manifest, core_version=core_version)

            action_argv = [cargo, "--config", config, action, "--manifest-path",
                           str(copied_manifest), "--package", package, "--locked"]
            _run_cargo(action_argv, cwd=copied_source, env=env,
                       timeout=timeout, phase=action)
    finally:
        after = _snapshot_manifests(source)
        if before != after:
            raise ValidationError("consumer Cargo.toml/Cargo.lock files changed during validation")

    return {"package": package, "version": core_version,
            "core_manifest": str(core_manifest), "action": action}


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", default=".", help="consumer source tree to copy")
    parser.add_argument("--manifest-path", default="Cargo.toml",
                        help="consumer Cargo.toml relative to --source-root")
    parser.add_argument("--package", required=True, help="exact Cargo package name to build/test")
    parser.add_argument("--core-path", required=True, help="local Pyglot package directory")
    parser.add_argument("--action", choices=("test", "build"), default="test")
    parser.add_argument("--cargo", default="cargo", help="Cargo executable")
    parser.add_argument("--timeout", type=float, default=900,
                        help="timeout in seconds for each Cargo command")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    try:
        result = validate_consumer(source_root=args.source_root,
                                   manifest_path=args.manifest_path,
                                   package=args.package, core_path=args.core_path,
                                   action=args.action, cargo=args.cargo, timeout=args.timeout)
    except (OSError, ValidationError) as exc:
        print(f"local Pyglot validation failed: {exc}", file=sys.stderr)
        return 1
    print(json.dumps({"ok": True, **result}, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
