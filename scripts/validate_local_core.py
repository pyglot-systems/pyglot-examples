#!/usr/bin/env python3
"""Validate Cargo consumers against a local Pyglot checkout without editing their pin.

Consumers are copied to a disposable directory before Cargo runs. Cargo metadata
may then resolve the Git dependency through a local path patch and regenerate only
the copied lockfile; the requested build/test runs locked against that resolution.

Two invocation shapes share one resolution machine:

* `--package P --manifest-path M` validates exactly one package with its own
  disposable copy, its own lockfile resolution and its own Cargo run. This keeps
  genuinely standalone consumers (a package outside the workspace, with its own
  manifest and lockfile, such as `crates/kaleidoscope`) as independent build
  evidence: their manifest + lock resolution never shares state with anything.

* `--group NAME=pkg1,pkg2,...` validates several workspace members through ONE
  disposable patched workspace copy, ONE resolved disposable lockfile and ONE
  warm target directory, then one `cargo test --locked` over an explicit package
  set. Every package is still individually proven against the resolved metadata
  before the shared run starts, so grouping cannot hide a package that resolved
  to the wrong core. Feature unification follows plain Cargo semantics for the
  selected package set (resolver v2, no feature requests), which is how the same
  package set builds in one shared compilation.

`--target-cache DIR` additionally keeps the compiled target directory across
invocations, keyed by a fingerprint of the core path/revision/version, toolchain,
resolved lockfile, requested features and platform, so an unrelated or changed
run never reuses stale artifacts. In cache mode the disposable copy also lives
at a fingerprint-stable path (wiped and re-copied per run, serialized by an
advisory lock) because test binaries bake `CARGO_MANIFEST_DIR` — and therefore
fixture locations — at compile time. The original source tree and all of its
manifests/lockfiles stay read-only in every mode (verified by digest).
"""

from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import tomllib
from typing import Any, Sequence


PYGLOT_GIT_URL = "https://github.com/pyglot-systems/pyglot"
_IGNORED_DIRECTORIES = {".git", ".jj", "target", "__pycache__", ".venv"}
# Bump when the meaning of any fingerprint field changes, so old caches miss.
_CACHE_SCHEMA = "pyglot-compat-target-v1"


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


def _core_revision(core_path: Path) -> str | None:
    """Best-effort git revision of the local core checkout, for reporting and cache keys.

    Returns None when git is unavailable or the directory is not a checkout; the
    path+version proof, not this value, is what asserts which core was resolved.
    """
    try:
        result = subprocess.run(["git", "-C", str(core_path), "rev-parse", "HEAD"],
                                text=True, capture_output=True, timeout=30,
                                check=False, shell=False)
    except (OSError, subprocess.TimeoutExpired):
        return None
    if result.returncode != 0:
        return None
    revision = result.stdout.strip()
    return revision if revision else None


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
        details = "\n".join(filter(None, (result.stderr.strip(), result.stdout.strip())))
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


def _workspace_member_manifests(source: Path) -> dict[str, Path]:
    """Map each workspace member package name to its manifest path relative to `source`.

    `source/Cargo.toml` must be a real workspace root (a `[workspace]` table with a
    `members` list). Glob patterns in `members` are expanded the way Cargo expands
    them for discovery, minus ignore rules; every match must contain a Cargo.toml
    whose package name is unique in the workspace.
    """
    root_manifest = source / "Cargo.toml"
    if not root_manifest.is_file():
        raise ValidationError(f"workspace source root has no Cargo.toml: {root_manifest}")
    try:
        with root_manifest.open("rb") as stream:
            config = tomllib.load(stream)
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise ValidationError(f"cannot read workspace manifest {root_manifest}: {exc}") from exc
    workspace = config.get("workspace")
    members = workspace.get("members") if isinstance(workspace, dict) else None
    if not isinstance(members, list) or not all(isinstance(m, str) for m in members):
        raise ValidationError(f"workspace source root Cargo.toml has no [workspace].members list: {root_manifest}")
    excludes = {m for m in (workspace.get("exclude") or []) if isinstance(m, str)}

    member_dirs: list[Path] = []
    for pattern in members:
        expanded = sorted(p for p in source.glob(pattern) if p.is_dir())
        if not expanded and not any(ch in pattern for ch in "*?["):
            raise ValidationError(f"workspace member path does not exist: {pattern}")
        member_dirs.extend(expanded)
    found: dict[str, Path] = {}
    for directory in member_dirs:
        relative_directory = directory.relative_to(source).as_posix()
        if any(relative_directory == e or relative_directory.startswith(e.rstrip("/") + "/")
               for e in excludes):
            continue
        manifest = directory / "Cargo.toml"
        if not manifest.is_file():
            raise ValidationError(f"workspace member has no Cargo.toml: {manifest}")
        try:
            with manifest.open("rb") as stream:
                member_config = tomllib.load(stream)
        except (OSError, tomllib.TOMLDecodeError) as exc:
            raise ValidationError(f"cannot read workspace member manifest {manifest}: {exc}") from exc
        package = member_config.get("package")
        name = package.get("name") if isinstance(package, dict) else None
        if not isinstance(name, str) or not name:
            raise ValidationError(f"workspace member manifest has no package name: {manifest}")
        if name in found:
            raise ValidationError(f"workspace member package {name!r} appears twice")
        found[name] = manifest.relative_to(source)
    return found


