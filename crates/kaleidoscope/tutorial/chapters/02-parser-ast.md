# Chapter 2 — Parser and AST

**LLVM source:** [Implementing a Parser and AST](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl02.html)  
**Status here:** partial and executable; definitions/prototypes/externs/calls, `<` comparisons, conditionals, `for/in`, `var/in`, and identifier assignment parse into typed AST nodes. The interpreter REPL supports the full implemented language subset; the optional LLVM compiler checks names, bindings, and arities and lowers internal functions plus control flow, while host extern calls and mutable-variable storage remain unsupported.

## Objective and Pyglot approach

The LLVM chapter separates syntax from AST representation and introduces primary expressions, binary precedence, function prototypes/definitions, calls, and top-level expressions. Instead of handwritten recursive descent plus precedence climbing, this companion authors EBNF in [`grammar.pyglot`](../../grammar.pyglot), builds a generated `ParserPlan`, and folds `SourceParseEvent` component reductions into a caller-owned Rust AST.

The active grammar starts with `TopLevel = Definition | External | Expr` and one top-level item per parse. `Expr = Conditional | ForExpression | VarExpression | Assignment | Comparison` keeps these full-expression forms below `Comparison = Arithmetic (LT Arithmetic)?`; arithmetic/term levels, recursive unary minus, and parenthesized expressions remain below comparison. Repetition over arithmetic operators is folded left-to-right into AST nodes, giving multiplication-before-addition and left associativity; `<` is single-use/non-associative. `Assignment = IDENT ASSIGN Expr` is right-associative and permits only identifier lvalues. `VarBindings` separates declaration lists from expressions, and each `VarBinding` has an optional initializer. Parentheses are required when a whole conditional, loop, variable expression, or assignment is used as an arithmetic operand. This avoids the ambiguous factor-level conditional grammar retained in [`conditional-expression-conflict.pyglot`](../../fixtures/conditional-expression-conflict.pyglot). `Prototype`, `Parameters`, `Arguments`, and `CallSuffix` reductions build names, definition/external nodes, and call arguments; `ForExpression`, `VarExpression`, and `Assignment` build typed nodes with byte ranges. The interpreter uses these nodes in its REPL.

The AST nodes carry target-source byte ranges. The public observer reports component names and child arities, not a lossless authored EBNF occurrence tree; the builder relies only on shapes established by this grammar.

## Incremental path

1. Trace `2 + 3 * 4` through `Arithmetic`, `Term`, and `Factor`; compare it with `(2 + 3) * 4`.
2. Inspect `AstBuilder::reduce`, `fold_binary`, and `primary` in [`src/main.rs`](../../src/main.rs). Each component reduction replaces its consumed stack suffix with one semantic item.
3. Compare `if 1 then 2 else 3 + 4` with `(if 1 then 2 else 3) + 4`. The first gives `2`; the parenthesized form gives `6`.
4. Add grammar alternatives only alongside AST-shape and malformed-input tests. Do not equate a parser-generation conflict with a complete parse or an ambiguity proof.

The left fold's essential Rust construction is:

```rust
let range = SourceRange { start: lhs.range.start, end: rhs.range.end };
lhs = Expr {
    kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
    range,
};
```

The implementation captures the left range before moving `lhs`; see `fold_binary` for the full loop and error checks.

The function/call experiments provide a useful grammar lesson. `Module = Declaration* Expr` with an unterminated function-body expression is ambiguous: `def f() 1 - 2 - 3` can split the body and following expression at either minus. The active grammar uses the conflict-free one-top-level-item boundary and builds on the combined function/call/conditional formulation with comparison, `for/in`, `var/in`, and assignment productions. The AST builder and interpreter implement that subset; the REPL accepts one complete item per line, ignores blank/comment-only lines, and continues after errors while returning a failing process status. Matching extern prototypes may precede definitions, and a Kaleidoscope definition takes precedence over a host binding at call time. The details and independent canonical-LR witnesses are in the [conflict analysis](../../README.md#independent-grammar-conflict-check-optional).

The LLVM semantic pass is downstream of parsing: it builds a callable-signature table from stored definitions/externs, checks each definition body in its parameter scope, then checks the expression. Loop induction variables have a temporary scope. Unknown names, free variables, wrong arities, external calls without an LLVM binding, and mutable forms fail before IR emission; source byte ranges are retained in those semantic diagnostics. The `jit-repl` keeps the same one-item-per-line boundary while compiling stored definitions with each expression.

## Run and evidence

```sh
cargo test --locked generated_parse_and_interpret_arithmetic
cargo test --locked conditionals_bind_weakly_and_parentheses_enable_arithmetic_use
cargo test --locked function_syntax_builds_prototypes_definitions_and_calls
cargo test --locked comparison_and_for_syntax_build_typed_nodes_with_source_ranges
cargo test --locked for_loop_scopes_restore_shadowed_names_even_on_errors
cargo test --locked repl_executes_for_loops_with_default_explicit_and_shadowed_indices
cargo test --locked var_and_assignment_syntax_build_typed_nodes_with_source_ranges
cargo test --locked malformed_var_binding_lists_are_syntax_errors
cargo test --locked var_bindings_initialize_sequentially_default_zero_and_restore_scope
cargo test --locked repl_supports_scoped_variables_and_mutable_function_parameters
cargo test --locked repl_scoped_variables_do_not_persist_between_top_level_items
cargo test --locked interpreter_persists_definitions_and_evaluates_recursive_calls
cargo test --locked function_calls_report_unknown_names_arity_and_invalid_prototypes
cargo test --locked semantic_check_rejects_unknown_names_arity_and_mutation_before_emission
cargo test --locked semantic_check_uses_function_parameters_and_reports_free_variables
cargo test --locked external_declarations_require_a_binding_and_can_bind_host_functions
cargo test --locked matching_definition_is_preferred_over_declared_host_external
cargo test --locked repl_ignores_blank_and_comment_only_lines
cargo test --locked repl_reports_syntax_errors_and_continues_the_session
cargo test --locked repl_reports_bad_calls_and_continues_the_session
cargo test --locked malformed_call_and_prototype_boundaries_are_syntax_errors
cargo test --locked ast_retains_nested_source_ranges_after_a_multibyte_comment
cargo run --locked -- ast '2 + 3 * 4'
printf 'def add(x, y) x + y\nadd(2, 3 * 4)\n' | cargo run --locked -- repl
printf 'extern sin(x)\nsin(0)\n' | cargo run --locked -- repl
```

Expected semantic value for `2 + 3 * 4` is `14`; the AST root is addition with multiplication on the right. The definition example prints `defined function "add"` then `14`; the external example prints `declared external "sin"` then `0`. A loop using `putchard` emits `012` and then prints its `0.0` result; `var x = 1 in x = x + 2` returns `3`. Tests also verify empty/nonempty parameter and argument lists, comparison/loop/variable source ranges, nested-scope restoration, mutable local parameters, recursion, host binding checks, and the low-precedence conditional distinction.

## Exercises

- Add a verified host-symbol binding for LLVM `extern` calls while preserving the explicit boundary between semantic arity checks and platform symbol resolution.
- Keep the one-item parse boundary in the REPL, or design explicit separators and a distinct module AST before accepting multi-item source files.
- Add source-attributed syntax-error tests for malformed parameter lists, missing call delimiters, and body/argument arity boundaries.
