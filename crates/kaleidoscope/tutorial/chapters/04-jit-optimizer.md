# Chapter 4 — JIT and optimizer support

**LLVM source:** [Adding JIT and Optimizer Support](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl04.html)  
**Status here:** partial and executable; native expression JIT and a persistent interpreter REPL exist, but optimization passes and a persistent JIT/module lifecycle do not.

## Objective and Pyglot approach

The LLVM chapter adds target setup, optimization passes, JIT compilation, top-level expression execution, and a driver that retains compiled functions. This companion keeps LLVM optional and uses the same typed AST for a reference interpreter and an Inkwell JIT module. Pyglot's generated plans are rebuilt per `parse_item` call; no plan cache or persistent LLVM compilation environment is claimed. The separate interpreter REPL retains function definitions, one top-level item per line.

The `jit` command first checks emitter support, so interpreter-only loops, calls, `var/in`, and assignment are rejected before reference evaluation. For supported pure expressions it then evaluates the reference interpreter before native execution, keeping language-level division-by-zero errors from becoming platform-specific floating-point behavior. Conditional evaluation is lazy, so an unselected failing branch remains unexecuted in both interpreter and JIT.

The current JIT boundary looks up the generated `@main`, creates an engine, and calls it only after IR verification:

```rust
let function = module.get_function("main").ok_or("missing @main")?;
let engine = module
    .create_jit_execution_engine(OptimizationLevel::None)
    .map_err(|error| error.to_string())?;
// SAFETY: this module contains only the emitter's verified no-argument @main.
let value = unsafe { engine.run_function(function, &[]) };
```

The actual code maps LLVM errors to `String` and documents the unsafe call in [`src/main.rs`](../../src/main.rs). It contains no user IR, pointers, or external calls.

## Incremental path

1. Run default interpreter tests without LLVM.
2. Install a compatible LLVM 23.1.x development package only if testing the optional feature; use `llvm-config` and the crate's pinned Inkwell 0.11 / `llvm-sys` 231 integration.
3. Compare interpreter and JIT values over arithmetic, ordered `<` comparisons, nested branches, and a branch whose dead arm divides by zero.
4. Treat optimization and persistent JIT function registration as future work; do not call the current one-shot JIT an optimizer or confuse the interpreter REPL with a stateful JIT.

## Run and evidence

Default mode:

```sh
cargo test --locked
cargo run --locked -- run '2 + 3 * 4'
# 14
```

Optional LLVM mode:

```sh
cargo test --locked --features llvm llvm_jit_matches_the_interpreter_for_the_supported_subset
cargo test --locked --features llvm jit_rejects_for_loops_before_reference_evaluation
cargo test --locked --features llvm jit_rejects_mutable_variables_before_reference_evaluation
cargo run --locked --features llvm -- jit 'if 1 then 5 else 1 / 0'
# 5
cargo run --locked --features llvm -- jit '1 < 2'
# 1
```

The differential test uses the same `Expr` AST for both implementations and compares bit patterns for arithmetic, `<`, and conditionals. The JIT command is a single expression; `for/in` lowering, function definitions/calls, `var/in`/assignment storage, LLVM external-symbol mapping, optimizer passes, and retained JIT modules are not implemented. Interpreter loops, local mutation, definitions, and host extern bindings are separate features.

## Exercises

- Extend the interpreter REPL into a persistent JIT/module environment that compiles and retains definitions one top-level item per interaction.
- Specify redefinition and external-symbol behavior before adding LLVM module/JIT state.
- Add a constant-folding pass only after tests define whether it operates on AST, LLVM IR, or both; compare optimized and unoptimized results.
