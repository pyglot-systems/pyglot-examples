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

The supported language currently recognizes decimal numbers, identifiers, unary minus, parentheses, and left-associative `+ - * /` with conventional precedence. The interpreter reports unknown variable names and division by zero as semantic errors, distinct from generated scanner/parser failures. It does not yet support function declarations/externs/calls, conditional or loop execution, mutable variables, JIT, object files, or debug locations. Identifiers parse so the distinction between syntactically valid and semantically bound names is visible.

## LLVM verification (opt-in)

LLVM dependencies are not needed for scanning, parsing, AST inspection, interpretation, or textual IR emission. With LLVM 23.1.x development headers/libraries and `llvm-config` available:

```sh
cargo test --locked --features llvm
cargo run --locked --features llvm -- ir '2 + 3 * 4'
```

The `llvm` feature selects Inkwell 0.11 / `llvm-sys` 231 through its `llvm23-1` feature and verifies emitted IR with LLVM. It does not JIT or execute the IR. Local verification was performed with LLVM 23.1.5; other platforms must install a compatible LLVM 23.1.x development package before enabling the feature. Without the feature, `ir` prints LLVM text but performs no LLVM verification.

## Progressive study

**Proposed repository integration:** add a “Kaleidoscope compiler” entry under the educational compiler examples in the parent examples README, linking to this package README. The package is intentionally standalone; no shared workspace manifest or README was changed during this isolated campaign.

1. **Lexing** — read [`tokens.lex`](tokens.lex): number/identifier patterns and comment/whitespace skipping. This first language slice has no keywords, so it needs no keyword-vs-identifier dominance policy. Change a rule and rerun tests.
2. **Grammar and precedence** — read [`grammar.pyglot`](grammar.pyglot): generated ELR parser, recursive unary expressions, and EBNF repetition for left-associative operator chains. Compare `2 + 3 * 4` and `(2 + 3) * 4`.
3. **AST and interpretation** — inspect `src/main.rs`: terminal observations use UTF-8 byte spans to recover the exact lexeme; bottom-up authored component reductions build caller-owned AST nodes. The AST currently discards source ranges after lexeme recovery. The observer surface gives component names and child arities but collapses EBNF occurrence/group identity; this example only uses the event shapes its generated grammar establishes.
4. **IR** — run `ir` with and without `--features llvm`. The emitter assigns SSA temporaries in expression evaluation order; Inkwell parses and verifies the module when enabled. Compare interpreter results and verify further expression cases as an exercise.

This is a chapter-1/early-chapter-2 educational slice, not a claim to implement the full Kaleidoscope language. In particular, user-defined operators and dynamic precedence remain unsupported: the grammar and generated parser are static. A future design must choose between a separate precedence-elaboration layer, regenerated parser plans per operator environment, or another explicit model; it must not pretend precedence declarations can alter the current parser at runtime. Generated plans are currently rebuilt for each invocation of `parse`, not cached across source inputs. No source-to-IR debug mapping is claimed because the public parse-event projection does not preserve each authored EBNF occurrence and the current application AST stores no source ranges.
