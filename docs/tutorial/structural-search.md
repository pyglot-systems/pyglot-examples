# Structural search with `pyglot-lab`

This executable tutorial builds one idea in eleven stages: search the structure
produced by a grammar instead of trying to recover syntax from a flat character
stream. It uses existing grammars and fixtures; Pyglot does not ship a hidden
language-specific query engine for these examples.

Run commands from the examples workspace root. They use the checked-in JSON
grammar, the historical C# 1.x core experiment, and the Lua 5.4 syntax subset.

## Stage 1 — Why not just use a regular expression?

A regex can find the bytes `"name"` in a JSON document, but it does not know
whether those bytes are an object key, string value, or text inside a nested
array. It also must reimplement escaped strings, delimiters, and nesting to
relate a key to its value. Structural search starts after the selected grammar
and lexer have parsed a complete input; the query refers to named component and
terminal nodes in that parse.

This is not a general-purpose Tree-sitter query language. A query matches a
node kind and can constrain an ordered subsequence of that node's **immediate
children**. Unmentioned punctuation/children may occur between requested
children. A nested form is not an arbitrary-descendant search.

## Stage 2 — Inspect the language's node kinds

The checked-in [JSON grammar](../../crates/pyglot-lab/grammars/json.pyglot)
defines the relevant production as:

```text
Member = STRING COLON Value
```

`Member` is a component, `STRING` is a terminal, and `Value` is a component.
The paired [lexer](../../crates/pyglot-lab/grammars/json.lex) decides how the
source becomes terminals. Search kind names are checked against this grammar's
schema before any document is processed; `component:` and `terminal:` make the
category explicit.

## Stage 3 — Match and extract each member node

The first query names every JSON object-member component and captures the
matched root. `--captures-only` emits captured source text (one safe output line
per capture):

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --query '(component:Member) @member' \
  --input crates/pyglot-lab/fixtures/editor-example.json --captures-only
```

Observed output:

```text
"name": "Pyglot"
"languages": ["json", "parentheses"]
"valid": true
```

This is the original source fragment, not a decoded JSON value. Simple
single-line captures print raw. A capture with a line break or control
separator is printed as one quoted, escaped line.

## Stage 4 — Capture the immediate key terminal

Now constrain each `Member` to one of its direct `STRING` children and name
that child `key`:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --query '(component:Member (terminal:STRING) @key)' \
  --input crates/pyglot-lab/fixtures/editor-example.json --captures-only
```

Observed output:

```text
"name"
"languages"
"valid"
```

The `STRING` is captured from the parsed structure; it is not found by looking
for quote characters anywhere in the file.

## Stage 5 — Keep a key/value pair grouped with its root span

Add a second immediate child pattern after the key. The grammar's colon can
intervene because children are matched as an ordered subsequence:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --query '(component:Member (terminal:STRING) @key (component:Value) @value)' \
  --input crates/pyglot-lab/fixtures/editor-example.json
```

Observed first match:

```text
crates/pyglot-lab/fixtures/editor-example.json:4..20 Member
  @key bytes 4..10 = "name"
  @value bytes 12..20 = "Pyglot"
```

Each match has a root and an ordered capture group; captures are not flattened
into a name-to-value map. Repeated capture names, nested/overlapping matches,
and distinct embeddings stay distinct. All reported ranges are half-open UTF-8
byte spans into the exact input file. A structural node's source text is the
checked source slice of its span hull; skipped whitespace/comments between its
children can therefore appear in captured text.

## Stage 6 — Use other user-described languages

The same CLI works with the runnable [C# 1.x core grammar](../../experiments/csharp-1.x/csharp1-core.pyglot)
and the [Lua subset grammar](../../crates/pyglot-lab/grammars/lua54-subset.pyglot).
These are bounded syntax experiments, not complete implementations of either
language.

Capture a class identifier from the direct children of `ClassDeclaration`:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar experiments/csharp-1.x/csharp1-core.pyglot \
  --lexer experiments/csharp-1.x/csharp1.lex \
  --query '(component:ClassDeclaration (terminal:IDENTIFIER) @name)' \
  --input experiments/csharp-1.x/fixtures/valid-simple.cs
```

Observed output:

```text
experiments/csharp-1.x/fixtures/valid-simple.cs:33..155 ClassDeclaration
  @name bytes 39..49 = Calculator
```

Extract local-declaration names from the Lua subset's valid fixture:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/lua54-subset.pyglot \
  --lexer crates/pyglot-lab/grammars/lua54-subset.lex \
  --query '(component:LocalDecl (terminal:NAME) @name)' \
  --input crates/pyglot-lab/fixtures/lua54-valid.lua --captures-only
