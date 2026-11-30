# Calculator: generated scanner and parser

This small calculator is an external consumer of Pyglot. It keeps the lexer and grammar in separate authored files, compiles them into reusable plans, scans UTF-8 input with byte spans, and folds source-facing reductions into an `f64` result.

The grammar encodes conventional precedence with EBNF repetition: `Expr` handles addition/subtraction, `Term` handles multiplication/division, and `Factor` handles unary minus, numbers, and parenthesized expressions. The semantic fold evaluates each repeated operator chain from left to right. The demonstration uses `ParserPlan::parse_observed`; its bottom-up component-reduction events provide the children needed by the evaluator.

## Run

From the workspace root:

```sh
cargo run -p calculator -- "2 + 3 * 4"
printf '(-2 + 5) * 3\n' | cargo run -p calculator
```

Expected output:

```text
14
9
```

Try invalid input to see a structured error and byte span:

```sh
cargo run -p calculator -- "1 + @"
```

The command exits unsuccessfully and reports a `LexicalFailure` at bytes `4..5`. The scanner and parser preserve lexical failure, premature EOF, and unexpected-token errors as distinct cases.

Run the example tests with `cargo test -p calculator`. They exercise precedence, parentheses, unary minus, exponent/fraction numbers, invalid-character spans, premature EOF, and semantic division-by-zero handling.

## Scope

The lexer accepts decimal and exponent notation and the usual arithmetic operators. Values use Rust `f64`, so this is a teaching/demo numeric policy rather than arbitrary-precision arithmetic. The semantic observer cannot abort parsing; it records semantic failures and reports them after the parse completes. Parser conflict and source-language boundaries are documented in the [Pyglot architecture guide](https://github.com/pyglot-systems/pyglot/blob/main/ARCHITECTURE.md).
