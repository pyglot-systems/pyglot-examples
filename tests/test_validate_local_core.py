from __future__ import annotations

import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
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
                lock.write_text("regenerated in disposable copy only\\n", encoding="utf-8")
                break
    package = os.environ["FAKE_PACKAGE"]
    version = os.environ.get("FAKE_CORE_VERSION", "0.7.1")
    core_manifest = Path(os.environ.get("FAKE_RESOLVED_MANIFEST", os.environ["FAKE_CORE_MANIFEST"])).resolve()
    consumer_id = f"path+file://{manifest}#{package}@1.2.3"
    core_id = f"path+file://{core_manifest}#pyglot@{version}"
    packages = [{"id": consumer_id, "name": package, "version": "1.2.3",
                 "source": None, "manifest_path": str(manifest),
                 "dependencies": [{"name": "pyglot"}]},
                {"id": core_id, "name": "pyglot", "version": version,
                 "source": None, "manifest_path": str(core_manifest), "dependencies": []}]
    if os.environ.get("FAKE_OMIT_CONSUMER") == "1":
        packages = packages[1:]
    deps = [] if os.environ.get("FAKE_OMIT_DIRECT_DEP") == "1" else [
        {"name": "pyglot", "pkg": core_id, "dep_kinds": [{"kind": None, "target": None}]}
    ]
    resolved_source = None if os.environ.get("FAKE_RESOLVED_SOURCE") == "null" else os.environ.get("FAKE_RESOLVED_SOURCE")
    packages[-1]["source"] = resolved_source
    if os.environ.get("FAKE_PACKAGE_VERSION"):
        packages[-1]["version"] = os.environ["FAKE_PACKAGE_VERSION"]
    print(json.dumps({"packages": packages, "workspace_members": [consumer_id],
                      "resolve": {"nodes": [{"id": consumer_id, "deps": deps}]}}))
else:
    if os.environ.get("FAKE_ACTION_FAIL"):
        print("synthetic action failure", file=sys.stderr)
        raise SystemExit(9)
    if os.environ.get("FAKE_REGENERATE_LOCK") == "1":
        for parent in (manifest.parent, *manifest.parents):
            lock = parent / "Cargo.lock"
            if lock.is_file():
                if lock.read_text(encoding="utf-8") != "regenerated in disposable copy only\\n":
                    print("metadata did not regenerate copied lock", file=sys.stderr)
                    raise SystemExit(10)
                break
    if "--locked" not in args:
        print("action was not locked", file=sys.stderr)
        raise SystemExit(11)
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

    def test_draft_compatibility_workflow_covers_all_direct_core_consumers(self):
        workflow = (ROOT / ".github" / "workflows" / "core-compat.yml").read_text(encoding="utf-8")
        for package in ("calculator", "convergence", "pyglot-lab", "pyglot-visualizer",
                        "token-source", "kaleidoscope"):
            with self.subTest(package=package):
                self.assertIn(f"--package {package}", workflow)
        self.assertIn("ref: draft", workflow)
        self.assertIn("  push:", workflow)
        self.assertIn("  pull_request:", workflow)
        self.assertIn("  schedule:", workflow)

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

    def test_workspace_inherited_dependency_uses_only_disposable_copy(self):
        source, manifest, package = self.workspace_consumer()
        before = self.source_snapshot(source)
        with patch.dict(os.environ, self.environment(package)):
            result = self.validate(source, manifest, package)
        self.assertEqual(result["package"], package)
        self.assertEqual(result["core_manifest"], str((self.core / "Cargo.toml").resolve()))
        self.assertEqual(self.source_snapshot(source), before)
        invocations = [json.loads(line) for line in self.log.read_text().splitlines()]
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
        invocations = [json.loads(line) for line in self.log.read_text().splitlines()]
        self.assertEqual(len(invocations), 2)
        self.assertIn("metadata", invocations[0]["args"])
        self.assertIn("--locked", invocations[1]["args"])

    def test_fails_closed_for_wrong_dependency_path_version_or_missing_package(self):
        source, manifest, package = self.workspace_consumer()
        cases = [
            ({"FAKE_RESOLVED_MANIFEST": str(self.root / "elsewhere" / "Cargo.toml")}, "expected"),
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
