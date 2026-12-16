# Quickstart

Five small programs that are the shortest complete path from authored language text
to an accepted parse, and back again when the input is not in the language. Each
one is a separate binary so it can be read, run and replaced on its own:

| Step | Binary | What it establishes |
| --- | --- | --- |
| 1 | [`scan_and_parse`](src/bin/scan_and_parse.rs) | Two authored blocks in memory → a scanner plan and a parser plan → one accepted input |
| 2 | [`structural_query`](src/bin/structural_query.rs) | An opt-in component/terminal view of the same parse, queried with a named pattern |
| 3 | [`authored_files`](src/bin/authored_files.rs) | The same language as real `.pyglot`/`.lex` files, plans built once and reused, rejections located by byte span |
| 4 | [`lexical_identity`](src/bin/lexical_identity.rs) | Rule identity, emitted terminal, `skip`, `fragment` and dominance as four different things |
| 5 | [`programmatic_spec`](src/bin/programmatic_spec.rs) | The same lexical model built by a program instead of authored text, with the native string rule checked against recorded pre-native streams, all proven by assertion |

```sh
cargo run --locked -p quickstart --bin scan_and_parse
cargo run --locked -p quickstart --bin structural_query
cargo run --locked -p quickstart --bin authored_files
cargo run --locked -p quickstart --bin lexical_identity
cargo run --locked -p quickstart --bin programmatic_spec
```

Every output below is copied from an actual run, and
[`tests/quickstart_cli.rs`](tests/quickstart_cli.rs) asserts each one exactly, so
none of it can drift from the implementation.

