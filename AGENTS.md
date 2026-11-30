# Pyglot Examples

This repository contains standalone, public-facing examples that consume Pyglot as an external dependency. Keep examples independently buildable, based on conventional public parsing problems, and within the documented public API. Do not copy examples between this repository and the canonical library; link to a library-owned example when it already demonstrates the same behavior.

## Implementation-language convention

Prefer Rust for substantive implementation, reusable language analysis, and source-backed editor tooling. Keep language recognition and analysis in shared Rust code rather than duplicating it in editor languages. Use Lua for Neovim-specific setup, filetype registration, buffer lifecycle, diagnostics, extmarks, and lightweight presentation. Avoid Vimscript for modern Neovim work unless a concrete compatibility or technical requirement justifies it. A public example may use another ecosystem when that is itself the point of the demonstration.

## Checks

From the workspace root:

```sh
cargo fmt --all -- --check
cargo test --locked --workspace
cargo run --locked -p calculator -- "2 + 3 * 4"
cargo run --locked -p convergence -- crates/convergence/fixtures/assignment.pyglot
```

Keep the lockfile in sync with the pinned Pyglot Git revision and run the suite against the current public implementation before changing examples.
