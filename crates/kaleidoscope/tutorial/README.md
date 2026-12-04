# Pyglot Kaleidoscope companion: nine-chapter study

This independently written Rust companion follows all nine implementation chapters of the [official LLVM Kaleidoscope frontend tutorial](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/index.html), replacing its handwritten lexer/parser with Pyglot-generated scanning and parsing. The Rust interpreter and LLVM backend remain application code: Pyglot does not generate LLVM IR, optimize programs, emit object files, or produce debug metadata.

## Chapter map and implementation status

| Chapter | Official LLVM chapter | Companion status |
|---|---|---|
| 1 | [Introduction and the Lexer](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl01.html) | Partial: numeric/name/operator scanning, comments, and `def`/`extern`/`if`/`for`/`in`/`var` keywords; no standalone token-dump CLI yet. |
| 2 | [Implementing a Parser and AST](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl02.html) | Partial: generated grammar and typed AST for comparisons, loops, mutation, prototypes/definitions/externs/calls; recursive interpreter and persistent REPL; compiled subset performs static name, scope, and arity checks. |
| 3 | [Code generation to LLVM IR](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl03.html) | Partial: textual IR for arithmetic, comparisons, conditionals, post-test loops, and internal function definitions/calls; LLVM verification is optional; mutable storage and host extern calls remain unsupported. |
| 4 | [Adding JIT and Optimizer Support](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl04.html) | Partial: optional expression JIT plus `jit-repl`, which recompiles stored definitions and cross-checks each expression; optimizer passes and persistent JIT modules remain absent. |
| 5 | [Extending the Language: Control Flow](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl05.html) | Partial: lazy `if/then/else` and post-test `for/in` execute in the interpreter and lower to LLVM branch/`phi` CFGs; the compiled path is bounded by an interpreter preflight. |
| 6 | [Extending the Language: User-defined Operators](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl06.html) | Research/exercise only: the current grammar is static; dynamic precedence architecture is under investigation. |
| 7 | [Extending the Language: Mutable Variables](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl07.html) | Partial: interpreter `var/in`, identifier assignment, and mutable local parameters with shadow restoration; mutable storage and LLVM assignment lowering remain absent. |
| 8 | [Compiling to Object Code](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl08.html) | Not implemented: textual IR/JIT are not AOT object-file generation. |
| 9 | [Adding Debug Information](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl09.html) | Partial prerequisite only: AST nodes preserve UTF-8 byte ranges; LLVM source/debug metadata and DWARF are absent. |

“Partial” means the stated subset is executable and tested; it does not claim completion of the LLVM chapter. Chapter 10 of the LLVM site is its conclusion, not an implementation chapter in this nine-part sequence.

## Checkpoints and running the companion

There is one evolving implementation in [`../src/main.rs`](../src/main.rs) and [`../src/compiler.rs`](../src/compiler.rs), one authored lexer in [`../tokens.lex`](../tokens.lex), and one authored grammar in [`../grammar.pyglot`](../grammar.pyglot). Chapter files point to cumulative edits and focused test filters instead of copying nine versions of the compiler. This keeps grammar, AST, interpreter, and IR changes reviewable in the normal JJ history without allowing chapter snapshots to drift. Each chapter lists an executable filter where that feature exists; later chapters are explicitly marked as exercises until their evidence is implemented.

From `crates/kaleidoscope/`:

```sh
cargo test --locked
cargo run --locked -- run '2 + 3 * 4'
# 14
cargo run --locked -- run 'if 0 then 1 else 2'
# 2
cargo run --locked -- run '1 < 2'
# 1
cargo run --locked -- run 'var x = 1 in x = x + 2'
# 3
printf 'extern putchard(x)\nfor i = 0, i < 3 in putchard(48 + i)\n' | cargo run --locked -- repl
# declared external "putchard"
# 0120
printf 'def add(x, y) x + y\nadd(2, 3 * 4)\n' | cargo run --locked -- repl
# defined function "add"
# 14
printf 'extern sin(x)\nsin(0)\n' | cargo run --locked -- repl
# declared external "sin"
# 0
cargo run --locked -- ir 'if 1 then 2 else 3'
```

LLVM remains optional for scanning, parsing, AST inspection, interpretation, and textual IR. Default evidence keeps that feature off; the independent expected-value fixtures can be reproduced with Python alone:

```sh
cargo test --locked
python3 fixtures/generate_compiler_parity.py --check
```

With LLVM 23.1.x development headers/libraries and `llvm-config` installed, the compiled mode is explicit:

```sh
cargo test --locked --features llvm
cargo run --locked --features llvm -- ir 'if 1 then 2 else 3'
cargo run --locked --features llvm -- jit 'if 0 then 1 else 2'
printf 'def factorial(n) if n < 2 then 1 else n * factorial(n - 1)\nfactorial(6)\n' | cargo run --locked --features llvm -- jit-repl
# defined function "factorial"
# 720
```

The package pins Inkwell 0.11 / `llvm-sys` 231 through its `llvm23-1` feature; local feature verification used LLVM 23.1.5. `jit-repl` statically checks stored function bodies and signatures, then compares against the same immutable definition snapshot in the bounded interpreter with exact `f64::to_bits` equality, not a tolerance. Negative tests reject signed-zero and one-ULP mismatches, and an over-budget loop test proves interpreter preflight stops before native execution. Expected values in the generated fixtures come from Python recipes, not from either implementation. No LLVM installation is required for default chapters.

## How to study each chapter

Read the linked official chapter for its LLVM-specific context, then follow the companion page. Each page separates the source tutorial's objective from the Pyglot implementation choice, lists concrete edits and commands, gives expected output only for behavior that exists, and points to executable tests. For an unimplemented feature, the “target checkpoint” is clearly labeled as future behavior rather than presented as a passing command.

- [Chapter 1 — lexer](chapters/01-lexer.md)
- [Chapter 2 — parser and AST](chapters/02-parser-ast.md)
- [Chapter 3 — LLVM IR](chapters/03-ir.md)
- [Chapter 4 — JIT and optimization](chapters/04-jit-optimizer.md)
- [Chapter 5 — control flow](chapters/05-control-flow.md)
- [Chapter 6 — user-defined operators](chapters/06-user-defined-operators.md)
- [Chapter 7 — mutable variables](chapters/07-mutable-variables.md)
- [Chapter 8 — object code](chapters/08-object-code.md)
- [Chapter 9 — debug information](chapters/09-debug-information.md)

## Visual companion

The source-first [pipeline illustration](figures/pyglot-kaleidoscope-pipeline.png) is authored in [`pyglot-kaleidoscope-pipeline.typ`](figures/pyglot-kaleidoscope-pipeline.typ) and its tracked PNG preview was rendered with Typst 0.15.1. From the workspace root, run `scripts/check-typst-figures.sh` to build a fresh PNG and scalable SVG under ignored `target/typst/kaleidoscope/`; the build does not overwrite the tracked preview. Review the generated output before intentionally updating that preview. The image keeps its high-contrast dark palette in either reader theme and has descriptive Markdown alt text; it has no separate light-palette version. The figure is a conceptual boundary map, not a screenshot, machine graph, generated parse trace, or claim that the observer exposes backend execution. This follows the visualizer research's source-first Typst and static-preview approach while clearly distinguishing explanatory art from generated/observed artifacts.

![Conceptual source-to-consumer boundary map for the current Kaleidoscope slice.](figures/pyglot-kaleidoscope-pipeline.png)