Steps 1 to 5 assemble two plans from two authored texts. When a language is authored as
*one* section-marked `.pyglot` description instead, [one call](#one-combined-description-one-call)
builds the same reusable product.

## Step 1 — generate a scanner and a parser, then parse

```text
accepted {"x": 1}
```

The grammar and the lexer are separate authored texts that meet only at execution:
`ParserPlan::build` compiles grammar text, `lexer_source::parse` lowers lexer text
to a `LexicalSpec`, and `GlobalScannerPlan::build_default` validates that
specification into a scanner plan. `GlobalScanner` is then just one `TokenSource`
the parser can consume, which is why a scanner can be replaced — or a parser fed
from a different source entirely — without touching either plan.

`parse` answers one question: is this input a member of the authored language? The
[calculator](../calculator/README.md) shows the next step, folding application
values from the same parse with `parse_observed`.

## Step 2 — ask the parse about its structure

```text
key: "x"
value: 1
```

`StructuralPlan::new(&parser)` derives the component/terminal catalog from the
parser plan; nothing about step 1 changes. `StructuralDocument::parse` keeps the
exact input buffer it scanned, so `document.text(node)` resolves a capture against
the source that produced it. The query

```text
(component:Member (terminal:STRING) @key (component:Value (terminal:NUMBER)) @value)
```

constrains an ordered subsequence of *immediate* children — nested forms are not
"any descendant" — and `terminal:`/`component:` keep the two categories distinct
even when a rule and a terminal share a spelling.

This projection is coarse on purpose: component and terminal kinds, observed child
order, and the spans the token source supplied. It is **not** a lossless CST: no
trivia, no authored EBNF occurrence path, and no inferred semantic fields. See the
[eight-stage structural search tutorial](../../docs/tutorial/structural-search.md)
and the [pyglot-lab](../pyglot-lab/README.md) `search` command for the same
machinery at scale.

## Step 3 — author the language in files

```text
accepted {"a": 1, "b": 2}
accepted {}
rejected {"a": }: UnexpectedToken at bytes 6..7; expected ["NUMBER"]
rejected {"ä": }: UnexpectedToken at bytes 7..8; expected ["NUMBER"]
rejected {"a": 1,, "b": 2}: UnexpectedToken at bytes 8..9; expected ["STRING"]
accepted {"ä": 1}
rejected {"a": 1} @ trailing: LexicalFailure at bytes 9..10; expected []
```

[`language/json-like.pyglot`](language/json-like.pyglot) and
[`language/json-like.lex`](language/json-like.lex) are ordinary files pulled in with
`include_str!`. The frontends, the lowering and the plans are identical to step 1 —
`include_str!` embeds *text*, it is not a precompiled artifact, and this program
still generates its plans at startup. Deployment that ships no generator at all is
a different path, measured in the core repository's
[runtime artifact example](https://github.com/pyglot-systems/pyglot/blob/main/examples/runtime-artifact/README.md).

The plans are built once and then used for seven inputs, because plan construction is
the expensive phase and depends on nothing about the input. Rejections carry the
failure category, the UTF-8 byte span the scanner located, and the terminals the
parser was prepared to accept there. A lexical failure reports an empty expected
set: the scanner could not produce a token at all, so no terminal was viable at
that position. `ParseFailure` has no `Display` implementation, so the application
formats the fields it wants to show — see `describe` in the source.

The two `"ä"` cases are deliberate and they are a pair: the rejected inputs differ
only in whether the key is ASCII, so the same offending `}` is located at byte 7..8
and not at 6..7. Spans everywhere here are UTF-8 byte offsets, not character counts,
and that is asserted by the pinned output rather than by prose.

## Step 4 — rule, terminal, skip, fragment, dominance

```text
"value"  rule KEYWORD  -> terminal KEYWORD
"x1"     rule IDENT    -> terminal IDENT
"42"     rule DECIMAL  -> terminal NUMBER
"0x1f"   rule HEX      -> terminal NUMBER
```

The lexer this step scans with is
[`language/lexical-identity.lex`](language/lexical-identity.lex), and the test
negates its `KEYWORD > IDENT` line by removing that line from the same text, so the
negative case below cannot outlive the example. Four distinctions that collapse into
bugs when a system conflates them:

- **Rule identity vs emitted terminal.** `DECIMAL` and `HEX` recognize different
  languages and emit the same `NUMBER`. The authored rule name survives as
  provenance (`spec.rule(id).provenance`), so a diagnostic can name what the author
  wrote rather than what the machine matched.
- **Skip is a disposition, not a token.** `COMMENT` and `WS` consumed input and
  produced nothing: four lines above, and no gap in the token stream where they
  matched.
- **A `fragment` is never a competitor.** `ALPHA` and `ALNUM` are reusable names in
  their own namespace; `x1` matches both, yet neither becomes a token.
- **Dominance is explicit, directed and non-transitive, and it applies to rules.**
  `KEYWORD > IDENT` is required because both rules match exactly five bytes of
  `value` and maximal munch cannot decide. Remove the line and scanner validation
  fails with a lexical conflict instead of silently preferring whichever rule was
  declared first; `tests/quickstart_cli.rs` derives that negative fixture from this
  file, so the claim stays true. Step 5 shows the same relation on the programmatic
  route, where there is no declaration syntax and it is `dominates(keyword, ident)`
  between rule ids. Declaration order is never a priority.

This binary scans without any grammar, which is the other half of the point: a
scanner plan emits terminal names and knows nothing about parsers.

## Step 5 — build the same model in a program

```text
"{" -> LBRACE
"\"x\"" -> STRING
":" -> COLON
"1" -> NUMBER
"}" -> RBRACE
authored and programmatic routes agree: 5 tokens
native string rules reproduce the recorded pre-migration streams: 6 inputs, both routes
a backslash line feed is refused as intended: no token, stop at byte 0, failure at byte 0..1
[^] would widen the language: "\"a\\\nb\"" is one STRING 0..6 under it
skip adjacency and lexical failure agree: 5 tokens, stop at byte 8, offending byte 10
dominance declared between rule ids resolves what declaration order cannot: [("KEYWORD", "value")]
```

`lexer_source::parse` is the authoring route. `LexicalSpec::builder()` is the route
for a specification a *program* produces: a language generator, a migration from
another scanner description, or a transform that rewrites rules before any text
exists. Both routes speak native lexical expressions — the builder is handed
[`RegularExpression`] values, not a regex spelling of them — and each
`emit`/`skip`/`emit_literal` call returns its `LexicalRuleId`. The last line above is
what that buys: a `KEYWORD`/`IDENT` competition is rejected until
`dominates(keyword, ident)` is declared between the two returned ids, which is
`KEYWORD > IDENT` from step 4 with the syntax removed.

Both routes lower into the same `LexicalSpec` model and pass the same validator —
`GlobalScannerPlan::build`, whose `build_default` form uses the default resource
limits — so they are not two scanners. Four things are asserted rather than claimed:

- **Routes.** One `(terminal, lexeme)` stream from the authored file and from the
  builder. `STRING` and `NUMBER` are native classes on both sides, so the two routes
  meet at one `Pattern::Regular` lowering rather than at an interoperability spelling.
- **Migration.** The `STRING` rule is checked against token streams *recorded* from the
  whole-rule regex this rule used before native expressions became the authoritative
  authoring form. Recorded behaviour can be wrong; a second expression restating the
  same pattern cannot be, which is why the evidence is a table of inputs and streams
  rather than a second rule.
- **Escape operand.** The rule's escape operand is `[^
]`, one scalar narrower than the
  any-scalar atom `[^]`, and the binary shows that this is a decision: both routes must
  refuse `"a\` followed by an actual line feed, located at byte `0..1`, while the file
  with `[^]` substituted scans all six bytes as one `STRING`. The two operands agree on
  every other escape, including ``, form feed, U+2028 and U+0085, so the exclusion is
  precisely the line feed and not "line endings" in general.
- **Disposition and failure.** An input ending in two whitespace scalars and then a
  character no rule admits must produce the same tokens, the same `no_token_cause()`
  and the same stop offset from both plans, with the located span naming the offending
  byte and not the position where skipping stopped.

## One combined description, one call

Everything above authors the lexer and the grammar as two texts and assembles the two
plans by hand. A language can also be authored as **one** section-marked `.pyglot`
description — a `lexer` section and a `parser` section, like the lab's
[number-pairs description](../pyglot-lab/grammars/number-pairs-combined.pyglot) — and
then the ordinary entry is one call:

```rust
use pyglot::syntax::environment::{BuildOptions, TextLanguage};
use pyglot::structural::{query, StructuralDocument, StructuralPlan};

const SOURCE: &str = "lexer\nNUMBER = [0-9]+ -> NUMBER\nWS = [\\x20]+ -> skip\n\
    parser\naxiom Pair\nPair = @left NUMBER @right NUMBER\n";

// One call: section structure, linkage, grammar lowering, parser generation and the
// validated scanner plan. Per input, `recognize` allocates only a `GlobalScanner`.
let text = TextLanguage::build(SOURCE).expect("combined description builds");
assert!(text.recognize("12 34").is_ok());
assert!(
    text.recognize("12").is_err(),
    "an unpaired number is not in the language"
);

// Optional evidence is opt-in: it changes retained records, never the language.
let evidence = BuildOptions {
    authored_roles: true,
    diagnostics: true,
    ..BuildOptions::default()
};
let text = TextLanguage::build_with(SOURCE, evidence).expect("builds with evidence");
assert!(text.parser().authored_roles().is_some());
assert!(!text.diagnostic_entries().is_empty());

// Structural work pairs with the product's own plans. The authored field schema is
// carried by the parser plan, so `left:` resolves with nothing else threaded through.
let structural = StructuralPlan::new(text.parser());
let prepared = structural
    .compile_query("(Pair left: (NUMBER) @first)")
    .expect("role-qualified query prepares");
let document =
    StructuralDocument::parse(&structural, text.scanner_plan(), "12 34").expect("parses");
let matched = query(document.tree(), &prepared)
    .expect("query runs")
    .remove(0);
assert_eq!(document.text(matched.captures[0].1), Some("12"));
```

`build` is `compile_with(source, BuildOptions::default())` followed by
`into_text_language()` — the same executable plan and the same validated scanner plan,
not a second builder. `build_with` is the call that decides which optional projections
the product carries: `authored_roles` embeds the grammar's `@name` projection inside the
parser plan, which is what a role-qualified query such as `left:` resolves against, and
`diagnostics` retains the per-edge authored diagnostic records. A parser-only
description has no lexical rules, so no scanner is derivable and `TextLanguage::build`
refuses it by name; that description is a host-token-source language, reached through
the handle below.

The multi-step route stays the explicit-control path, and composes the identical
product:

```rust
use pyglot::syntax::environment::{self as source_environment, BuildOptions, TextLanguage, TextLanguageBuildError};
use pyglot::structural::{StructuralDocument, StructuralPlan};

const SOURCE: &str = "lexer\nNUMBER = [0-9]+ -> NUMBER\nWS = [\\x20]+ -> skip\n\
    parser\naxiom Pair\nPair = @left NUMBER @right NUMBER\n";

let evidence = BuildOptions {
    authored_roles: true,
    ..BuildOptions::default()
};
let linked = source_environment::compile_with(SOURCE, evidence).expect("compiles");
assert!(
    linked.lexical_spec().is_some(),
    "the lexer section lowered a LexicalSpec"
);
// The handle yields the scanner plan separately from compilation: `None` when the
// source has no lexer section, `Err` when valid lexical rules violate the scanner
// boundary. The product names both refusals too — `TextLanguageBuildError` carries
// `NoLexerSection` and `ScannerGeneration` — but hands out only the already-validated
// `&GlobalScannerPlan`, and it refuses a parser-only source outright rather than
// compiling the plan a host `TokenSource` would drive.
let scanner = linked
    .scanner_plan()
    .expect("has a lexer section")
    .expect("scanner builds");
let structural = StructuralPlan::new(linked.parser());
let document = StructuralDocument::parse(&structural, &scanner, "7 89").expect("parses");
assert_eq!(document.root_node().kind(), "Pair");
let text = linked
    .into_text_language()
    .expect("the handle still yields the product");
assert!(text.recognize("7 89").is_ok());

let refusal = TextLanguage::build("parser\naxiom E\nE = \"a\"\n");
assert!(matches!(
    refusal,
    Err(TextLanguageBuildError::NoLexerSection)
));
```

Keep the handle when you need what only the handle carries: the lowered `LexicalSpec`,
the scanner plan yielded separately from compilation, the emitted / declared / external
terminal linkage evidence, or a parser-only description compiled into a plan you drive
from your own `TokenSource`. The lab's corpus runner is exactly that consumer, which is
why the [number-pairs test](../pyglot-lab/tests/number_pairs_combined.rs) compiles
through the handle while the product route above is the ordinary entry.

Both blocks are executable evidence, not illustration:
[`tests/combined_description.rs`](tests/combined_description.rs) holds each fence
verbatim apart from indentation as its own `#[test]`, so the documented construction,
its named refusals and the role-qualified capture are asserted against the pinned core
by `cargo test -p quickstart`.

## What this example deliberately is not

- **Not conforming JSON.** `Value` accepts only numbers; the number rule admits
  non-negative integers; the string rule is a permissive quoted-string subset. The
  broader JSON subset used by the corpus runner lives in
  [`pyglot-lab/grammars/json.pyglot`](../pyglot-lab/grammars/json.pyglot), and the
  canonical generated JSON description belongs to
  [pyglot-languages](https://github.com/pyglot-systems/pyglot-languages).
- **Not a regex authoring demo.** Every rule in this crate is authored as a native
  lexical expression, because native expressions are the authoritative form and a rule
  with two notations has two chances to mean different things. The one regex-shaped
  thing here is a *record* of what `STRING` recognized before the migration, kept as
  migration evidence in step 5 and never compiled as authored input. What the escape
  operand shows is why the choice matters: `[^]` is genuinely "any scalar" — `^`
  complements a class over the full scalar space and an empty class is the empty
  language — so writing `[^]` where the language means `[^
]` widens the rule by one
  scalar, silently. The other deliberate choice is `WS`: `[" " \t \r \n]+` admits
  exactly the four JSON whitespace scalars, where any broader whitespace shorthand would
  also accept Unicode separators this language does not admit.
- **Not a build-time deployment demo.** Generation happens at program start here; the
  generator-free path that step 3 links is a separate, measured deployment.
