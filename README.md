# Pyglot Examples

Standalone grammars, tutorials, and small applications that consume [Pyglot](https://github.com/pyglot-systems/pyglot) as an external Rust dependency. This repository is independently buildable and complements the canonical [Pyglot implementation](https://github.com/pyglot-systems/pyglot): reusable APIs, implementation tests, benchmarks, and small package-level examples live there; complete consumer demonstrations live here. Christoph Schmidpeter is the project founder and maintainer.

## Examples

| Example | Demonstrates | Run |
| --- | --- | --- |
| [Calculator](crates/calculator/README.md) | Authored lexer and EBNF sources, generated scanning, precedence, bottom-up semantic evaluation, byte-span diagnostics, and invalid input | `cargo run -p calculator -- "2 + 3 * 4"` |
| [ELR(1) grammar checker](crates/convergence/README.md) | External EBNF validation through public `ParserPlan::build`, with structured conflict categories and diagnostics | `cargo run -p convergence -- crates/convergence/fixtures/assignment.pyglot` |

The JSON text-to-value implementation and stdin example are maintained in the core library rather than duplicated here: see the [JSON module](https://github.com/pyglot-systems/pyglot/blob/main/core/src/json.rs) and [JSON example](https://github.com/pyglot-systems/pyglot/blob/main/core/examples/json-parse.rs).

## Build and test

Install Rust using [rustup](https://rustup.rs/), then clone this repository. The checked-in `rust-toolchain.toml` selects the required nightly toolchain and components automatically. The workspace pins Pyglot to a reviewed Git revision of the canonical repository, and the lockfile records that revision together with resolved Rust dependencies. No local Pyglot checkout is required once the pinned commit is available at the public repository.

```sh
cargo test --locked --workspace
cargo run --locked -p calculator -- "2 + 3 * 4"
cargo run --locked -p convergence -- crates/convergence/fixtures/assignment.pyglot
```

Expected calculator output:

```text
14
```

For detailed legal-versus-conflicting convergence evidence, this repository links to the canonical Pyglot test instead of duplicating its transition-network fixture.

## License

The examples are available under either the [MIT License](LICENSE-MIT) or [Apache License, Version 2.0](LICENSE-APACHE). Each package declares `MIT OR Apache-2.0`.
