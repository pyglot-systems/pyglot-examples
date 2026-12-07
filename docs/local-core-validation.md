# Validate consumers against a local Pyglot core

The checked-in workspace and standalone consumer manifests intentionally retain
their pinned Git revisions. Do not refresh those pins for every core commit:
move a consumer baseline only at a meaningful integration, correctness, or
capability milestone after review. Compatibility with the current public core is
checked independently by `.github/workflows/core-compat.yml` on push, pull
request, and a weekly schedule; that lane follows the public `draft` ref without
editing this repository's manifests or lockfiles. It validates every existing
direct core consumer: workspace packages calculator, convergence, csharp-modernize,
pyglot-lab, pyglot-visualizer, state-machine-dsl, and token-source, validated as
one explicit package group through a single shared disposable build, plus the
standalone Kaleidoscope package, which keeps its own independent manifest and
lockfile resolution as separate build evidence.

## Run a local validation

Pass the consumer source root, the package's manifest and name, and the directory
that contains the local Pyglot package's `Cargo.toml` (`pyglot/core` when using a
checkout of the public Pyglot repository):

```sh
python3 scripts/validate_local_core.py \
  --source-root . \
  --manifest-path crates/calculator/Cargo.toml \
  --package calculator \
  --core-path ../pyglot/core \
  --action test

python3 scripts/validate_local_core.py \
  --source-root crates/kaleidoscope \
  --manifest-path Cargo.toml \
  --package kaleidoscope \
  --core-path ../pyglot/core \
  --action test
```

To exercise all workspace consumers with one shared compilation — the shape the
compatibility job uses — name an explicit group instead of a single package:

```sh
python3 scripts/validate_local_core.py \
  --source-root . \
  --group workspace=calculator,convergence,csharp-modernize,pyglot-lab,pyglot-visualizer,state-machine-dsl,token-source \
  --core-path ../pyglot/core \
  --action test
```

The group must be listed workspace members of the source root. It copies the
workspace once, resolves the patched disposable lockfile once, proves every
requested package's resolved `pyglot` dependency against that one metadata
result before compiling anything, and then runs one `cargo test --locked` over
the package set with a single warm target directory. Feature unification
follows plain Cargo resolver-v2 semantics for the selected set (no features are
requested); grouping therefore cannot change any package's resolved feature
configuration relative to selecting it alone.

The first command exercises a workspace-inherited Git dependency; the second
exercises the standalone direct Git dependency and its separate lockfile. Use
`--action build` when compilation without running tests is the requested check.
The script uses Python 3.11+ standard-library modules (`tomllib`) and invokes
Cargo with argv (no shell). It carries the nearest checked-in
`rust-toolchain.toml` channel into the disposable invocation when no explicit
`RUSTUP_TOOLCHAIN` is set, including for the standalone crate copied without its
workspace root.

## Safety and evidence

The validator snapshots every consumer `Cargo.toml` and `Cargo.lock`, copies the
source tree and lockfiles into a fresh temporary directory, and refuses symlinks
in that source tree. It passes Cargo 1.99.0-nightly the path patch

```text
--config 'patch."https://github.com/pyglot-systems/pyglot".pyglot.path="<absolute core package path>"'
```

`cargo metadata` runs first without `--locked`, allowing Cargo to reconcile the
copied lockfile against the local path patch. The parsed metadata must identify
the requested workspace package and prove that its direct `pyglot` dependency
resolves with `source = null`, the expected package version, and the exact
canonical local `pyglot/Cargo.toml` path. Missing or ambiguous packages,
non-local sources, wrong paths or versions, invalid metadata, command errors,
and timeouts fail closed. Only after that proof does the validator run the
requested `cargo test` or `cargo build` with `--locked`, reusing the regenerated
lockfile in the disposable copy. The result reports the resolved core manifest
path and the core checkout's git revision (`core_revision`) as build evidence;
the path-and-version metadata proof, not the revision string, is what asserts
which core was resolved. Each invocation without a target cache gets a unique
temporary `CARGO_TARGET_DIR`; the temporary tree is removed on success or
failure, and Cargo manifest/lock snapshots are checked again before returning.

`--target-cache DIR` reuses compiled artifacts across local runs. The cache
directory is selected by a fingerprint of the resolved core path, revision and
version, the toolchain channel, the bytes of the resolved disposable lockfile,
requested features, and the platform plus Cargo version; any change yields a
different cache entry, so no stale configuration is ever reused. Because test
binaries bake `CARGO_MANIFEST_DIR` — and therefore fixture locations — at
compile time, cache mode places the disposable copy at a fingerprint-stable
path that is wiped and re-copied on every run, and serializes runs through an
advisory lock so concurrent runs cannot observe each other's copy. The
compatibility job does not use this option: each of its runs compiles against
the checked-out core from scratch.

Cargo's `--locked` check against the canonical Git-source lock is expected to
fail when replacing that Git dependency with a path source requires lockfile
resolution changes. `--lockfile-path` is not supported by the required Cargo
version. The disposable copy is therefore part of the safety contract, not an
optimization: never run the override against canonical consumer manifests or
lockfiles, and never commit the regenerated temporary lockfile as a compatibility
result. The compatibility job is read-only with respect to consumer pins and
publishes no refs or artifacts.

## Validator unit tests

`tests/test_validate_local_core.py` covers this script against a fake Cargo:
disposable-copy isolation, per-package dependency proofs, grouping, fail-closed
metadata and timeout handling, target-cache fingerprint invalidation, and the
fail-closed invariant that every direct core consumer appears in
`.github/workflows/core-compat.yml`. The compatibility job runs the suite
before its disposable builds start. Locally, from the repository root:

```sh
python3 -m unittest discover -s tests -p "test_*.py"
```
