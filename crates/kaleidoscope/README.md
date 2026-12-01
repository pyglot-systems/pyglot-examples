# Kaleidoscope: Pyglot frontend, Rust interpreter, optional LLVM

An independently written, deliberately small companion to the [official LLVM Kaleidoscope tutorial](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/index.html). It uses the public `pyglot` Git dependency at revision `7d8a5ca8fcb6f8827d1393dc15917a39498a8fb6`; its own manifest and lockfile make this a separately buildable consumer. Build the lexer specification, scanner plan, grammar and parser plan in `parse`, then observe parser events to assemble an application-owned expression AST. The interpreter and IR emitter consume that AST independently.

## Run

From this directory:

```sh
cargo test --locked
cargo run --locked -- run '2 + 3 * 4'
# 14
cargo run --locked -- run 'if 0 then 1 else 2'
# 2
printf 'def add(x, y) x + y\nadd(2, 3 * 4)\n' | cargo run --locked -- repl
# defined function "add"
# 14
printf 'extern sin(x)\nsin(0)\n' | cargo run --locked -- repl
# declared external "sin"
# 0
cargo run --locked -- ast '-(2 + 3) * 4'
cargo run --locked -- ir '2 + 3 * 4'
```

The active language recognizes decimal numbers, identifiers, unary minus, parentheses, left-associative `+ - * /` with conventional precedence, `if condition then value else value`, function definitions, extern declarations, and calls. Conditionals bind more weakly than arithmetic; use parentheses when a conditional is an arithmetic operand. The interpreter evaluates only the selected branch; its line-oriented `repl` retains function definitions, supports recursion and arity checks, and resolves declared native externs `sin`, `cos`, and `sqrt`. The LLVM emitter/JIT still handle expressions without function calls or function definitions. Unknown names, arity mismatches, and division by zero are semantic errors, distinct from scanner/parser failures. Still unimplemented: loops; mutable bindings/assignment; user-defined operators and dynamic precedence; object files; and LLVM debug locations. Name lookup remains caller-owned and is tested with a prebound value.

The retained [`conditional-expression-conflict.pyglot`](fixtures/conditional-expression-conflict.pyglot) put `if` at `Factor` while giving its arms full `Expr` syntax; this is ambiguous, e.g. `if 1 then 2 else 3 + 4` has two trees. The minimized grammar and Bison canonical-LR counterexample are retained beside it. The active low-precedence formulation is in [`grammar.pyglot`](grammar.pyglot). The first [`functions-calls.pyglot`](fixtures/functions-calls.pyglot) module grammar is ambiguous: without a terminator, `def f() 1 - 2 - 3` can split the function body and following top-level expression at either minus; the minimized Pyglot/Bison witness is retained. The active grammar chooses one top-level item per parse in the validated combined formulation from [`functions-conditional-top-level.pyglot`](fixtures/functions-conditional-top-level.pyglot): definitions, externs, calls, and conditionals are now parsed into application AST nodes, and the interpreter `repl` persists definitions between input lines. [`functions-calls-top-level.pyglot`](fixtures/functions-calls-top-level.pyglot) remains the simpler ready alternative. Bison canonical-LR(1) checks are bounded evidence for these formulations, not claims about all grammars. The active lexer and [`functions-calls.lex`](fixtures/functions-calls.lex) tests both preserve keyword dominance over longer identifiers.

## LLVM verification (opt-in)

LLVM dependencies are not needed for scanning, parsing, AST inspection, interpretation, or textual IR emission. With LLVM 23.1.x development headers/libraries and `llvm-config` available:

```sh
cargo test --locked --features llvm
cargo run --locked --features llvm -- ir '2 + 3 * 4'
cargo run --locked --features llvm -- jit '2 + 3 * 4'
```

The `llvm` feature selects Inkwell 0.11 / `llvm-sys` 231 through its `llvm23-1` feature, verifies emitted IR, and enables `jit` execution on the native x86 target. The feature-gated test suite compares JIT results to interpreter results for arithmetic and nested conditionals, including an unselected branch that would divide by zero. The `jit` command evaluates the pure expression with the reference interpreter first, so language-level errors such as division by zero are rejected before native execution. Local verification was performed with LLVM 23.1.5; other platforms must install a compatible LLVM 23.1.x development package before enabling the feature. Without the feature, `ir` prints LLVM text but performs no LLVM verification, and `jit` reports that the feature is required.

## Progressive study

The complete nine-chapter companion is indexed in [`tutorial/README.md`](tutorial/README.md). It maps every chapter to the original LLVM page, states the current completion level, links the single evolving implementation and focused tests, and distinguishes verified behavior from planned exercises. The code is centralized in this crate rather than copied into nine diverging snapshots; the JJ history and test filters provide reviewable cumulative checkpoints.

The LLVM feature remains optional. Function declarations/definitions/calls currently execute in the interpreter only; function IR/JIT lowering, user-defined operators/dynamic precedence, loops, mutable variables, object files and debug metadata are not yet implemented. In particular, operator precedence is fixed by the generated grammar; current plans are rebuilt for each `parse` invocation and are not cached per operator environment. The AST retains target-source UTF-8 byte ranges but the emitter does not consume them for LLVM debug metadata, so this is not a complete source-to-IR map.

**Proposed repository integration:** add a “Kaleidoscope compiler” entry under the educational compiler examples in the parent examples README, linking here. This package is standalone; no shared workspace manifest or README was changed during this isolated campaign.

### Independent grammar-conflict check (optional)

The minimized `.y` files under `fixtures/` are Bison grammars, not compiler implementations. With GNU Bison 3.8.2 or newer, the following commands reproduce the canonical-LR counterexamples for the two ambiguous candidate forms and verify the alternative:

```sh
bison -Wcounterexamples -o /tmp/ambiguous-if.c fixtures/canonical-lr1-conditional-ambiguous.y
bison -Wcounterexamples -o /tmp/unseparated-function.c fixtures/canonical-lr1-functions-unseparated.y
bison -Werror=conflicts-sr -Werror=conflicts-rr -o /tmp/ready.c fixtures/canonical-lr1-functions-conditional-ready.y
```

The first two commands should print shift/reduce witnesses with distinct derivations; the third should succeed without conflict warnings. The corresponding Pyglot fixture tests separately pin the production generator's result. These checks establish ambiguity for the *specific candidate grammars* and canonical-LR(1) readiness for the alternative grammar; they do not prove anything about every possible grammar or about unimplemented compiler semantics.
