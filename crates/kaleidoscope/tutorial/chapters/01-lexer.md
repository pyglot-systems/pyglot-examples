# Chapter 1 — Lexer

**LLVM source:** [Kaleidoscope Introduction and the Lexer](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl01.html)  
**Status here:** partial and executable.

## Objective and Pyglot approach

The LLVM chapter introduces token categories, identifiers and numeric values, reserved words, punctuation, comments, whitespace, and end of input. Its implementation teaches a hand-written scanner. Here, `tokens.lex` is authored input to Pyglot's lexical-description frontend; the example builds a `GlobalScannerPlan` and uses `GlobalScanner`. This changes the lesson from implementing a scanner loop to specifying and testing lexical policy.

The active [`tokens.lex`](../../tokens.lex) recognizes decimal/exponent numbers, identifiers, arithmetic and comparison symbols (`<`), assignment (`=`), commas, parentheses, comments, whitespace, and `def`/`extern`/`if`/`then`/`else`/`for`/`in`/`var`. Explicit dominance rules reserve each keyword without capturing longer names. A separate [`functions-calls.lex` fixture](../../fixtures/functions-calls.lex) retains an isolated scanner-policy experiment for the definition keywords.

## Incremental path

1. Read the number and identifier patterns and predict what the scanner does with `if iffy then thenx else elsewhere`.
2. Inspect the keyword-over-identifier edges; equal-length keyword matches win, while maximal munch keeps longer words as `IDENT`.
3. Run the focused scanner test, then change a pattern or dominance edge and update the assertion.
4. Extend the test to check skipped comments/whitespace and UTF-8 byte spans; do not infer token identity from the AST's decoded numeric value.

The parser observer later uses half-open UTF-8 byte spans to recover each token's source spelling. No dedicated token-dump CLI exists yet; the scanner behavior is directly tested at the public API boundary.

The Rust composition point is intentionally small:

```rust
let spec = lexer_source::parse(LEXER).map_err(|error| format!("{error:?}"))?;
let scanner_plan = GlobalScannerPlan::build_default(&spec)
    .map_err(|error| format!("{error:?}"))?;
let mut scanner = GlobalScanner::new(source, &scanner_plan);
```

This is the existing scanner boundary in [`src/main.rs`](../../src/main.rs), with error formatting abbreviated.

## Run and evidence

From `crates/kaleidoscope/`:

```sh
cargo test --locked active_definition_keywords_do_not_capture_longer_identifiers
cargo test --locked conditional_keywords_do_not_capture_longer_identifiers
cargo test --locked control_keywords_do_not_capture_longer_identifiers
cargo run --locked -- run 'if 0 then 1 else 2'
# 2
```

The conditional-keyword test asserts the exact sequence `IF("if"), IDENT("iffy"), THEN("then"), IDENT("thenx"), ELSE("else"), IDENT("elsewhere")`; the definition-keyword test asserts `DEF("def"), IDENT("define"), EXTERN("extern"), IDENT("external")`. The `run` command proves scanner composition with the generated parser and interpreter. A separate grammar-candidate test still pins the unseparated-module conflict:

```sh
cargo test --locked recorded_function_call_grammar_candidate_has_generator_conflicts
```

The active one-top-level parser and interpreter support definitions; that test's conflict applies only to its earlier ambiguous module grammar.

## Exercises

- Add a scanner test for `2.5e-3`, a comment containing non-ASCII text, and a final newline.
- Build a reusable `tokens` CLI mode that prints terminal identity, escaped lexeme, and byte range without constructing an AST.
- Add keyword-vs-identifier tests when introducing future reserved words; `def`, `extern`, `if`, `then`, `else`, `for`, `in`, and `var` already have active dominance coverage.