```

The observed extraction begins:

```text
total
hex_fraction
quotient
```

## Stage 7 — Query files, directories, and machine output

For maintained queries, use a query file. `#` starts a line comment in this
CLI-only file format; the query compiler receives the comment-stripped text.
The checked-in [query file](structural-search/member-query.scm) demonstrates full-line and inline
comments. Its [input directory](structural-search/inputs/) contains two JSON
files, one nested below the directory root:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --query-file docs/tutorial/structural-search/member-query.scm \
  --input docs/tutorial/structural-search/inputs \
  --format json
```

Observed summary: `protocol` is `1`, `mode` is `"search"`, and `match_count` is
`4`. The first file is `docs/tutorial/structural-search/inputs/basic.json`;
the next is `docs/tutorial/structural-search/inputs/nested/settings.json`.
JSON keeps the existing protocol-1 shape: each match has `source`, `root`,
`matched_nodes`, and an ordered `captures` array with node kinds, text, and
optional spans. `--captures-only` changes text presentation only; JSON remains
unchanged.

Repeated `--input` options preserve their argument order. Each directory is
recursively expanded to ordinary files in deterministic full-path order;
directory-discovered symlinks are skipped so cycles cannot escape the tree.
Matches are ordered **within each file** by root start byte, root end byte
(shorter overlapping/nested roots first), then kind; a stable tie retains the
core matcher order. This does not change the library matcher's ordering
contract. `--input -` reads standard input and must be the sole input.

Legacy query search exits `0` if at least one match exists, `1` for no matches,
and `2` for grammar, query, lexical, parse, or input errors. A bad query kind is
reported before document parsing; a rejected document has no query result. Its
JSON success shape remains protocol 1. Saved recipes use their separate protocol
and are introduced next.

## Stage 8 — Save a versioned recipe and keep embeddings grouped

A recipe is a closed JSON document containing an ID, an author-managed recipe
version, a language label, explicit per-rule `query_revision` values, severity,
evidence level, capture contracts, and a discriminated source. The
[recipe fixture](../../crates/pyglot-lab/tests/recipe-fixtures/grouped-members.recipe.json)
contains two existing Pyglot queries: one returns key/value pairs, while the
other binds two `Member` nodes under the repeated label `item`.

Run it against the
[duplicate-member input](../../crates/pyglot-lab/tests/recipe-fixtures/duplicates.json):

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --recipe crates/pyglot-lab/tests/recipe-fixtures/grouped-members.recipe.json \
  --input crates/pyglot-lab/tests/recipe-fixtures/duplicates.json \
  --format json
```

The report uses protocol 2 and reports five embeddings: two numeric members and
three ordered member pairs. Each pair embedding retains exactly two ordered
capture entries, even though both entries use the label `item`. Repeated labels
group values; they do not impose equality, and bindings are not flattened or
cross-joined across embeddings. `--captures-only` is intentionally unavailable
for recipes so it cannot hide capture-contract or transformation metadata.

`recipe.version` identifies the authored pack revision; `query_revision` is a
separate author-managed source revision for one rule. Neither is a content hash.
`document_revision.ordinal` and embedding ordinals are local to one invocation,
and reported target-tree node IDs are scoped to that parsed document. They are
not persistent IDs or cache keys. The CLI-selected grammar and lexer are the
authoritative schema; the language label is descriptive, and every query is
compiled and schema-checked against the selected grammar. The example does not
create pilot-state IDs or claim semantic equivalence.

## Stage 9 — Preview an independently guarded transformation

The [rename recipe](../../crates/pyglot-lab/tests/recipe-fixtures/rename-key.recipe.json)
replaces the exact source spelling `"name"` only when its typed capture passes a
closed `capture_text_equals` guard. The CLI validates that edit against the
source slice, reparses the one-edit preview, checks the complete batch for
conflicts, then reparses the combined preview:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --recipe crates/pyglot-lab/tests/recipe-fixtures/rename-key.recipe.json \
  --input crates/pyglot-lab/fixtures/editor-example.json \
  --format json
```

The report includes one `preview_validated` edit and a complete preview. It does
not write the input file; there is no implicit apply operation. The guard compares
raw source spelling, not decoded JSON values. Evidence stays
`syntactic_pattern_only`: successful parsing of a candidate is not a proof of
semantic equivalence. If individually valid recipes propose overlapping edits,
the entire per-document batch is rejected. Run the
[overlap fixture](../../crates/pyglot-lab/tests/recipe-fixtures/overlap.recipe.json)
to see this conflict explicitly:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --recipe crates/pyglot-lab/tests/recipe-fixtures/overlap.recipe.json \
  --input crates/pyglot-lab/fixtures/editor-example.json \
  --format json
```

The command still reports its search matches, but the batch has `status: rejected`
and no preview. Query work/result-limit exhaustion is a protocol-2 error, never
a successful empty set. Limits apply independently to each rule for each
document. Invalid recipe formats, unsupported guards, and schema/query errors
also fail explicitly rather than being downgraded to non-matches.

## Stage 10 — Experiment with bounded typed concrete patterns

