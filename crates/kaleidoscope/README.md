# Kaleidoscope: Pyglot frontend, Rust interpreter, optional LLVM

An independently written, deliberately small companion to the [official LLVM Kaleidoscope tutorial](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/index.html). It uses the public `pyglot` Git dependency at revision `7d8a5ca8fcb6f8827d1393dc15917a39498a8fb6`; its own manifest and lockfile make this a separately buildable consumer. Build the lexer specification, scanner plan, grammar and parser plan in `parse`, then observe parser events to assemble an application-owned expression AST. The interpreter and IR emitter consume that AST independently.

## Run

From this directory:

```sh
cargo test --locked
cargo run --locked -- run '2 + 3 * 4'
# 14
cargo run --locked -- ast '-(2 + 3) * 4'
cargo run --locked -- ir '2 + 3 * 4'
```

The supported language currently recognizes decimal numbers, identifiers, unary minus, parentheses, and left-associative `+ - * /` with conventional precedence. The interpreter reports unknown variable names and division by zero as semantic errors, distinct from generated scanner/parser failures. The LLVM JIT command executes only this arithmetic subset. The language does not yet support function declarations/externs/calls, conditional or loop execution, mutable variables, object files, or debug locations. Identifiers parse separately from binding: the evaluator resolves names through a caller-owned environment (tested with a prebound value), while the CLI starts with an empty environment. The exact attempted `if`-expression extension is retained at [`fixtures/conditional-expression-conflict.pyglot`](fixtures/conditional-expression-conflict.pyglot); an executable test pins its current parser-generation conflict. This reports a generator conflict only, not a claim that the source language is ambiguous or that the conditional construct is intrinsically unsupported. A keyword-dominance lexer candidate is retained at [`fixtures/functions-calls.lex`](fixtures/functions-calls.lex); tests build its scanner plan and confirm `def`/`extern` win over `IDENT` while longer identifiers remain identifiers. The corresponding larger call/definition/extern grammar is at [`fixtures/functions-calls.pyglot`](fixtures/functions-calls.pyglot). After factoring shared prefixes, parser-plan generation still returns shift/reduce conflicts. Its test pins that bounded result, not a claim that function definitions or calls are inherently unsupported.

## LLVM verification (opt-in)

LLVM dependencies are not needed for scanning, parsing, AST inspection, interpretation, or textual IR emission. With LLVM 23.1.x development headers/libraries and `llvm-config` available:

```sh
cargo test --locked --features llvm
cargo run --locked --features llvm -- ir '2 + 3 * 4'
cargo run --locked --features llvm -- jit '2 + 3 * 4'
```

The `llvm` feature selects Inkwell 0.11 / `llvm-sys` 231 through its `llvm23-1` feature, verifies emitted IR, and enables `jit` execution on the native x86 target. The feature-gated test suite compares JIT results to interpreter results for representative arithmetic expressions. The `jit` command evaluates the pure expression with the reference interpreter first, so language-level errors such as division by zero are rejected before native execution. Local verification was performed with LLVM 23.1.5; other platforms must install a compatible LLVM 23.1.x development package before enabling the feature. Without the feature, `ir` prints LLVM text but performs no LLVM verification, and `jit` reports that the feature is required.

## Progressive study

**Proposed repository integration:** add a “Kaleidoscope compiler” entry under the educational compiler examples in the parent examples README, linking to this package README. The package is intentionally standalone; no shared workspace manifest or README was changed during this isolated campaign.

1. **Lexing** — read [`tokens.lex`](tokens.lex): number/identifier patterns and comment/whitespace skipping. This first language slice has no keywords, so it needs no keyword-vs-identifier dominance policy. Change a rule and rerun tests.
2. **Grammar and precedence** — read [`grammar.pyglot`](grammar.pyglot): generated ELR parser, recursive unary expressions, and EBNF repetition for left-associative operator chains. Compare `2 + 3 * 4` and `(2 + 3) * 4`.
3. **AST and interpretation** — inspect `src/main.rs`: terminal observations use UTF-8 byte spans to recover exact lexemes and expression ranges; bottom-up authored component reductions build caller-owned AST nodes that retain half-open target-source byte ranges, including explicit grouping ranges. The observer surface gives component names and child arities but collapses authored EBNF occurrence identity; this example only uses event shapes its generated grammar establishes.
4. **IR/JIT** — run `ir` with and without `--features llvm`, then run `jit` with the feature enabled. The emitter assigns SSA temporaries in expression evaluation order; Inkwell parses/verifies the module and executes it through the native JIT. Feature-gated tests compare interpreter and JIT results, including arithmetic precedence and associativity.

This is a chapter-1/early-chapter-2 educational slice, not a claim to implement the full Kaleidoscope language. In particular, user-defined operators and dynamic precedence remain unsupported: the grammar and generated parser are static. A future design must choose between a separate precedence-elaboration layer, regenerated parser plans per operator environment, or another explicit model; it must not pretend precedence declarations can alter the current parser at runtime. Generated plans are currently rebuilt for each invocation of `parse`, not cached across source inputs. The application AST retains target-source UTF-8 byte ranges, but does not attach them as LLVM debug metadata. No complete source-to-IR debug mapping is claimed: the public parse-event projection collapses authored EBNF occurrence identity and the emitter currently does not consume AST ranges.