def _cache_key(*, core_manifest: Path, core_version: str, core_revision: str | None,
               toolchain: str | None, features: dict[str, list[str]],
               lock_bytes: bytes, cargo_version: str) -> str:
    """Fingerprint everything that can invalidate a shared compiled target cache.

    A hit requires: same resolved core path+revision+version, same toolchain
    channel, same resolved lockfile bytes, same requested features per package and
    same platform/Cargo version. Any change yields a different key, so a stale
    cache is never reused for a different build configuration.
    """
    payload = _cache_payload(core_manifest=core_manifest, core_version=core_version,
                             core_revision=core_revision, toolchain=toolchain,
                             features=features, cargo_version=cargo_version)
    payload["lock_sha256"] = hashlib.sha256(lock_bytes).hexdigest()
    canonical = json.dumps(payload, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def _cache_payload(*, core_manifest: Path, core_version: str, core_revision: str | None,
                   toolchain: str | None, features: dict[str, list[str]],
                   cargo_version: str) -> dict[str, Any]:
    machine = platform.uname()
    return {
        "schema": _CACHE_SCHEMA,
        "core_manifest": str(core_manifest),
        "core_version": core_version,
        "core_revision": core_revision or "unknown",
        "toolchain": toolchain or os.environ.get("RUSTUP_TOOLCHAIN", "default"),
        "features": {name: sorted(values) for name, values in sorted(features.items())},
        "platform": f"{machine.system}-{machine.machine}",
        "cargo_version": cargo_version,
    }


def _workspace_key(*, core_manifest: Path, core_version: str, core_revision: str | None,
                   toolchain: str | None, features: dict[str, list[str]],
                   cargo_version: str) -> str:
    """Stable identity of the disposable WORKSPACE copy for cache mode.

    Deliberately excludes the resolved lockfile bytes: the copy directory is
    wiped and re-copied on every run, and its PATH must stay stable across runs
    of the same build configuration because test binaries bake `CARGO_MANIFEST_DIR`
    (and thus fixture locations) at compile time. A lockfile change still gets a
    fresh compiled target via `_cache_key`; the copy path only has to move when
    the configuration that compilation bakes in (core revision, toolchain,
    features, platform, Cargo version) changes.
    """
    payload = _cache_payload(core_manifest=core_manifest, core_version=core_version,
                             core_revision=core_revision, toolchain=toolchain,
                             features=features, cargo_version=cargo_version)
    canonical = json.dumps(payload, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def _validate_package_set(*, source: Path, workspace_manifest_relative: Path | None,
                          package_manifests: Sequence[tuple[str, Path]],
                          core: Path, core_manifest: Path, core_version: str,
                          core_revision: str | None,
                          action: str, cargo: str, timeout: float,
                          target_cache: Path | None) -> dict[str, Any]:
    """Run the shared disposable-resolution machine for one or more packages.

    One disposable copy, one patched `cargo metadata` (which regenerates only the
    copied lockfile), one `_prove_local_dependency` per package BEFORE any
    compilation, then one locked `cargo` action over the whole package set. With
    a single package this is exactly the historical two-cargo-invocation flow.

    `workspace_manifest_relative` (when set) is the copy-relative workspace root
    used for metadata and for the action's `--manifest-path`; individual package
    manifests still receive their own proof. `target_cache`, when set, is a
    persistent root holding `work-<key>/consumer` (a fingerprint-stable copy
    location, wiped and re-copied per run) and `target-<key>` CARGO_TARGET_DIRs.
    Cache mode serializes runs through an advisory lock; without it the copy and
    target directory are fresh temporary paths discarded on exit.
    """
    if len(package_manifests) == 1:
        # Preserve the historical single-consumer command shape exactly: the
        # action runs with the consumer manifest itself as --manifest-path.
        action_manifest_relative = package_manifests[0][1]
    else:
        if workspace_manifest_relative is None:
            raise ValidationError("multi-package runs require the workspace root manifest")
        action_manifest_relative = workspace_manifest_relative
    metadata_manifest_relative = workspace_manifest_relative or package_manifests[0][1]

    env = os.environ.copy()
    if "RUSTUP_TOOLCHAIN" not in env:
        channel = _configured_toolchain(source)
        if channel:
            env["RUSTUP_TOOLCHAIN"] = channel
    config = _cargo_config(core)
    temporary_root: tempfile.TemporaryDirectory[str] | None = None
    lock_stream = None
    try:
        cache_key: str | None = None
        if target_cache is None:
            temporary_root = tempfile.TemporaryDirectory(prefix="pyglot-local-core-")
            copied_source = Path(temporary_root.name) / "consumer"
            target_directory = Path(temporary_root.name) / "cargo-target"
        else:
            lock_stream = (target_cache / ".lock").open("w")
            try:
                fcntl.flock(lock_stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError as exc:
                raise ValidationError(
                    f"another validation is using the target cache {target_cache}") from exc
            cargo_version = _run_cargo([cargo, "-V"], cwd=source, env=env,
                                       timeout=timeout, phase="version").stdout.strip()
            toolchain = env.get("RUSTUP_TOOLCHAIN") or _configured_toolchain(source)
            features = {name: [] for name, _ in package_manifests}
            workspace_key = _workspace_key(core_manifest=core_manifest, core_version=core_version,
                                           core_revision=core_revision, toolchain=toolchain,
                                           features=features, cargo_version=cargo_version)
            work_root = target_cache / f"work-{workspace_key[:16]}"
            shutil.rmtree(work_root, ignore_errors=True)
            copied_source = work_root / "consumer"
            target_directory = work_root / "cargo-target"
        shutil.copytree(source, copied_source, ignore=shutil.ignore_patterns(*_IGNORED_DIRECTORIES))
        env["CARGO_TARGET_DIR"] = str(target_directory)
        copied_metadata_manifest = copied_source / metadata_manifest_relative
        if not copied_metadata_manifest.is_file():
            raise ValidationError(f"consumer manifest was not copied: {copied_metadata_manifest}")

        metadata_argv = [cargo, "--config", config, "metadata", "--format-version", "1",
                         "--manifest-path", str(copied_metadata_manifest)]
        metadata_result = _run_cargo(metadata_argv, cwd=copied_source, env=env,
                                     timeout=timeout, phase="metadata")
        try:
            metadata = json.loads(metadata_result.stdout)
        except json.JSONDecodeError as exc:
            raise ValidationError(f"cargo metadata returned invalid JSON: {exc}") from exc
        for package_name, manifest_relative in package_manifests:
            _prove_local_dependency(
                metadata, package_name=package_name,
                consumer_manifest=(copied_source / manifest_relative).resolve(),
                core_manifest=core_manifest, core_version=core_version)

        if target_cache is not None:
            lock_path = None
            for parent in (*copied_metadata_manifest.parents, copied_source):
                candidate = parent / "Cargo.lock"
                if candidate.is_file():
                    lock_path = candidate
                    break
            if lock_path is None:
                raise ValidationError("no lockfile found next to the resolved manifest")
            cache_key = _cache_key(
                core_manifest=core_manifest, core_version=core_version,
                core_revision=core_revision,
                toolchain=env.get("RUSTUP_TOOLCHAIN") or _configured_toolchain(source),
                features={name: [] for name, _ in package_manifests},
                lock_bytes=lock_path.read_bytes(), cargo_version=cargo_version)
            target_directory = target_cache / f"target-{cache_key[:16]}"
            target_directory.mkdir(parents=True, exist_ok=True)
            env["CARGO_TARGET_DIR"] = str(target_directory)

        action_argv = [cargo, "--config", config, action, "--manifest-path",
                       str(copied_source / action_manifest_relative)]
        for package_name, _ in package_manifests:
            action_argv += ["--package", package_name]
        action_argv.append("--locked")
        _run_cargo(action_argv, cwd=copied_source, env=env, timeout=timeout, phase=action)
    finally:
        if lock_stream is not None:
            lock_stream.close()
        if temporary_root is not None:
            temporary_root.cleanup()

    return {"packages": [name for name, _ in package_manifests],
            "workspace_root": (str(workspace_manifest_relative) if workspace_manifest_relative else None),
            "version": core_version, "core_manifest": str(core_manifest),
            "core_revision": core_revision, "action": action,
            "target_cache_key": cache_key, "target_dir": str(target_directory)}


def _validate_request(*, source_root: str | Path, package_manifests: Sequence[tuple[str, Path | str]],
                      workspace_manifest: str | Path | None, core_path: str | Path,
                      action: str, cargo: str, timeout: float,
                      target_cache: str | Path | None) -> dict[str, Any]:
    """Shared input validation + original-tree digest guard for every mode."""
    if action not in {"test", "build"}:
        raise ValidationError("action must be 'test' or 'build'")
    if not package_manifests:
        raise ValidationError("at least one package must be requested")
    if not math.isfinite(timeout) or timeout <= 0:
        raise ValidationError("timeout must be a finite positive number")

    source = Path(source_root).resolve(strict=True)
    if not source.is_dir():
        raise ValidationError(f"consumer source root is not a directory: {source}")
    prepared: list[tuple[str, Path]] = []
    for name, manifest in package_manifests:
        if not isinstance(name, str) or not name.strip():
            raise ValidationError("package name must not be empty")
        manifest_relative = _manifest_relative_to(source, manifest)
        if (source / manifest_relative).name != "Cargo.toml" \
                or not (source / manifest_relative).is_file():
            raise ValidationError(f"consumer manifest must be an existing Cargo.toml: {source / manifest_relative}")
        prepared.append((name, manifest_relative))

    workspace_relative: Path | None = None
    if workspace_manifest is not None:
        workspace_relative = _manifest_relative_to(source, workspace_manifest)
        if workspace_relative != Path("Cargo.toml"):
            raise ValidationError("group mode requires the source root itself to be the workspace root")

    core = Path(core_path).resolve(strict=True)
    if not core.is_dir():
        raise ValidationError(f"local Pyglot core path is not a directory: {core}")
    core_manifest, _, core_version = _manifest_identity(core)
    core_revision = _core_revision(core)

    cache_root: Path | None = None
    if target_cache is not None:
        cache_root = Path(target_cache).resolve()
        try:
            cache_root.relative_to(source)
        except ValueError:
            pass
        else:
            raise ValidationError("--target-cache must live outside the consumer source root")
        cache_root.mkdir(parents=True, exist_ok=True)

    before = _snapshot_manifests(source)
    try:
        result = _validate_package_set(
            source=source, workspace_manifest_relative=workspace_relative,
            package_manifests=prepared, core=core, core_manifest=core_manifest,
            core_version=core_version, core_revision=core_revision,
            action=action, cargo=cargo, timeout=timeout, target_cache=cache_root)
    finally:
        after = _snapshot_manifests(source)
        if before != after:
            raise ValidationError("consumer Cargo.toml/Cargo.lock files changed during validation")
    return result


def validate_consumer(*, source_root: str | Path, manifest_path: str | Path,
                      package: str, core_path: str | Path, action: str = "test",
                      cargo: str = "cargo", timeout: float = 900,
                      target_cache: str | Path | None = None) -> dict[str, Any]:
    """Validate one package against a local core using only disposable consumer files.

    `manifest_path` is relative to `source_root` (or an absolute path within it).
    Cargo metadata resolves the path patch first, then `cargo test` or `cargo build`
    runs with `--locked` against the regenerated disposable lockfile. Raises
    `ValidationError` for malformed inputs, metadata mismatches, Cargo errors, or
    timeout. The original source tree and all of its manifests/lockfiles are read-only.
    """
    result = _validate_request(source_root=source_root,
                               package_manifests=[(package, manifest_path)],
                               workspace_manifest=None, core_path=core_path,
                               action=action, cargo=cargo, timeout=timeout,
                               target_cache=target_cache)
    return {"package": package, "version": result["version"],
            "core_manifest": result["core_manifest"], "action": action,
            "core_revision": result["core_revision"]}


def validate_group(*, group: str, packages: Sequence[str], source_root: str | Path,
                   core_path: str | Path, action: str = "test", cargo: str = "cargo",
                   timeout: float = 900, target_cache: str | Path | None = None) -> dict[str, Any]:
    """Validate an explicit set of workspace members through one shared disposable build.

    The source root must be a Cargo workspace root; every requested package must be
    a workspace member with a direct `pyglot` dependency proven against the local
    core. All packages share one disposable patched workspace copy, one resolved
    disposable lockfile and one target directory, but each package is individually
    proven before any compilation. Raises `ValidationError` before building when a
    requested package is not a member; feature unification follows plain Cargo
    resolver-v2 semantics for the selected set (no features are requested).
    """
    if not isinstance(group, str) or not group.strip():
        raise ValidationError("group name must not be empty")
    if len(set(packages)) != len(packages):
        raise ValidationError(f"group {group!r} lists duplicate packages")
    source = Path(source_root).resolve(strict=True)
    members = _workspace_member_manifests(source)
    missing = [name for name in packages if name not in members]
    if missing:
        raise ValidationError(
            f"group {group!r} requests packages that are not workspace members: {', '.join(missing)}")
    package_manifests = [(name, members[name]) for name in packages]
    result = _validate_request(source_root=source_root,
                               package_manifests=package_manifests,
                               workspace_manifest="Cargo.toml", core_path=core_path,
                               action=action, cargo=cargo, timeout=timeout,
                               target_cache=target_cache)
    return {"group": group, **result}


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", default=".", help="consumer source tree to copy")
    parser.add_argument("--manifest-path", default="Cargo.toml",
                        help="consumer Cargo.toml relative to --source-root (single --package mode)")
    parser.add_argument("--package", default=None,
                        help="exact Cargo package name to build/test (single-consumer mode)")
    parser.add_argument("--group", action="append", default=[], metavar="NAME=pkg1,pkg2",
                        help="validate workspace members pkg1,pkg2 through one shared disposable "
                             "patched workspace build; repeatable, each group runs independently")
    parser.add_argument("--core-path", required=True, help="local Pyglot package directory")
    parser.add_argument("--action", choices=("test", "build"), default="test")
    parser.add_argument("--cargo", default="cargo", help="Cargo executable")
    parser.add_argument("--timeout", type=float, default=900,
                        help="timeout in seconds for each Cargo command")
    parser.add_argument("--target-cache", default=None, metavar="DIR",
                        help="persistent CARGO_TARGET_DIR root reused across runs when the "
                             "core revision/toolchain/lockfile/features/platform fingerprint matches; "
                             "the disposable copy then lives at a fingerprint-stable path so "
                             "compile-time CARGO_MANIFEST_DIR fixtures stay valid")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    if bool(args.package) == bool(args.group):
        print("exactly one of --package or --group must be given", file=sys.stderr)
        return 1
    try:
        if args.package:
            if args.manifest_path != "Cargo.toml" and not args.manifest_path:
                print("invalid --manifest-path", file=sys.stderr)
                return 1
            result = validate_consumer(source_root=args.source_root,
                                       manifest_path=args.manifest_path,
                                       package=args.package, core_path=args.core_path,
                                       action=args.action, cargo=args.cargo,
                                       timeout=args.timeout, target_cache=args.target_cache)
        else:
            if args.manifest_path != "Cargo.toml":
                print("--manifest-path is not allowed with --group; groups require the "
                      "source root to be the workspace root", file=sys.stderr)
                return 1
            results = []
            for spec in args.group:
                name, separator, listed = spec.partition("=")
                if not separator or not name.strip() or not listed.strip():
                    print(f"invalid --group {spec!r}; expected NAME=pkg1,pkg2", file=sys.stderr)
                    return 1
                results.append(validate_group(group=name.strip(),
                                              packages=[p.strip() for p in listed.split(",") if p.strip()],
                                              source_root=args.source_root,
                                              core_path=args.core_path, action=args.action,
                                              cargo=args.cargo, timeout=args.timeout,
                                              target_cache=args.target_cache))
            result = {"groups": results} if len(results) > 1 else results[0]
    except (OSError, ValidationError) as exc:
        print(f"local Pyglot validation failed: {exc}", file=sys.stderr)
        return 1
    print(json.dumps({"ok": True, **result}, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