`bounded_json_pattern_v1` is an intentionally small, separate pattern grammar;
it compiles its accepted forms to the same schema-checked structural query
engine. This source kind requires the recipe label `json`, but the caller still
selects the grammar/lexer explicitly; the label is not a schema fingerprint. The
[member pattern fixture](../../crates/pyglot-lab/tests/recipe-fixtures/pattern-member.recipe.json)
uses this concrete fragment:

```text
{ "${key:terminal:STRING}": ${value:component:Value} }
```

The key hole binds exactly one `STRING` terminal; the value hole binds one
`Value` component. It does not replace holes with arbitrary identifiers. The
integration test compares its capture groups with the equivalent direct
structural query. Dollar-marker text in the target document is data; only the
pattern parser reads the recipe's marker syntax. A literal key that resembles a
marker is escaped by doubling its initial dollar, as demonstrated by the
[literal-marker fixture](../../crates/pyglot-lab/tests/recipe-fixtures/pattern-literal-marker.recipe.json).

Run the typed member pattern directly:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --recipe crates/pyglot-lab/tests/recipe-fixtures/pattern-member.recipe.json \
  --input crates/pyglot-lab/tests/recipe-fixtures/duplicates.json \
  --format json
```

This produces one correlated `key`/`value` capture group per matching member.

A list hole uses the grammar's entire `Members` component and an inclusive,
finite element count, for example
`{ ${members:component:Members[2..3]} }`. Its bound is the number of direct
`Member` children. It consumes the whole grammar-owned list, so there is no
partial-list greediness choice; empty objects do not match this `min >= 1`
experiment. The maximum is eight. Nested/array pattern shapes, other list roles,
zero-length lists, multiple list holes, literal value constraints (strings,
numbers, booleans, or null), and implicit repeated-hole equality are unsupported and
rejected. Run the checked-in bounded list example:

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --recipe crates/pyglot-lab/tests/recipe-fixtures/pattern-members.recipe.json \
  --input crates/pyglot-lab/tests/recipe-fixtures/duplicates.json \
  --format json
```

The result captures one `Members` subtree because the list hole consumes that
whole field. Cardinality filtering occurs after bounded query execution, so a
query budget error remains distinct from a cardinality non-match.

## Stage 11 — Integrate the Rust API

A consumer can separate language-plan construction, structural-plan
preparation, query syntax compilation, schema preparation, document parsing,
and query execution. The API code below omits application-specific error
handling for brevity:

```rust
use pyglot::lexer::GlobalScannerPlan;
use pyglot::syntax::lexer as lexer_source;
use pyglot::parser::ParserPlan;
use pyglot::structural::{compile_query, query, StructuralDocument, StructuralPlan};

// grammar_source, lexer_source_text, query_source, and input are caller-owned strings.
let parser = ParserPlan::build(grammar_source).unwrap();
let lexer_spec = lexer_source::parse(lexer_source_text).unwrap();
let scanner = GlobalScannerPlan::build_default(&lexer_spec).unwrap();

// Prepare the grammar-specific structural schema once, outside the input loop.
let structural = StructuralPlan::new(&parser);
let query_syntax = compile_query(query_source).unwrap();
let prepared_query = structural.prepare_query(&query_syntax).unwrap();

// Bind this parse tree to its exact source snapshot, then execute the reusable query.
let document = StructuralDocument::parse(&structural, &scanner, input).unwrap();
for matched in query(document.tree(), &prepared_query).unwrap() {
    for (name, node_id) in matched.captures {
        let captured = document.node_view(node_id).unwrap();
        println!("@{name} {} {:?}", captured.kind(), captured.text());
    }
}
```

The snippet above builds the two plans from two texts the caller owns
separately. For a language authored as one section-marked description,
`TextLanguage::build` is the ordinary entry: it compiles, links and validates both
sections in one call, and `TextLanguage::build_with` is the variant that can carry the
authored role projection a role-qualified field such as `left:` resolves against, when
its `BuildOptions { authored_roles: true, .. }` asks for one. The
[quickstart's combined-source step](../../crates/quickstart/README.md#one-combined-description-one-call)
shows that route; the explicit sequence stays the path for a caller who needs the
lowered `LexicalSpec`, the scanner plan yielded separately from compilation, or a
parser-only description compiled into a plan driven from a host token source.

`StructuralPlan::compile_query` is a convenience that composes query syntax
compilation with schema preparation. Keep the plan and prepared query for all
files using the same grammar; parse each source separately. The query stores
schema-local kind identity and cannot be reused with an unrelated schema.

The CLI's `#` comment stripping and `--captures-only` formatting are
presentation conveniences; the Rust query compiler receives raw query syntax.
The core matcher returns every matching embedding in deterministic tree
traversal order, not the CLI's source-position order. Result/work budgets can
be supplied with `query_with_budgets` when a caller needs explicit limits.
