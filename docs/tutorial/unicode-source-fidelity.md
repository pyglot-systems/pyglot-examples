# Unicode source fidelity with one small language

This runnable chapter uses the same generic grammar lab as other languages; it does not add a Unicode-specific parser. The checked-in `unicode-assignment.pyglot` grammar defines `Document = Assignment*` and `Assignment = IDENT EQUALS STRING`. Its lexer declares identifiers with Unicode `XID_Start`/`XID_Continue` properties (plus `_` by explicit policy), an ASCII `=` token, quoted strings, and skipped ASCII whitespace. Verify the behavior from the examples workspace root:

```sh
cargo run --locked -p pyglot-lab -- check crates/pyglot-lab/grammars/unicode-assignment.pyglot
cargo run --locked -p pyglot-lab -- scan crates/pyglot-lab/grammars/unicode-assignment.lex \
  --input crates/pyglot-lab/fixtures/unicode/valid-source.pg
cargo run --locked -p pyglot-lab -- parse \
  crates/pyglot-lab/grammars/unicode-assignment.pyglot \
  --lexer crates/pyglot-lab/grammars/unicode-assignment.lex \
  --input crates/pyglot-lab/fixtures/unicode/valid-source.pg
```

The scanner's identifier property syntax is exercised by these commands and by `tests/unicode_tutorial.rs`; it is not inferred from a Rust identifier rule. The grammar and lexer stay separate reusable inputs, just as for JSON, C#, and Lua. The checked-in `parse` command currently produces (selected complete output):

```text
terminal IDENT bytes 0..6
terminal EQUALS bytes 7..8
terminal STRING bytes 9..17
reduce Assignment arity 3
...
terminal IDENT bytes 84..88
terminal EQUALS bytes 89..90
terminal STRING bytes 91..121
reduce Assignment arity 3
reduce Document arity 6
accepted
```

The ellipsis omits four complete assignments, not an unverified claimed output line.

## The fixture and its exact bytes

`crates/pyglot-lab/fixtures/unicode/valid-source.pg` contains:

```text
变量 = "你好"
مجموع = "مرحبا"
αβγ = "数学"
é = "é"
é = "é"
name = "👩🏽‍💻 🇩🇪 x̄"
```

The parser reports `terminal IDENT bytes 0..6` for `变量`: the two ideographs occupy six UTF-8 bytes. The last string token is `bytes 91..121`, exactly 30 bytes including its quotes. Its content contains ten Unicode scalar values and occupies fifteen UTF-16 code units: `👩🏽‍💻` is four scalars/seven UTF-16 units, `🇩🇪` is two scalars/four UTF-16 units, and `x̄` is two scalars/two UTF-16 units; the two spaces make twelve scalars/seventeen units, and the quotes add two scalars/two units. These are different coordinate systems, not interchangeable offsets.

Precomposed `é` and decomposed `é` are both accepted as identifiers, with spans `62..64` and `72..75` respectively. They may look alike, but their UTF-8 spellings differ (two versus three bytes) and Pyglot does not normalize them. The test independently slices the original UTF-8 source at those byte spans. A combining mark is allowed after an identifier-start character by XID_Continue, but the separate `invalid-leading-combining.pg` fixture begins with that mark and is rejected at bytes `0..2`.

To check line-ending preservation, the integration test feeds this source directly over stdin using CRLF:

```text
α = "a"\r\n变量 = "你好"\r\n
```

The second identifier begins at byte 10, not at a character-count-derived offset. Newline policy belongs to the source bytes and lexer; offsets remain half-open UTF-8 byte ranges.

One compact coordinate witness is `a👩🏽‍💻é\r\n变量`. The exact UTF-8 slices are `a` at `0..1`, the supplementary emoji sequence at `1..16`, decomposed `é` at `16..19`, CRLF at `19..21`, and `变量` at `21..27`. The first line before CRLF is 19 bytes, seven Unicode scalar values, and ten UTF-16 code units. The second line starts after the two-byte line ending; its two ideographs occupy six bytes, two scalars, and two UTF-16 units. `tests/unicode_tutorial.rs` independently asserts these slices and counts. These coordinates are not user-perceived grapheme columns, and this standalone witness does not imply the assignment identifier lexer accepts emoji.

## Structural search over the same source

A structural query selects immediate grammar-derived children rather than matching spellings in arbitrary text:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/unicode-assignment.pyglot \
  --lexer crates/pyglot-lab/grammars/unicode-assignment.lex \
  --query '(component:Assignment (terminal:IDENT) @name (terminal:STRING) @value)' \
  --input crates/pyglot-lab/fixtures/unicode/valid-source.pg \
  --format text
```

The query asks for an `Assignment` whose ordered immediate-child subsequence includes an `IDENT` and then a `STRING`; `EQUALS` may remain between them. The captures refer to exact source-bound nodes, not to decoded identifiers or values. The observed first and last roots are `0..17` and `84..121`, and the decomposed identifier's root is `72..83`. The command's observed text includes:

```text
valid-source.pg:0..17 Assignment @name=String("变量") @value=String("\"你好\"")
valid-source.pg:72..83 Assignment @name=String("e\u{301}") @value=String("\"e\u{301}\"")
valid-source.pg:84..121 Assignment @name=String("name") @value=String("\"👩🏽‍💻 🇩🇪 x\u{304}\"")
```

The CLI's human output currently renders captured values with Rust debug escaping; that is intentional for unusual/control-containing text and remains distinct from structural identity. Protocol JSON retains the raw captured text plus checked span. Run the test target for asserted output and byte boundaries:

```sh
cargo test --locked -p pyglot-lab --test unicode_tutorial
```

Search is grammar-parametric: use `json.pyglot`/`json.lex`, `experiments/csharp-1.x/csharp1-core.pyglot`/`csharp1.lex`, or `lua54-subset.pyglot`/`lua54-subset.lex` with this same command and query engine. Only the grammar, lexer, and query change; no per-language search engine is introduced.

## What this example does not claim

The language intentionally accepts only `=` as an operator. ASCII hyphen-minus (`-`), minus sign (`−`), en dash (`–`), em dash (`—`), and fullwidth hyphen-minus (`－`) are not aliases here; they are accepted only inside the quoted-string token. Fullwidth brackets are not delimiters. There is no mixed-bracket pairing rule, grapheme-aware identifier, bidi/security validation, visual-confusable policy, or NFC equivalence. The lexer sees code points according to its declared regular expressions; applications decide whether additional normalization or security policy is appropriate.

All location claims in this chapter are **target-input** byte spans. They are separate from grammar-source diagnostics, Unicode scalar indices, UTF-16 editor coordinates, and user-perceived grapheme boundaries. See the [structural search tutorial](structural-search.md) for broader query progression and the [smoke tests](../smoke-tests.md) for repo-level commands; consult the editor documentation for editor-coordinate conversion rather than converting offsets by visual columns.
