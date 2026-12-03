# Pyglot Examples

This repository contains standalone, public-facing examples that consume Pyglot as an external dependency. Keep examples independently buildable, based on conventional public parsing problems, and within the documented public API. Do not copy examples between this repository and the canonical library; link to a library-owned example when it already demonstrates the same behavior.

## Implementation-language convention

Prefer Rust for substantive implementation, reusable language analysis, and source-backed editor tooling. Keep language recognition and analysis in shared Rust code rather than duplicating it in editor languages. Use Lua for Neovim-specific setup, filetype registration, buffer lifecycle, diagnostics, extmarks, and lightweight presentation. Avoid Vimscript for modern Neovim work unless a concrete compatibility or technical requirement justifies it. A public example may use another ecosystem when that is itself the point of the demonstration.

## Semantic commentary

Maintain sufficient semantic and algorithmic commentary throughout complex implementations. Explain conceptual operations, semantic phases, motivation, invariants and correctness constraints rather than narrating mechanical code operations. The conceptual meaning of an algorithm should be understandable without reverse-engineering individual assignments, loops and data structures. Apply this to new implementations and to existing algorithms when substantially modifying them; comment density follows semantic complexity, not line count.

## Checks

From the workspace root:

```sh
cargo fmt --all -- --check
cargo test --locked --workspace
cargo run --locked -p calculator -- "2 + 3 * 4"
cargo run --locked -p convergence -- crates/convergence/fixtures/assignment.pyglot
```

Keep the lockfile in sync with the pinned Pyglot Git revision and run the suite against the current public implementation before changing examples.

## Development and integration workflow

- Use `draft` as the development and integration branch.
- Develop independently where appropriate and integrate completed,
  reviewed changes continuously into `draft`.
- Prefer linear history and fast-forward integration where practical.
  Use merges when required to preserve meaningful history.
- Validate the integrated development revision, including relevant
  tests and cross-repository compatibility checks.
- Keep `main` as the accepted, validated project baseline.
- Promotion from `draft` to `main` is a separate, deliberate
  operation, not an automatic consequence of development integration.
- Do not rewrite published history or bypass branch protection.

## Publication boundary

This repository's instructions do not restate the publication policy. Agents
never publish, by any mechanism, on any bookmark: work ends at a local commit on
the development bookmark, followed by a receipt naming the bookmark, the current
remote revision and the proposed local revision. The user performs every push and
every promotion. The canonical policy lives in the assistant-context repository
documentation; this section is a pointer to it, not a second source of truth.
