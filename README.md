# Pyglot Examples

Standalone grammars, tutorials, and applications that consume [Pyglot](https://github.com/pyglot-systems/pyglot) as an external Rust dependency. This workspace complements the core implementation: reusable APIs and their tests live in [Pyglot](https://github.com/pyglot-systems/pyglot); complete consumer demonstrations live here.

## Try Pyglot

Install Rust with [rustup](https://rustup.rs/), then clone this repository. The checked-in `rust-toolchain.toml` selects the required toolchain. From the workspace root:

```sh
cargo run --locked -p quickstart --bin scan_and_parse
```

`accepted {"x": 1}` is the whole first lesson. The [quickstart](crates/quickstart/README.md) continues in four more binaries: a structural query over the same parse, the identical language as authored `.pyglot`/`.lex` files with rejections located by byte span, a lexer that keeps rule identity, emitted terminal, `skip` and dominance visibly separate, and a `LexicalSpec::builder()` construction proven to recognize the authored language token-for-token, alongside the native string rule checked against the streams its pre-native spelling was recorded producing and identical failure classification. Every printed line there is asserted by `cargo test -p quickstart`.

A language authored as one section-marked `.pyglot` description — a `lexer` section and a `parser` section — is built in one call instead: `TextLanguage::build(source)` returns the reusable text product, and `TextLanguage::build_with(source, options)` is the same call when the product must carry the authored role projection or the per-edge diagnostic records. [One combined description, one call](crates/quickstart/README.md#one-combined-description-one-call) shows that entry and the explicit multi-step route it composes.

For a grammar-and-scanner workbench rather than a guided sequence, use the lab:

```sh
cargo run --locked -p pyglot-lab -- check crates/pyglot-lab/grammars/parentheses.pyglot
cargo run --locked -p pyglot-lab -- parse \
  crates/pyglot-lab/grammars/parentheses.pyglot \
  --lexer crates/pyglot-lab/grammars/parentheses.lex \
  --input crates/pyglot-lab/fixtures/parentheses-valid.txt
```

The checker prints `ELR(1) parser generation: ready`; the parse command prints terminal/reduction observations and ends with `accepted`. Replace the input path with `-` and pipe text to read target input from stdin. Invalid input exits nonzero and writes its diagnostic to stderr.

## Structural search across languages

`pyglot-lab search` compiles the supplied grammar and lexer, validates one structural query against that grammar's schema, then reuses the prepared query for every input. It searches parser-produced component/terminal structure, not source text with regular expressions. For the checked-in JSON grammar, find object members and capture their keys and values:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --query '(component:Member (terminal:STRING) @key (component:Value) @value)' \
  --input crates/pyglot-lab/fixtures/editor-example.json
```

The text output begins with grouped source spans and ordered captures:

```text
crates/pyglot-lab/fixtures/editor-example.json:4..20 Member
  @key bytes 4..10 = "name"
  @value bytes 12..20 = "Pyglot"
```

Repeat `--input` to add files or pass a directory for recursive, deterministic path-order expansion. Use a comment-capable `--query-file` for maintained queries and `--captures-only` to emit capture source text for piping. `--format json` keeps the protocol-1 schema. Search exits 0 when matches exist, 1 when no matches exist, and 2 for grammar/query/input errors. Query children constrain an ordered subsequence of immediate children; they do not mean arbitrary descendants. See the [eight-stage structural-search tutorial](docs/tutorial/structural-search.md) for capture, span, C# 1.x, Lua, query-file, multi-input, and Rust API examples.

## Integrate into your toolchain

The package [calculator](crates/calculator/README.md) is a small external consumer using `lexer_source::parse`, `GlobalScannerPlan`, `ParserPlan`, and `parse_observed` to evaluate expressions and report byte-span errors. Start with:

```sh
cargo run --locked -p calculator -- "2 + 3 * 4"
```

Expected output is `14`. The ordinary construction entry for a language authored as one combined description is `TextLanguage::build`; the calculator's separate grammar and lexer texts are the explicit-control route, which keeps the lowered `LexicalSpec` in the caller's hands. For a progressive integration path, start with [a handwritten token source](crates/token-source/README.md), inspect generated tokens independently with `pyglot-lab scan`, then use the calculator for generated scanner + parser + semantic evaluation. For grammar-only conflict diagnostics, see [convergence](crates/convergence/README.md). The core repository also provides a JSON text-to-value example in its [JSON module](https://github.com/pyglot-systems/pyglot/blob/main/core/src/json.rs) and [stdin example](https://github.com/pyglot-systems/pyglot/blob/main/core/examples/json-parse.rs).

## C# subset toolchain

A vertically integrated C# toolchain consumes one shared source frontend
([`csharp-modernize`](crates/csharp-modernize/README.md)), so the CLI, LSP,
workbench, and Roslyn bridge all report the same lexical/parse status
(`AcceptedSubset`, `NotAccepted`, `NotAttempted`) and share one [capability
corpus](crates/csharp-modernize/fixtures/capabilities/corpus.json) (23 cases:
4 accepted, 7 not accepted, 12 not attempted).

The C# coverage is a bounded, authored subset, not a C# implementation: a
lookahead-free Unicode-mode scanner, a documented class/property/local/method/
return subset, honest coverage for unsupported constructs, and no semantic
analysis. Modernization candidates are syntax-pattern evidence: matching a type
spelling never establishes semantic type identity.

```sh
# Analysis CLI: lex / parse / inspect, plus the historic rewrite mode
cargo run --locked -p csharp-modernize -- parse crates/csharp-modernize/fixtures/sample.cs
cargo run --locked -p csharp-modernize -- rewrite crates/csharp-modernize/fixtures/sample.cs

# The shared capability corpus
cargo test --locked -p csharp-modernize

# LSP: C# is an ordinary-buffer language; the manifest's csharp.language_version
# gates the modernization code actions
cargo build --locked -p pyglot-lab --features lsp --bin pyglot-lsp

# Native workbench with a C# mode (read-only modernization preview)
cargo run --locked -p pyglot-visualizer
```

| Component | Demonstrates |
| --- | --- |
| [csharp-modernize](crates/csharp-modernize/README.md) | Shared frontend: lex/parse status, coverage issues, target-typed `new` candidates, Roslyn projection |
| [Neovim C#](editors/neovim/README.md) | C# in ordinary buffers: lexical highlighting, symbols/folds for accepted sources only, versioned code actions, `pyglot/csharpStatus` |
| [Visual workbench](crates/pyglot-visualizer/README.md) | C# mode: token/capture/outline views with a read-only modernization preview |
| [Roslyn bridge](experiments/csharp-roslyn/README.md) | Fail-closed compile/emit/execute of a projected accepted tree via pinned Roslyn 4.8.0 |
| [C# 1.x oracle](experiments/csharp-1.x/README.md) | Package-pinned historical Roslyn (2.3.0, `CSharp1`) fixture probes |
| [C# workbench tutorial](crates/csharp-modernize/tutorial/visualizer.md) | Progressive workbench walkthrough |

For the editor setup (`LangVersion` gating, status command) see the
[Neovim C# section](editors/neovim/README.md); for the Roslyn self-test and
end-to-end commands see the [bridge README](experiments/csharp-roslyn/README.md).

## Build a language

Start by changing the [parentheses grammar](crates/pyglot-lab/grammars/parentheses.pyglot) and its [scanner rules](crates/pyglot-lab/grammars/parentheses.lex), then check and run the result with `pyglot-lab`. This recursive grammar recognizes nested groups while keeping scanner declarations independent. The authored grammar and lexer texts currently use distinct source frontends; their `.pyglot`/`.lex` suffixes are not a self-identifying combined language format. For a checked, preview-only rename of a resolved nonterminal, see the [grammar-engineering tutorial](docs/tutorial/grammar-engineering/README.md).

The gallery currently includes:

| Example | Demonstrates | Run |
| --- | --- | --- |
| [Quickstart](crates/quickstart/README.md) | Shortest complete path: generated scanner and parser from authored text, structural query, `include_str!` language files, lexical identity, located rejections | `cargo run --locked -p quickstart --bin scan_and_parse` |
| [Grammar lab](crates/pyglot-lab/) | Generic `check`, `scan`, `parse`, structured output, and authored JSON specifications | Commands above |
| [Combined number-pairs example](crates/pyglot-lab/grammars/number-pairs-combined.pyglot) | One section-marked language file (lexer section, parser rule with authored `@left`/`@right` roles) through the corpus runner and the structural query API: pair acceptance, EOF refusal, role-qualified capture reused across inputs from one preparation, and the captured-pair fold | `cargo run --locked -p pyglot-lab -- corpus crates/pyglot-lab/number-pairs-corpus.json` |
| [Concise-authoring mini-script example](crates/pyglot-lab/grammars/mini-script-combined.pyglot) | A whole small language with no named terminal vocabulary: bare quoted literals in generic groups, `Reserved > NAME` dominance, fragments with a counted repeat, one skip rule, parser literals linked to the emitted terminals, `@name`/`@value`/`@result` roles — plus the pinned located refusals, token spans and role-qualified captures | `cargo run --locked -p pyglot-lab -- corpus crates/pyglot-lab/mini-script-corpus.json` |
| [Visual Parser Workbench](crates/pyglot-visualizer/README.md) | Native interactive view of generated canonical ELR pilot, scanner spans, component reductions, and diagnostics | `cargo run --locked -p pyglot-visualizer` |
| [Custom token source](crates/token-source/README.md) | Parser-only integration when another tool owns tokenization | `cargo run --locked -p token-source` |
| [Neovim JSON](editors/neovim/README.md) | Generated scanner + ELR parser over authored JSON specs; full-buffer diagnostics | `cargo build --locked -p pyglot-lab && nvim --headless -u NONE -l tests/neovim-json.lua` |
| [Kaleidoscope compiler](crates/kaleidoscope/README.md) | Generated frontend, interpreter, LLVM IR and optional JIT; [tutorial](crates/kaleidoscope/tutorial/README.md) | `cd crates/kaleidoscope && cargo run --locked -- run '2 + 3 * 4'` |
| [Calculator](crates/calculator/README.md) | Generated scanning, precedence, event-based evaluation, and failures | `cargo run --locked -p calculator -- "2 + 3 * 4"` |
| [State-machine DSL](crates/state-machine-dsl/README.md) | Authored DSL grammar, role-checked structural extraction, semantic validation, and execution-trace-backed DOT/Mermaid exports shared with the workbench's State machine mode | `cargo run --locked -p state-machine-dsl -- validate crates/state-machine-dsl/fixtures/valid/turnstile.sm` |
| [Grammar checker](crates/convergence/README.md) | External EBNF validation and conflict diagnostics | `cargo run --locked -p convergence -- crates/convergence/fixtures/assignment.pyglot` |

The lab supports human-readable output and an experimental version-1 JSON output used by the Neovim adapter. Its corpus covers accepted nested input, incomplete input, UTF-8 lexical failure, and an authored JSON grammar differentially checked against the core JSON parser's acceptance on shared samples. This differential is bounded evidence, not proof of full standards conformance or grammar equivalence.

## Real-language experiment: Lua 5.4 syntax subset

The grammar lab includes an independently authored, intentionally bounded Lua 5.4
recognition workload. It exercises nested `do`/`if`/`while` blocks, single-name
assignment/declarations, semicolons, final optional-expression `return`,
precedence/associativity productions, selected Lua short-string escapes
(including escaped CR/LF/CRLF and `\z` whitespace), line comments, decimal and
hexadecimal numerals, ASCII identifiers, keyword-vs-name boundaries, and UTF-8
bytes inside strings.
It is not a Lua implementation: it provides no execution or AST/value semantics.
The subset omits functions/calls, tables, multiple assignment/returns, `elseif`,
loops other than `while`, labels/goto, and other Lua syntax. Long-bracket strings
and comments require matching delimiter levels and are deliberately unsupported
by the current stateless regular-expression scanner. Escape numeric/codepoint
ranges and numeral value semantics are not validated.

From the examples workspace root:

```sh
cargo run --locked -p pyglot-lab -- check crates/pyglot-lab/grammars/lua54-subset.pyglot
cargo run --locked -p pyglot-lab -- parse crates/pyglot-lab/grammars/lua54-subset.pyglot \
  --lexer crates/pyglot-lab/grammars/lua54-subset.lex \
  --input crates/pyglot-lab/fixtures/lua54-valid.lua
python3 crates/pyglot-lab/fixtures/generate_lua54_workload.py
cargo test --locked -p pyglot-lab lua54_subset_corpus_separates_acceptance_from_scanner_limits
luac5.4 -p crates/pyglot-lab/fixtures/lua54-valid.lua
luac5.4 -p crates/pyglot-lab/fixtures/lua54-generated-workload.lua
```

The reproducible fixture matrix (sizes include source text and final newline):

| Fixture | Bytes | Expected lab result | Independent `luac5.4 -p` |
| --- | ---: | --- | --- |
| `lua54-valid.lua` | 521 | accept | accept |
| `lua54-generated-workload.lua` | 4,748 | accept | accept |
| `lua54-invalid.lua` | 69 | syntax rejection at EOF | reject |
| `lua54-invalid-return-followed.lua` | 30 | syntax rejection | reject |
| `lua54-invalid-escape.lua` | 37 | lexical rejection | reject |
| `lua54-unsupported-long-bracket.lua` | 109 | lexical failure at `[` | accept |
| `lua54-unsupported-long-comment.lua` | 161 | syntax rejection at comment body | accept |

The generated 4,748-byte workload is reproducible with the checked-in Python
script and contains 32 varied nested-block/expression cases; it is a syntax
workload, not a benchmark claim. The CLI integration test asserts accepted and
rejected outcomes, JSON failure kinds/spans, keyword-prefix arbitration, UTF-8
byte spans, and the long-bracket boundaries. Independent `luac5.4 -p` results in the
matrix were recorded by hand while the matrix was assembled and are not re-checked
automatically; the test suite does not require or invoke an external Lua
installation.

The valid workload includes `return;`, hexadecimal fractional numerals, escaped
physical newlines, and a return in a nested block followed by another outer-block
statement. The malformed cases are rejected by both parsers. The long-bracket
string witness is valid Lua but generated scanning fails at `[` (bytes 97..98).
The long-bracket comment is also valid Lua; the simple `--` line-comment rule
skips only its opener line, so the lab reports a syntax rejection inside the comment body,
at bytes 82..89 as recorded by that run. Unlike the spans elsewhere in this section, no
test in this repository pins that offset, so treat it as the observed outcome of the
recorded run rather than a contract. These are separate scanner-state limitations, not full-language
syntax claims.

A minimized grammar that models `return` as a repeatable ordinary statement
reproduces the construction conflict seen during development:

```sh
cargo run --locked -p pyglot-lab -- check crates/pyglot-lab/grammars/lua54-return-as-repeating-statement.pyglot
```

Expected: one `ShiftReduce` conflict on `NAME`. This is a grammar-construction
witness, not proof of language ambiguity. The runnable subset instead puts an
optional return at the end of each block, matching Lua's final-statement rule;
`return;` remains supported there. See [the grammar](crates/pyglot-lab/grammars/lua54-subset.pyglot),
[lexer](crates/pyglot-lab/grammars/lua54-subset.lex), and
[fixtures](crates/pyglot-lab/fixtures/) alongside the official
[Lua 5.4 reference manual](https://www.lua.org/manual/5.4/).

## Build and test

See the [functionality checks](docs/smoke-tests.md) for commands and expected results.

The workspace pins Pyglot to a Git revision of the canonical repository; `Cargo.lock` records that revision and the Rust dependencies. The visualizer uses `ParserPlan::inspect` from the pinned public core revision.

The last command is the Kaleidoscope suite: that package carries its own lockfile and is not a workspace member, so `cargo test --locked --workspace` passes without having run it.

```sh
cargo fmt --all -- --check
cargo test --locked -p pyglot-lab
cargo test --locked --workspace
cargo run --locked -p calculator -- "2 + 3 * 4"
cargo run --locked -p pyglot-lab -- scan \
  crates/pyglot-lab/grammars/parentheses.lex \
  --input crates/pyglot-lab/fixtures/parentheses-valid.txt
cd crates/kaleidoscope && cargo test --locked
```

For detailed legal-versus-conflicting convergence evidence, this repository links to the canonical Pyglot tests instead of duplicating their transition-network fixtures.

## License and development

The examples are available under either the [MIT License](LICENSE-MIT) or [Apache License, Version 2.0](LICENSE-APACHE). Each package declares `MIT OR Apache-2.0`. Pyglot was founded by Christoph Schmidpeter; see the license files and contribution guidance for project terms.

Copyright (c) 2026 Christoph Schmidpeter

Each Cargo package carries copies of the dual-license texts and project `NOTICE`, identical to the repository-level files. Dependency sources are not bundled; third-party dependencies and materials retain their own license and attribution notices.
