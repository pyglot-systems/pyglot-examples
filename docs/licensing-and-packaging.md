# Licensing and package contents

Pyglot examples use the SPDX expression `MIT OR Apache-2.0`, inherited by each
first-party Cargo package. The standard MIT and Apache 2.0 texts are preserved
verbatim in the repository root and copied into each independently distributed
crate root. Each first-party package also carries a concise `NOTICE` with the
founder attribution. The founder statement is explicit in the repository README
and NOTICE; contributions remain the contributors' own copyright under the
repository contribution policy.

Cargo package inspection showed that repository-root files are not consistently
included when a crate under `crates/` is packaged. Therefore each package root
contains its own license texts and NOTICE; this is intentional package content,
not a claim that third-party dependencies are relicensed. Dependencies remain
separate Cargo dependencies with their own license and notice terms. No
third-party attribution notice was removed or replaced.

The published workspace packages are `calculator`, `convergence`,
`csharp-modernize`, `pyglot-lab`, `pyglot-visualizer`, and `token-source`. Check
that every archive contains `NOTICE`, `LICENSE-MIT`, and `LICENSE-APACHE` with:

```sh
sh check-package-licenses.sh
```

This invokes `cargo package --list --allow-dirty --offline`; it inspects file
selection without creating a release, uploading an artifact, or running the
package verifier. Other files are included or excluded by Cargo's normal package
rules. Use the same `cargo package --list` command for a specific package when
reviewing its complete archive inventory.
