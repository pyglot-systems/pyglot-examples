from __future__ import annotations

import fcntl
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "validate_local_core.py"
SPEC = importlib.util.spec_from_file_location("validate_local_core", SCRIPT)
assert SPEC and SPEC.loader
VALIDATOR = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(VALIDATOR)


FAKE_CARGO = r'''#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys
import time

args = sys.argv[1:]
if args == ["-V"]:
    print("cargo 0.0.0-fake")
    raise SystemExit(0)
manifest = Path(args[args.index("--manifest-path") + 1]).resolve()
log_path = Path(os.environ["FAKE_CARGO_LOG"])
record = {"args": args, "cwd": os.getcwd(), "target": os.environ.get("CARGO_TARGET_DIR")}
with log_path.open("a", encoding="utf-8") as stream:
    stream.write(json.dumps(record) + "\n")
if "metadata" in args:
    if os.environ.get("FAKE_DELAY"):
        time.sleep(float(os.environ["FAKE_DELAY"]))
    if os.environ.get("FAKE_METADATA_FAIL"):
        print("synthetic metadata failure", file=sys.stderr)
        raise SystemExit(7)
    if os.environ.get("FAKE_INVALID_JSON"):
        print("not metadata json")
        raise SystemExit(0)
    if os.environ.get("FAKE_REGENERATE_LOCK") == "1":
        for parent in (manifest.parent, *manifest.parents):
            lock = parent / "Cargo.lock"
            if lock.is_file():
                lock.write_text(lock.read_text(encoding="utf-8") + "# resolved\n", encoding="utf-8")
                break
    version = os.environ.get("FAKE_CORE_VERSION", "0.7.1")
    good_core = Path(os.environ["FAKE_CORE_MANIFEST"]).resolve()
    bad_core = Path(os.environ.get("FAKE_BAD_CORE_MANIFEST", str(good_core))).resolve()

    if os.environ.get("FAKE_GROUP"):
        consumers = [(name, manifest.parent / "crates" / name / "Cargo.toml")
                     for name in os.environ["FAKE_GROUP"].split(",")]
    else:
        package = os.environ["FAKE_PACKAGE"]
        consumers = [(package, manifest)]
    if os.environ.get("FAKE_OMIT_CONSUMER") == "1":
        consumers = consumers[1:]
    bad_member = os.environ.get("FAKE_BAD_MEMBER")
    bad_everywhere = bad_member is None and os.environ.get("FAKE_BAD_CORE_MANIFEST")
    packages, nodes, members = [], [], []
    by_id = {}

    def pkg(pkg_id, name, manifest_path, package_version):
        if pkg_id not in by_id:
            entry = {"id": pkg_id, "name": name, "version": package_version,
                     "source": None, "manifest_path": str(manifest_path)}
            by_id[pkg_id] = entry
            packages.append(entry)
        return by_id[pkg_id]

    for name, consumer_manifest in consumers:
        consumer_id = f"path+file://{consumer_manifest}#{name}@1.2.3"
        resolved = bad_core if (name == bad_member or bad_everywhere) else good_core
        core_id = f"path+file://{resolved}#pyglot@{version}"
        pkg(consumer_id, name, consumer_manifest, "1.2.3")
        core_package = pkg(core_id, "pyglot", resolved,
                           os.environ.get("FAKE_PACKAGE_VERSION", version))
        source = os.environ.get("FAKE_RESOLVED_SOURCE")
        if source is not None and name != bad_member:
            core_package["source"] = None if source == "null" else source
        members.append(consumer_id)
        if os.environ.get("FAKE_OMIT_DIRECT_DEP") == "1":
            deps = []
        else:
            deps = [{"name": "pyglot", "pkg": core_id,
                     "dep_kinds": [{"kind": None, "target": None}]}]
        nodes.append({"id": consumer_id, "deps": deps})
    print(json.dumps({"packages": packages, "workspace_members": members,
                      "resolve": {"nodes": nodes}}))
else:
    if os.environ.get("FAKE_ACTION_FAIL"):
        print("synthetic action failure", file=sys.stderr)
        raise SystemExit(9)
    if os.environ.get("FAKE_REGENERATE_LOCK") == "1":
        for parent in (manifest.parent, *manifest.parents):
            lock = parent / "Cargo.lock"
            if lock.is_file():
                if "# resolved\n" not in lock.read_text(encoding="utf-8"):
                    print("metadata did not regenerate copied lock", file=sys.stderr)
                    raise SystemExit(10)
                break
    if "--locked" not in args:
        print("action was not locked", file=sys.stderr)
        raise SystemExit(11)
    expected = [p for p in os.environ.get("FAKE_EXPECT_PACKAGES", "").split(",") if p]
    selected = [args[i + 1] for i, a in enumerate(args) if a == "--package"]
    if expected and sorted(selected) != sorted(expected):
        print(f"action package set {selected} != expected {expected}", file=sys.stderr)
        raise SystemExit(12)
'''


class LocalCoreValidationTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.core = self.root / "pyglot" / "core"
        self.core.mkdir(parents=True)
        (self.core / "Cargo.toml").write_text(
            '[package]\nname = "pyglot"\nversion = "0.7.1"\nedition = "2021"\n',
            encoding="utf-8")
        self.fake_cargo = self.root / "fake-cargo"
        self.fake_cargo.write_text(FAKE_CARGO, encoding="utf-8")
        self.fake_cargo.chmod(0o755)
        self.log = self.root / "cargo-invocations.jsonl"

    def workspace_consumer(self) -> tuple[Path, Path, str]:
        source = self.root / "workspace"
        member = source / "crates" / "workspace-client"
        member.mkdir(parents=True)
        (source / "Cargo.toml").write_text(
            '[workspace]\nresolver = "2"\nmembers = ["crates/workspace-client"]\n\n'
            '[workspace.dependencies]\npyglot = { git = "https://github.com/pyglot-systems/pyglot", '
            'package = "pyglot", rev = "pinned-old-revision" }\n', encoding="utf-8")
        manifest = member / "Cargo.toml"
        manifest.write_text(
            '[package]\nname = "workspace-client"\nversion = "1.2.3"\nedition = "2021"\n\n'
            '[dependencies]\npyglot.workspace = true\n', encoding="utf-8")
        (source / "Cargo.lock").write_text("original workspace lock\n", encoding="utf-8")
        (member / "src").mkdir()
        (member / "src" / "main.rs").write_text("fn main() {}\n", encoding="utf-8")
        return source, manifest, "workspace-client"

    def grouped_workspace(self, members: tuple[str, ...] = ("alpha", "beta", "gamma")) -> Path:
        source = self.root / "grouped"
        listed = ", ".join(f'"crates/{name}"' for name in members)
        (source / "crates").mkdir(parents=True)
        (source / "Cargo.toml").write_text(
            f'[workspace]\nresolver = "2"\nmembers = [{listed}]\n\n'
            '[workspace.dependencies]\npyglot = { git = "https://github.com/pyglot-systems/pyglot", '
            'package = "pyglot", rev = "pinned-old-revision" }\n', encoding="utf-8")
        for name in members:
            member = source / "crates" / name
            (member / "src").mkdir(parents=True)
            (member / "Cargo.toml").write_text(
                f'[package]\nname = "{name}"\nversion = "1.2.3"\nedition = "2021"\n\n'
                '[dependencies]\npyglot.workspace = true\n', encoding="utf-8")
            (member / "src" / "lib.rs").write_text("pub fn example() {}\n", encoding="utf-8")
        (source / "Cargo.lock").write_text("original grouped lock\n", encoding="utf-8")
        return source

    def standalone_consumer(self) -> tuple[Path, Path, str]:
        source = self.root / "standalone"
        source.mkdir()
        manifest = source / "Cargo.toml"
        manifest.write_text(
            '[package]\nname = "standalone-client"\nversion = "2.0.0"\nedition = "2021"\n\n'
            '[workspace]\n\n[dependencies]\npyglot = { git = "https://github.com/pyglot-systems/pyglot", '
            'package = "pyglot", rev = "another-old-revision" }\n', encoding="utf-8")
        (source / "Cargo.lock").write_text("original standalone lock\n", encoding="utf-8")
        (source / "src").mkdir()
        (source / "src" / "lib.rs").write_text("pub fn example() {}\n", encoding="utf-8")
        return source, manifest, "standalone-client"

    def environment(self, package: str, **overrides: str) -> dict[str, str]:
        return {"FAKE_CARGO_LOG": str(self.log), "FAKE_PACKAGE": package,
                "FAKE_CORE_MANIFEST": str(self.core / "Cargo.toml"),
                "FAKE_REGENERATE_LOCK": "1", **overrides}

    def group_environment(self, members: list[str], **overrides: str) -> dict[str, str]:
        return {"FAKE_CARGO_LOG": str(self.log), "FAKE_GROUP": ",".join(members),
                "FAKE_CORE_MANIFEST": str(self.core / "Cargo.toml"),
                "FAKE_REGENERATE_LOCK": "1", **overrides}

    @staticmethod
    def source_snapshot(root: Path) -> dict[Path, bytes]:
        return {path.relative_to(root): path.read_bytes()
                for path in root.rglob("*")
                if path.is_file() and path.name in {"Cargo.toml", "Cargo.lock"}}

    def validate(self, source: Path, manifest: Path, package: str, **kwargs):
        return VALIDATOR.validate_consumer(
            source_root=source, manifest_path=manifest, package=package,
            core_path=self.core, action="test", cargo=str(self.fake_cargo), timeout=5,
            **kwargs)

    def invocations(self) -> list[dict]:
        if not self.log.exists():
            return []
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def test_draft_compatibility_workflow_covers_all_direct_core_consumers(self):
        workflow = (ROOT / ".github" / "workflows" / "core-compat.yml").read_text(encoding="utf-8")
        self.assertIn("ref: draft", workflow)
        self.assertIn("  push:", workflow)
        self.assertIn("  pull_request:", workflow)
        self.assertIn("  schedule:", workflow)
        grouped = set(re.findall(r"--group\s+\w+=([\w,\-]+)", workflow))
        grouped_packages = {p for spec in grouped for p in spec.split(",")}
        standalone_packages = set(re.findall(r"--package (\S+)", workflow))
        covered = grouped_packages | standalone_packages
        for package in ("calculator", "convergence", "pyglot-lab", "pyglot-visualizer",
                        "token-source", "csharp-modernize", "kaleidoscope"):
            with self.subTest(package=package):
                self.assertIn(package, covered)
        # Fail-closed membership: every workspace member with a direct pyglot
        # dependency must be compat-covered, and so must every standalone package
        # outside the workspace with a direct pyglot dependency.
        members = VALIDATOR._workspace_member_manifests(ROOT)
        workspace_names = set(members)
        direct: dict[str, Path] = {}
        for path in ROOT.rglob("Cargo.toml"):
            if any(part in {".git", "target"} for part in path.parts):
                continue
            with path.open("rb") as stream:
                config = tomllib.load(stream)
            name = config.get("package", {}).get("name")
            if not isinstance(name, str):
                continue
            if "pyglot" in config.get("dependencies", {}):
                direct[name] = path
        for name in direct:
            with self.subTest(consumer=name):
                self.assertIn(name, covered)
        # Workspace members must run through the grouped workspace build; a
        # package outside the workspace cannot be, and must stay a standalone
        # --package invocation with its own manifest and lockfile.
        for name in workspace_names & set(direct):
            with self.subTest(grouped=name):
                self.assertIn(name, grouped_packages)
        for name in set(direct) - workspace_names:
            self.assertIn(name, standalone_packages)

    def test_command_line_reports_verified_package(self):
        source, manifest, package = self.standalone_consumer()
        env = os.environ.copy()
        env.update(self.environment(package))
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--source-root", str(source),
             "--manifest-path", str(manifest), "--package", package,
             "--core-path", str(self.core), "--action", "build", "--cargo", str(self.fake_cargo)],
            env=env, text=True, capture_output=True, check=False, shell=False, timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["ok"], True)
        self.assertEqual(report["package"], package)
        self.assertEqual(report["action"], "build")

    def test_command_line_requires_exactly_one_of_package_or_group(self):
        for argv in (["--core-path", str(self.core)],
                     ["--package", "a", "--group", "g=a", "--core-path", str(self.core)]):
            with self.subTest(argv=argv):
                self.assertEqual(VALIDATOR.main(argv), 1)

    def test_command_line_group_mode_runs_each_group_and_reports_packages(self):
        source = self.grouped_workspace(("alpha", "beta"))
        env = os.environ.copy()
        env.update(self.group_environment(["alpha", "beta"], FAKE_EXPECT_PACKAGES="alpha,beta"))
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--source-root", str(source),
             "--group", "workspace=alpha,beta", "--core-path", str(self.core),
             "--cargo", str(self.fake_cargo)],
            env=env, text=True, capture_output=True, check=False, shell=False, timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["ok"], True)
        self.assertEqual(report["group"], "workspace")
        self.assertEqual(report["packages"], ["alpha", "beta"])

    def test_workspace_inherited_dependency_uses_only_disposable_copy(self):
        source, manifest, package = self.workspace_consumer()
        before = self.source_snapshot(source)
        with patch.dict(os.environ, self.environment(package)):
            result = self.validate(source, manifest, package)
        self.assertEqual(result["package"], package)
        self.assertEqual(result["core_manifest"], str((self.core / "Cargo.toml").resolve()))
        self.assertEqual(self.source_snapshot(source), before)
        invocations = self.invocations()
        self.assertEqual(len(invocations), 2)
        self.assertIn("metadata", invocations[0]["args"])
        self.assertIn("--locked", invocations[1]["args"])
        self.assertNotIn(str(source), " ".join(invocations[0]["args"]))
        self.assertNotEqual(invocations[0]["target"], str(source / "target"))
        override = invocations[0]["args"][invocations[0]["args"].index("--config") + 1]
        self.assertIn('patch."https://github.com/pyglot-systems/pyglot".pyglot.path=', override)
        self.assertIn(json.dumps(str((self.core).resolve())), override)
        self.assertFalse(Path(invocations[0]["target"]).exists(), "temporary target dir is cleaned")

    def test_standalone_direct_git_dependency_uses_only_disposable_copy(self):
        source, manifest, package = self.standalone_consumer()
        before = self.source_snapshot(source)
        with patch.dict(os.environ, self.environment(package)):
            result = self.validate(source, manifest, package)
        self.assertEqual(result["package"], package)
        self.assertEqual(self.source_snapshot(source), before)
        invocations = self.invocations()
        self.assertEqual(len(invocations), 2)
        self.assertIn("metadata", invocations[0]["args"])
        self.assertIn("--locked", invocations[1]["args"])

    def test_group_shares_one_copy_one_lock_and_one_locked_run(self):
        source = self.grouped_workspace()
        members = ["alpha", "beta", "gamma"]
        before = self.source_snapshot(source)
        env = self.group_environment(members, FAKE_EXPECT_PACKAGES="alpha,beta,gamma")
        with patch.dict(os.environ, env):
            result = VALIDATOR.validate_group(group="all", packages=members,
                                              source_root=source, core_path=self.core,
                                              cargo=str(self.fake_cargo), timeout=5)
        self.assertEqual(result["group"], "all")
        self.assertEqual(result["packages"], members)
        self.assertEqual(result["workspace_root"], "Cargo.toml")
        self.assertEqual(result["core_manifest"], str((self.core / "Cargo.toml").resolve()))
        self.assertEqual(self.source_snapshot(source), before)
        invocations = self.invocations()
        self.assertEqual(len(invocations), 2, "one metadata + one shared action")
        metadata_args, action_args = invocations[0]["args"], invocations[1]["args"]
        self.assertIn("metadata", metadata_args)
        metadata_manifest = Path(metadata_args[metadata_args.index("--manifest-path") + 1])
        self.assertEqual(metadata_manifest.name, "Cargo.toml")
        self.assertEqual(metadata_manifest.parent.name, "consumer")
        self.assertEqual(Path(action_args[action_args.index("--manifest-path") + 1]),
                         metadata_manifest)
        self.assertIn("--locked", action_args)
        self.assertEqual([action_args[i + 1] for i, a in enumerate(action_args) if a == "--package"],
                         members)
        self.assertNotEqual(invocations[0]["target"], str(source / "target"))
        self.assertEqual(invocations[0]["target"], invocations[1]["target"],
                         "one shared warm target directory for the whole group")
        self.assertFalse(Path(invocations[0]["target"]).exists())

    def test_group_proves_every_package_before_building(self):
        source = self.grouped_workspace()
        members = ["alpha", "beta", "gamma"]
        env = self.group_environment(members, FAKE_BAD_MEMBER="beta",
                                     FAKE_BAD_CORE_MANIFEST=str(self.root / "elsewhere" / "Cargo.toml"))
        with self.subTest(stage="proof fails for one member"), patch.dict(os.environ, env):
            with self.assertRaisesRegex(VALIDATOR.ValidationError, "resolved to"):
                VALIDATOR.validate_group(group="all", packages=members, source_root=source,
                                         core_path=self.core, cargo=str(self.fake_cargo), timeout=5)
        self.assertEqual([("metadata" in i["args"]) for i in self.invocations()], [True],
                         "no build runs when any package proof fails")

    def test_group_fails_closed_for_non_members_and_bad_shapes(self):
        source = self.grouped_workspace()
        with self.assertRaisesRegex(VALIDATOR.ValidationError, "not workspace members"):
            VALIDATOR.validate_group(group="all", packages=["alpha", "ghost"],
                                     source_root=source, core_path=self.core,
                                     cargo=str(self.fake_cargo), timeout=5)
        with self.assertRaisesRegex(VALIDATOR.ValidationError, "duplicate packages"):
            VALIDATOR.validate_group(group="all", packages=["alpha", "alpha"],
                                     source_root=source, core_path=self.core,
                                     cargo=str(self.fake_cargo), timeout=5)
        standalone, _manifest, _name = self.standalone_consumer()
        with self.assertRaisesRegex(VALIDATOR.ValidationError, r"no \[workspace\]\.members"):
            VALIDATOR.validate_group(group="all", packages=["alpha"],
                                     source_root=standalone, core_path=self.core,
                                     cargo=str(self.fake_cargo), timeout=5)
        self.assertEqual(self.invocations(), [], "membership is checked before any cargo run")

    def test_group_selects_only_requested_packages(self):
        source = self.grouped_workspace()
        env = self.group_environment(["alpha", "beta", "gamma"], FAKE_EXPECT_PACKAGES="alpha")
        with patch.dict(os.environ, env):
            VALIDATOR.validate_group(group="one", packages=["alpha"], source_root=source,
                                     core_path=self.core, cargo=str(self.fake_cargo), timeout=5)
        action = self.invocations()[-1]["args"]
        self.assertEqual([action[i + 1] for i, a in enumerate(action) if a == "--package"], ["alpha"])

    def test_target_cache_is_reused_only_for_a_matching_fingerprint(self):
        source = self.grouped_workspace()
        members = ["alpha", "beta", "gamma"]
        cache = self.root / "target-cache"
        env = self.group_environment(members, FAKE_EXPECT_PACKAGES="alpha,beta,gamma")
        with patch.dict(os.environ, env):
            first = VALIDATOR.validate_group(group="all", packages=members, source_root=source,
                                             core_path=self.core, cargo=str(self.fake_cargo),
                                             timeout=5, target_cache=cache)
            second = VALIDATOR.validate_group(group="all", packages=members, source_root=source,
                                              core_path=self.core, cargo=str(self.fake_cargo),
                                              timeout=5, target_cache=cache)
        invocations = self.invocations()
        targets = [i["target"] for i in invocations if "--locked" in i["args"]]
        self.assertEqual(first["target_cache_key"], second["target_cache_key"])
        self.assertEqual(targets[0], targets[1], "matching fingerprint reuses the warm cache")
        self.assertTrue(Path(targets[0]).is_dir())
        cwds = {i["cwd"] for i in invocations if "metadata" in i["args"] or "--locked" in i["args"]}
        self.assertEqual(len(cwds), 1,
                         "cache mode keeps the disposable copy at a stable path so compiled "
                         "test binaries keep valid compile-time CARGO_MANIFEST_DIR fixtures")
        self.assertEqual(first["target_dir"], str(targets[0]))
        names = {p.name for p in cache.iterdir()}
        self.assertIn(".lock", names)
        self.assertIn(Path(first["target_dir"]).name, names)
        self.assertEqual(len([n for n in names if n.startswith("work-")]), 1)

        (self.core / "Cargo.toml").write_text(
            '[package]\nname = "pyglot"\nversion = "0.8.0"\nedition = "2021"\n', encoding="utf-8")
        env_version = self.group_environment(members, FAKE_EXPECT_PACKAGES="alpha,beta,gamma",
                                             FAKE_CORE_VERSION="0.8.0")
        with patch.dict(os.environ, env_version):
            third = VALIDATOR.validate_group(group="all", packages=members, source_root=source,
                                             core_path=self.core, cargo=str(self.fake_cargo),
                                             timeout=5, target_cache=cache)
        third_target = [i["target"] for i in self.invocations() if "--locked" in i["args"]][-1]
        self.assertNotEqual(third["target_cache_key"], first["target_cache_key"])
        self.assertNotEqual(third_target, targets[0], "core version change invalidates the cache")

        lock = source / "Cargo.lock"
        lock.write_text("modified source lock\n", encoding="utf-8")
        self.addCleanup(lock.write_text, "original grouped lock\n")
        with patch.dict(os.environ, env_version):
            fourth = VALIDATOR.validate_group(group="all", packages=members, source_root=source,
                                              core_path=self.core, cargo=str(self.fake_cargo),
                                              timeout=5, target_cache=cache)
        self.assertNotEqual(fourth["target_cache_key"], third["target_cache_key"])

    def test_target_cache_serializes_concurrent_runs(self):
        source = self.grouped_workspace()
        cache = self.root / "target-cache"
        cache.mkdir()
        holder = (cache / ".lock").open("w")
        self.addCleanup(holder.close)
        fcntl.flock(holder, fcntl.LOCK_EX | fcntl.LOCK_NB)
        env = self.group_environment(["alpha"], FAKE_EXPECT_PACKAGES="alpha")
        with patch.dict(os.environ, env):
            with self.assertRaisesRegex(VALIDATOR.ValidationError, "using the target cache"):
                VALIDATOR.validate_group(group="one", packages=["alpha"], source_root=source,
                                         core_path=self.core, cargo=str(self.fake_cargo),
                                         timeout=5, target_cache=cache)
        self.assertEqual(self.invocations(), [], "no cargo runs while the cache lock is held")

    def test_target_cache_must_live_outside_the_source_root(self):
        source = self.grouped_workspace()
        with self.assertRaisesRegex(VALIDATOR.ValidationError, "outside the consumer source root"):
            VALIDATOR.validate_group(group="all", packages=["alpha"], source_root=source,
                                     core_path=self.core, cargo=str(self.fake_cargo),
                                     timeout=5, target_cache=source / "cache")
        self.assertEqual(self.invocations(), [])

    def test_cache_key_fields_all_invalidate(self):
        base = dict(core_manifest=Path("/core/Cargo.toml"), core_version="0.7.1",
                    core_revision="a" * 40, toolchain="nightly-1", features={"a": []},
                    lock_bytes=b"lock", cargo_version="cargo 1.2.3")
        reference = VALIDATOR._cache_key(**base)
        mutations = [
            dict(core_manifest=Path("/other/Cargo.toml")),
            dict(core_version="0.7.2"),
            dict(core_revision="b" * 40),
            dict(core_revision=None),
            dict(toolchain="nightly-2"),
            dict(features={"a": ["serde"]}),
            dict(lock_bytes=b"changed"),
            dict(cargo_version="cargo 2.0.0"),
        ]
        for mutation in mutations:
            with self.subTest(mutation=mutation):
                self.assertNotEqual(reference,
                                    VALIDATOR._cache_key(**{**base, **mutation}))
        self.assertEqual(reference, VALIDATOR._cache_key(**base), "stable across calls")

    def test_fails_closed_for_wrong_dependency_path_version_or_missing_package(self):
        source, manifest, package = self.workspace_consumer()
        cases = [
            ({"FAKE_BAD_CORE_MANIFEST": str(self.root / "elsewhere" / "Cargo.toml")}, "expected"),
            ({"FAKE_PACKAGE_VERSION": "9.9.9"}, "version"),
            ({"FAKE_OMIT_CONSUMER": "1"}, "workspace package"),
            ({"FAKE_OMIT_DIRECT_DEP": "1"}, "direct dependency"),
            ({"FAKE_RESOLVED_SOURCE": "git+https://example.invalid/pyglot"}, "source must be null"),
        ]
        for options, message in cases:
            with self.subTest(options=options), patch.dict(os.environ, self.environment(package, **options)):
                with self.assertRaisesRegex(VALIDATOR.ValidationError, message):
                    self.validate(source, manifest, package)

    def test_fails_closed_on_metadata_action_and_timeout_errors(self):
        source, manifest, package = self.workspace_consumer()
        for options, action, timeout, message in [
            ({"FAKE_METADATA_FAIL": "1"}, "test", 5, "metadata exited 7"),
            ({"FAKE_INVALID_JSON": "1"}, "test", 5, "invalid JSON"),
            ({"FAKE_ACTION_FAIL": "1"}, "test", 5, "test exited 9"),
            ({"FAKE_DELAY": "1"}, "test", 0.02, "timed out"),
        ]:
            with self.subTest(options=options), patch.dict(os.environ, self.environment(package, **options)):
                with self.assertRaisesRegex(VALIDATOR.ValidationError, message):
                    VALIDATOR.validate_consumer(source_root=source, manifest_path=manifest,
                                                package=package, core_path=self.core,
                                                action=action, cargo=str(self.fake_cargo), timeout=timeout)


if __name__ == "__main__":
    unittest.main()
