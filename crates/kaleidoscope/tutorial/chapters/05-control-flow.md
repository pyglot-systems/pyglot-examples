# Chapter 5 — Control flow

**LLVM source:** [Extending the Language: Control Flow](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl05.html)  
**Status here:** partial and executable: `if/then/else` and interpreter `for/in` are implemented; `<` comparisons lower to IR/JIT, but loop IR/JIT lowering is not.

## Objective and Pyglot approach

The LLVM chapter extends the language with value-producing conditionals and a loop expression, then lowers them to blocks and branches. The active [`grammar.pyglot`](../../grammar.pyglot) keeps `Conditional`, `ForExpression`, `VarExpression`, and `Assignment` at the full-expression level, with `Comparison` above them and arithmetic beneath comparison. This avoids making full-expression constructs arithmetic factors: the `else`, loop-body, and variable-body expressions may contain arithmetic, while these full-expression forms used as arithmetic operands must be parenthesized. The single `<` comparison is intentionally non-associative (`a < b < c` is rejected).

The Rust interpreter evaluates an `if` condition once and only evaluates its selected branch. Conditions use ordered-nonzero truth, matching LLVM's `fcmp one`: zero and NaN are false. The LLVM path creates then/else/merge blocks and joins their values with `phi`. `<` evaluates to numeric `1.0` or `0.0`; its IR uses ordered `fcmp olt` followed by `uitofp`, so NaN remains false.

The loop syntax is `for variable = start, end[, step] in body`. The interpreter evaluates `start` once in the surrounding environment, shadows the variable, then executes the body, evaluates `step` (default `1.0`), updates the variable, and evaluates `end` as a continuation predicate. This is the tutorial's post-test order: the body runs at least once even when the first evaluated `end` predicate is false. The body value is discarded and a completed loop returns `0.0`. The induction binding is restored on both success and error, including nested loops that shadow the same name. A shared per-expression budget caps total body executions at 100,000 across nested loops and calls; a non-advancing step with a still-true predicate also errors rather than hanging the REPL.

`extern putchard(x)` binds the standard output callback so loop executions are observable in examples. It accepts integral ASCII codes `0..=127`, writes that character, and returns `0.0`. This is interpreter-only; `for/in` currently has an explicit LLVM IR/JIT unsupported diagnostic.

## Incremental path

1. Test true, false, nested, and parenthesized conditionals; put a division-by-zero expression in the unselected arm to prove evaluation is lazy.
2. Inspect the AST range from `if` through the end of the else arm.
3. Read the emitted branches and `phi`; nested arms must name their actual final predecessor block.
4. Trace interpreter `for/in` ordering, post-test continuation semantics, default/explicit steps, body-value discard, loop-variable restoration, and the shared work budget. LLVM loop-block/`phi` lowering remains future work.

## Run and evidence

```sh
cargo run --locked -- run 'if 0 then 1 else 2'
# 2
cargo run --locked -- run '1 < 2'
# 1
printf 'extern putchard(x)\nfor i = 0, i < 3 in putchard(48 + i)\n' | cargo run --locked -- repl
# declared external "putchard"
# 0120
cargo test --locked conditionals_evaluate_only_the_selected_branch_and_nest
cargo test --locked comparison_and_for_syntax_build_typed_nodes_with_source_ranges
cargo test --locked for_loop_scopes_restore_shadowed_names_even_on_errors
cargo test --locked for_loops_reject_nonprogress_and_bound_execution
cargo test --locked loop_budget_is_shared_across_function_calls
cargo test --locked loop_budget_resets_for_each_top_level_expression
cargo test --locked repl_executes_for_loops_with_default_explicit_and_shadowed_indices
cargo test --locked repl_rejects_invalid_putchard_calls_without_output
```

With LLVM enabled, `cargo test --locked --features llvm llvm_jit_matches_the_interpreter_for_the_supported_subset` covers comparison results and nested branch execution. `cargo test --locked --features llvm jit_executes_only_the_selected_conditional_branch` exercises a dead division-by-zero branch, while `jit_rejects_for_loops_before_reference_evaluation` pins the explicit loop-codegen boundary.

## Exercises

- Lower the implemented `for variable = start, end[, step] in body` to LLVM loop blocks and a `phi` induction value without changing its post-test semantics.
- Add IR/JIT tests for default/explicit/negative steps, nested loops, non-finite predicates, and loop-variable restoration; keep the loop's result at `0.0`.
- Extend the static comparison grammar deliberately (for example `<=`/`>`), including precedence, NaN behavior, and canonical-LR conflict checks.
