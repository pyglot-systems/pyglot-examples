# Chapter 7 — Mutable variables

**LLVM source:** [Extending the Language: Mutable Variables](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl07.html)  
**Status here:** interpreter subset executable: `var/in`, assignment, and mutable function parameters work with scoped `f64` bindings. LLVM storage/load/store lowering and mutable-parameter JIT support remain future work.

## Objective and Pyglot approach

The LLVM chapter adds local declarations, mutation, and mutable function arguments, then represents locations with allocas/loads/stores before optional promotion to SSA. Pyglot supplies recognition and parse observations; variable lifetime, scope, mutation, and storage semantics belong to this example's AST/evaluator and LLVM lowering.

The active grammar adds `VarExpression = VAR VarBindings IN Expr` and `Assignment = IDENT ASSIGN Expr` at the full-expression layer. A binding is `IDENT` with an optional `= Expr` initializer; assignment accepts only an identifier lvalue and is right-associative through its expression-valued RHS. The syntax has no semicolon operator, so a sequence is expressed with nested scope or a larger expression such as `(x = y = 5) + x + y`.

Each `var/in` expression creates sequential local bindings. Initializers run left-to-right before their own name is introduced, so an initializer can read an outer binding of the same name; later declarations can read earlier bindings. An omitted initializer is `0.0`. Assignment requires an existing binding, evaluates its RHS, stores and returns that value. Repeated names in one declaration list are permitted and shadow sequentially: `var x = 1, x = x + 1 in x` evaluates to `2`, then restores the prior `x`. Scope cleanup restores only names introduced or shadowed by `var/in` (and the loop induction name); evaluation is not transactional, so assignments to unrelated outer bindings completed before a later error remain visible. A loop induction binding remains scoped; assignment in its body mutates that binding, and the loop then applies its step and continuation test.

Top-level expressions receive a fresh environment, so local variables do not persist between REPL items. Function definitions and external declarations persist, while each call gets a fresh parameter map: assignment can mutate a parameter inside that call but cannot mutate the caller's variable. The interpreter retains source ranges for the `var/in`, each binding, and assignment nodes.

The textual IR/JIT emitter explicitly rejects `var/in` and assignment before JIT reference evaluation. Extending Chapter 3 requires entry-block storage, loads/stores, correct scope restoration in generated control flow, and differential tests before considering `mem2reg`.

## Incremental path

1. Inspect the `VarBinding` reductions for initialized and default-zero declarations; compare the source ranges retained on the binding and whole expression.
2. Trace `var x = x + 1 in x` with an outer `x`, then `var x = 1, y = x + 2 in y` to see initializer scope and left-to-right visibility.
3. Evaluate `x = y = 5` and confirm assignment is right-associative, returns the assigned value, and updates only existing bindings.
4. Check nested shadow restoration on normal return and errors, then mutate a function parameter and a `for/in` induction binding.
5. Keep interpreter success distinct from backend support: `ir` and `jit` reject mutable nodes until storage lowering is implemented.

## Run and evidence

From `crates/kaleidoscope/`:

```sh
cargo run --locked -- run 'var x = 1 in x = x + 2'
# 3
cargo run --locked -- run 'var x = 0, y = 0 in (x = y = 5) + x + y'
# 15
printf 'def bump(n) n = n + 1\nbump(4)\nvar local = 7 in local\n' | cargo run --locked -- repl
# defined function "bump"
# 5
# 7
cargo test --locked var_and_assignment_syntax_build_typed_nodes_with_source_ranges
cargo test --locked malformed_var_binding_lists_are_syntax_errors
cargo test --locked assignments_require_existing_bindings_and_return_the_new_value
cargo test --locked var_bindings_initialize_sequentially_default_zero_and_restore_scope
cargo test --locked scope_errors_restore_local_names_without_rolling_back_outer_mutations
cargo test --locked repl_supports_scoped_variables_and_mutable_function_parameters
cargo test --locked repl_rejects_unknown_assignment_target_before_rhs_side_effects
cargo test --locked repl_scoped_variables_do_not_persist_between_top_level_items
cargo test --locked control_keywords_do_not_capture_longer_identifiers
```

The REPL retains function definitions, but the `local` binding above exists only for its own expression. Additional tests pin assignments to loop indices, nested same-name restoration, and initializer/body error cleanup. With LLVM enabled, `cargo test --locked --features llvm jit_rejects_mutable_variables_before_reference_evaluation` checks the backend boundary; it does not claim mutable-variable JIT support.

## Exercises

- Add function-local allocas and assignment loads/stores to the LLVM emitter; verify every generated module and test interpreter/JIT agreement.
- Model scope cleanup on all code-generation error paths, then test `mem2reg` promotion without changing the interpreter's assignment result or shadowing rules.
- Decide whether the REPL should gain explicit global bindings; keep them separate from expression-local `var/in` unless persistence semantics are specified.
