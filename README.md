# Pyglot Examples

Standalone grammars, tutorials, and applications that consume [Pyglot](https://github.com/pyglot-systems/pyglot) as an external Rust dependency. This workspace complements the core implementation: reusable APIs and their tests live in [Pyglot](https://github.com/pyglot-systems/pyglot); complete consumer demonstrations live here.

## Try Pyglot

Install Rust with [rustup](https://rustup.rs/), then clone this repository. The checked-in `rust-toolchain.toml` selects the required toolchain. From the workspace root:

```sh
cargo run --locked -p pyglot-lab -- check crates/pyglot-lab/grammars/parentheses.pyglot
cargo run --locked -p pyglot-lab -- parse \
  crates/pyglot-lab/grammars/parentheses.pyglot \
  --lexer crates/pyglot-lab/grammars/parentheses.lex \
  --input crates/pyglot-lab/fixtures/parentheses-valid.txt
```

The checker prints `ELR(1) parser generation: ready`; the parse command prints terminal/reduction observations and ends with `accepted`. Replace the input path with `-` and pipe text to read target input from stdin. Invalid input exits nonzero and writes its diagnostic to stderr.

## Integrate into your toolchain

The package [calculator](crates/calculator/README.md) is a small external consumer using `lexer_source::parse`, `GlobalScannerPlan`, `ParserPlan`, and `parse_observed` to evaluate expressions and report byte-span errors. Start with:

```sh
cargo run --locked -p calculator -- "2 + 3 * 4"
```

Expected output is `14`. For a progressive integration path, start with [a handwritten token source](crates/token-source/README.md), inspect generated tokens independently with `pyglot-lab scan`, then use the calculator for generated scanner + parser + semantic evaluation. For grammar-only conflict diagnostics, see [convergence](crates/convergence/README.md). The core repository also provides a JSON text-to-value example in its [JSON module](https://github.com/pyglot-systems/pyglot/blob/main/core/src/json.rs) and [stdin example](https://github.com/pyglot-systems/pyglot/blob/main/core/examples/json-parse.rs).

## Build a language

Start by changing the [parentheses grammar](crates/pyglot-lab/grammars/parentheses.pyglot) and its [scanner rules](crates/pyglot-lab/grammars/parentheses.lex), then check and run the result with `pyglot-lab`. This recursive grammar recognizes nested groups while keeping scanner declarations independent. The authored grammar and lexer texts currently use distinct source frontends; their `.pyglot`/`.lex` suffixes are not a self-identifying combined language format.

The gallery currently includes:

| Example | Demonstrates | Run |
| --- | --- | --- |
| [Grammar lab](crates/pyglot-lab/) | Generic `check`, `scan`, `parse`, structured output, and authored JSON specifications | Commands above |
| [Custom token source](crates/token-source/README.md) | Parser-only integration when another tool owns tokenization | `cargo run --locked -p token-source` |
| [Neovim JSON](editors/neovim/README.md) | Generated scanner + ELR parser over authored JSON specs; full-buffer diagnostics | `cargo build --locked -p pyglot-lab && nvim --headless -u NONE -l tests/neovim-json.lua` |
| [Calculator](crates/calculator/README.md) | Generated scanning, precedence, event-based evaluation, and failures | `cargo run --locked -p calculator -- "2 + 3 * 4"` |
| [Grammar checker](crates/convergence/README.md) | External EBNF validation and conflict diagnostics | `cargo run --locked -p convergence -- crates/convergence/fixtures/assignment.pyglot` |

The lab supports human-readable output and an experimental version-1 JSON output used by the Neovim adapter. Its corpus covers accepted nested input, incomplete input, UTF-8 lexical failure, and an authored JSON grammar differentially checked against the core JSON parser's acceptance on shared samples. This differential is bounded evidence, not proof of full standards conformance or grammar equivalence.

## Build and test

The workspace pins Pyglot to a Git revision of the canonical repository; `Cargo.lock` records that revision and the Rust dependencies. A clean external build therefore needs no local Pyglot checkout after the pinned commit is available from the public repository.

```sh
cargo fmt --all -- --check
cargo test --locked -p pyglot-lab
cargo test --locked --workspace
cargo run --locked -p calculator -- "2 + 3 * 4"
cargo run --locked -p pyglot-lab -- scan \
  crates/pyglot-lab/grammars/parentheses.lex \
  --input crates/pyglot-lab/fixtures/parentheses-valid.txt
```

For detailed legal-versus-conflicting convergence evidence, this repository links to the canonical Pyglot tests instead of duplicating their transition-network fixtures.

## License and development

The examples are available under either the [MIT License](LICENSE-MIT) or [Apache License, Version 2.0](LICENSE-APACHE). Each package declares `MIT OR Apache-2.0`. Pyglot was founded and is maintained by Christoph Schmidpeter and contributors; see the license files and contribution guidance for project terms.
