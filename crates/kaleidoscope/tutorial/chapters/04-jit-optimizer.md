# Chapter 4 — JIT and optimizer support

**LLVM source:** [Adding JIT and Optimizer Support](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl04.html)  
**Status here:** partial and executable; the optional one-shot expression JIT and `jit-repl` both run LLVM, while interpreter definitions persist and compiled definitions are rebuilt into a fresh module per expression. Optimization passes and a persistent JIT/module lifecycle are not implemented.

## Objective and Pyglot approach

The LLVM chapter adds target setup, optimization passes, JIT compilation, top-level expression execution, and a driver that retains compiled functions. This companion keeps LLVM optional and uses the same typed AST for a reference interpreter and Inkwell modules. Pyglot's generated plans are rebuilt per `parse_item` call; the compiled REPL also rebuilds a module from all stored internal definitions for each expression rather than retaining JIT code. Both REPLs preserve the one-top-level-item-per-line boundary.

The `jit` command accepts a single expression; `jit-repl` additionally retains user-defined internal functions and compiles calls, recursion, conditionals, and `for/in`. Before native execution, both paths statically check supported syntax, variable bindings, callable names, and arities; mutable `var/in`/assignment and calls to host externs are rejected. The interpreter then preflights the expression before LLVM execution, preserving language-level errors such as division by zero, non-advancing loops, and the shared loop budget. Conditional evaluation is lazy, so an unselected failing branch remains unexecuted in both implementations.

The current JIT boundary looks up the generated `@main`, creates an engine, and calls it only after IR verification:

```rust
let function = module
    .get_function(entry_name)
    .ok_or_else(|| format!("missing @{entry_name}"))?;
let engine = module
    .create_jit_execution_engine(OptimizationLevel::None)
    .map_err(|error| error.to_string())?;
// SAFETY: the selected compiler entry is verified, no-argument, and returns double.
let value = unsafe { engine.run_function(function, &[]) };
```

The implementation maps LLVM errors to `String` and documents the unsafe call in [`src/compiler.rs`](../../src/compiler.rs). The module contains only compiler-generated IR for the checked AST: no user-supplied IR, raw pointers, or unresolved external calls.

## Incremental path

1. Run default interpreter tests without LLVM.
2. Install a compatible LLVM 23.1.x development package only if testing the optional feature; use `llvm-config` and the crate's pinned Inkwell 0.11 / `llvm-sys` 231 integration.
3. Compare interpreter and JIT values over arithmetic, ordered `<`, nested branches, post-test loops, recursive/forward internal calls, and a dead branch that divides by zero.
4. Regenerate and check the independent fixture corpus before reviewing parity changes; keep LLVM opt-in and its test command separate from default evidence.
5. Treat optimization and persistent JIT function registration as future work; do not call module-per-expression recompilation an optimizer or persistent JIT.

## Run and evidence

Default mode:

```sh
cargo test --locked
cargo run --locked -- run '2 + 3 * 4'
# 14
```

Optional LLVM mode:

```sh
# Default evidence keeps LLVM disabled; expected values are regenerated independently.
cargo test --locked
cargo test --locked parity_check_rejects_signed_zero_and_one_ulp_divergence
python3 fixtures/generate_compiler_parity.py --check

# Optional compiled path uses LLVM 23.1.x through the explicit feature.
cargo test --locked --features llvm
cargo test --locked --features llvm generated_independent_fixtures_match_interpreter_and_llvm
cargo test --locked --features llvm interpreter_loop_budget_rejects_jit_before_native_execution
cargo test --locked --features llvm jit_repl_checks_semantics_before_execution_and_keeps_session_live
cargo run --locked --features llvm -- jit 'if 1 then 5 else 1 / 0'
# 5
printf 'def factorial(n) if n < 2 then 1 else n * factorial(n - 1)\nfactorial(6)\n' | cargo run --locked --features llvm -- jit-repl
# defined function "factorial"
# 720
```

The differential test reads generated source/answer pairs from `fixtures/compiler-parity.tsv`. `fixtures/generate_compiler_parity.py` constructs programs and expected values from Python arithmetic, `math.factorial`, and explicit language-spec constants; it does not call either Kaleidoscope path. The feature-gated test parses each item, stores definitions in the interpreter runtime, and compares interpreter and native results using exact `f64::to_bits` equality—not a tolerance—against those independent values. A negative unit test injects signed-zero and one-ULP differences to prove the comparator rejects backend divergence. Each module is emitted from the current immutable definition snapshot; the same runtime is then preflighted under its 100,000-iteration loop budget, and no native entry runs if that preflight fails. This preflight is not a native timeout: a backend bug that turns a terminating source loop into a native infinite loop remains unguarded. Finite loop trip counts are unobservable in result fixtures because `for/in` returns `0.0` and the compiled subset excludes mutation and host effects; dedicated CFG/LLVM verification tests provide structural loop evidence. The supported compiled slice includes loops and internal functions/calls, but excludes mutable storage and host extern calls. LLVM optimization passes and retained JIT modules remain future work; each expression rebuilds the current internal definitions into a verified module.

## Exercises

- Extend the interpreter REPL into a persistent JIT/module environment that compiles and retains definitions one top-level item per interaction.
- Specify redefinition and external-symbol behavior before adding LLVM module/JIT state.
- Add a constant-folding pass only after tests define whether it operates on AST, LLVM IR, or both; compare optimized and unoptimized results.
