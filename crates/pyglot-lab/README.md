# Pyglot grammar lab

A reusable consumer CLI for experimenting with the current authored grammar and lexer sources. It requires no example-specific Rust for each language. Grammar and lexer files are passed explicitly, and target input is either one named file or stdin selected with `--input -`.

From the examples workspace root:

```sh
cargo run --locked -p pyglot-lab -- check crates/pyglot-lab/grammars/parentheses.pyglot
cargo run --locked -p pyglot-lab -- scan crates/pyglot-lab/grammars/parentheses.lex --input crates/pyglot-lab/fixtures/parentheses-valid.txt
cargo run --locked -p pyglot-lab -- parse crates/pyglot-lab/grammars/parentheses.pyglot --lexer crates/pyglot-lab/grammars/parentheses.lex --input - <<'EOF'
(()())
EOF
cargo run --locked -p pyglot-lab -- parse crates/pyglot-lab/grammars/json.pyglot --lexer crates/pyglot-lab/grammars/json.lex --input - --format json <<'EOF'
{"values":[true,null,"λ"]}
EOF
```

The `scan` text output reports terminal names, scanner rule identities, escaped lexemes, and half-open UTF-8 byte spans. `parse` reports terminal observations and component reductions only on complete acceptance; malformed input returns a nonzero process status and a diagnostic. `--format json` is available for all three commands and emits protocol-versioned, machine-readable success and failure records; it includes parse events, conflict details, and optional source spans. The protocol is a reusable experimental consumer surface, not a guarantee of long-term compatibility.

The checked-in JSON grammar and lexer are authored descriptions for the generated scanner and generated ELR(1) parser, not a call to Pyglot's separate handwritten JSON parser. The process-level test corpus differentially compares their acceptance with `pyglot::json::parse`, retained as an independent reference. The editor prototype reuses this generic lab process and structured output; it performs whole-buffer syntax checks, not JSON value construction or incremental parsing.

Try the cases in `fixtures/`: the nested balanced-parentheses sample is valid; the incomplete sample reaches EOF before a closing group; and the invalid sample contains an unrecognized multibyte scalar. `tests/cli.rs` checks process status and standard streams, including structured-output behavior and the generated JSON differential corpus.

## Structural search

`search` reuses one compiled parser, scanner, structural plan and schema-prepared query across all inputs. It accepts repeated `--input FILE_OR_DIR` arguments; directories recurse through ordinary files in deterministic full-path order, while explicit argument order is retained. Symlink entries discovered inside a directory are skipped to avoid cycles; a symlink explicitly supplied as a file is read through the normal file path. No extension filter is applied, so every expanded file must parse under the one selected grammar and lexer.

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --query '(component:Member (terminal:STRING) @key (component:Value) @value)' \
  --input crates/pyglot-lab/fixtures/editor-example.json
```

Nested query forms constrain an ordered subsequence of immediate children of each node; omitted punctuation may intervene, but a nested form does not mean “any descendant.” Component and terminal prefixes are explicit schema checks. Matches retain root, matched-node sequence, ordered capture groups, and each node's checked UTF-8 byte span/source text. The CLI orders results per file by root start byte, then end byte (shorter overlapping/nested roots first), then kind; stable ties retain the core matcher's deterministic order. This is CLI presentation only—the core query API continues to return its documented tree traversal order.

Use `--query-file FILE` to maintain a query separately; `#` starts a line comment in query files. `--captures-only` emits only captured source fragments, one per output line, for piping. Safe single-line text is raw; captures containing line breaks or control separators use a quoted escaped representation so one capture cannot inject output lines. Text output includes spans and grouped names. `--format json` keeps the existing protocol-1 schema regardless of text presentation flags. Search exits 0 when matches exist, 1 when there are no matches, and 2 for grammar, query, lexical, parse, or input errors. `--input -` reads stdin and must be the sole input. Empty directories produce the ordinary no-match result. See the [eleven-stage search tutorial](../../docs/tutorial/structural-search.md) for executable JSON, C# 1.x, Lua, query-file, multi-input, and Rust examples.

## Saved structural-search recipes

`search --recipe FILE` executes a versioned JSON recipe under protocol 2; legacy `--query` and `--query-file` remain protocol 1. Recipe/rule IDs and author-managed recipe/query revisions are distinct from document-revision and embedding ordinals, which are invocation-local; target-tree node IDs are scoped to one parsed document and are not persistent cache keys. The explicit CLI grammar and lexer remain authoritative, and schema mismatches or unknown source-kind discriminators are errors rather than empty matches. Checked-edit snapshot identity is `Arc::ptr_eq` on the immutable source buffer; diagnostic ordinals/addresses and hashes never establish identity.

A guard rejection means a uniquely bound capture failed its closed predicate. A guard-unavailable result means required binding/contract or guard evidence is missing; it is distinct from a no-match result, where there is no embedding to guard. Each proposed edit is reparsed independently, then the combined per-document batch is checked atomically; conflicts reject the whole batch. Previews never write input files and establish syntax only, not semantic equivalence.

The shared `CheckedEdit` primitive now has two consumers: recipe previews and `grammar_self`'s resolved-nonterminal rename. It owns snapshot-bound byte safety; each consumer owns its semantic refusals such as unresolved/ambiguous symbols, target-name collisions, and re-resolution proof.

## Grammar self-analysis

`grammar-self rename GRAMMAR.pyglot LEXER.lex OLD_NAME NEW_NAME [--preview]` prints a checked, re-resolved preview and never writes input files. It uses the existing generated description-language symbol index; ambiguous, unresolved, invalid, reserved, no-op, or colliding renames are typed refusals. See the [grammar-engineering tutorial](../../docs/tutorial/grammar-engineering/README.md) for the API, invariants, runnable command, and limitations.

Expected old bytes must exactly cover the half-open UTF-8 byte range. Exact duplicate edits coalesce by snapshot, range, expected bytes, and replacement (never by provenance), while origins remain reportable. Other overlaps reject atomically. Distinct insertions at one coordinate and insertions touching a replacement range conflict; no ordering is applied while that conflict policy is active. If explicit insertion ordering is opted into later, its total order is `(range.start, edit-sequence ordinal)`. An empty edit batch is a neutral preview of the unchanged source; consumers decide whether zero proposals are semantically acceptable.

The `bounded_json_pattern_v1` experiment supports a typed JSON member (`STRING` key hole or string-key literal, with a `Value` hole) and a whole `Members` list hole with explicit finite cardinality `1..=8`. Other scalar hole types, nested/array shapes, zero/unbounded/partial/multiple list holes, literal value constraints, and implicit repeated-hole equality are rejected. Repeated labels group capture occurrences but do not compare their values. See the tutorial for fixtures and exact syntax.

### In-memory Rust API

`pyglot_lab::recipe` is the typed facade shared by the CLI and editor consumers. `RecipeSet::load(path)` loads one explicitly selected pack; `RecipeSet::parse_json(bytes)` parses an explicit source. `RecipeSet::metadata()` exposes recipe/rule identities and preserves each rule's exact `StructuralQueryV1.query` or `BoundedJsonPatternV1.pattern` text. There is no fixture/catalog discovery.

```rust,no_run
use pyglot_lab::recipe::{
    RecipeDocumentSnapshot, RecipeRunInput, RecipeRunOptions, RecipeRunOutcome,
    RecipeSchemaIdentity, RecipeSet,
};

fn inspect(
    pack_bytes: &[u8],
    grammar: &str,
    lexer: &str,
    source: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let recipes = RecipeSet::parse_json(pack_bytes)?;
    let snapshot = RecipeDocumentSnapshot::new("buffer://current", 42, source);
    let schema = RecipeSchemaIdentity::new("grammar", 7, "lexer", 3);
    let outcome = recipes.run(RecipeRunInput {
        grammar_source: Some(grammar),
        lexer_source: Some(lexer),
        snapshot: &snapshot,
        schema_identity: schema,
        options: RecipeRunOptions::default(),
    })?;
    if let RecipeRunOutcome::Complete(run) = outcome {
        for rule in run.rules {
            for matched in rule.matches {
                for capture in matched.captures {
                    if let Some(span) = capture.node.span {
                        println!("{}: {}..{}", capture.name, span.start, span.end);
                    }
                }
            }
        }
        // `run.page` reports returned/total/omitted matches. Typed guard,
        // capture-contract, transformation and batch enums are independent of text.
    }
    Ok(())
}
```

`RecipeRunError` separates malformed/unsupported packs, grammar/lexer/parse failures, query compile/schema failures, and budget/limit failures; spans are retained when the underlying parser supplies them. A missing grammar or lexer is `RecipeRunOutcome::Withheld`, not a malformed-recipe error. `RecipeRunOptions` clamps declared result/work limits to caller and hard caps; paging occurs after bounded evaluation, so totals stay exact for completed runs. `RecipeSet::prepare` reuses parser/scanner plans for multiple document snapshots; each run resolves query objects against the exact structural-plan schema they will evaluate against. Snapshots retain caller-owned names/revisions but use exact `Arc::ptr_eq` source-buffer identity, while `RecipeSchemaIdentity` is a separate opaque caller-owned generation token. The CLI continues to use the facade's protocol-2 compatibility projection; `protocol_two_document_projection_matches_the_public_facade_byte_for_byte` guards serialized per-document parity as the zero-behavior-change proof.

## Reproducible corpus runner



A corpus is a JSON manifest that names exactly one description entry, plus ordered cases. The entry is either a split pair — `grammar` and `lexer` paths relative to the manifest — or one combined `language` path: a single section-marked `.pyglot` source with a `lexer` section and a `parser` section, compiled through Pyglot's combined source front end into the same scanner plan and parser plan the split pair produces. One plan-compilation route per entry, one case-evaluation loop for both: the split entry remains the loading path for descriptions that have not migrated to combined authoring, and mixed or empty entries are refused as `corpus_format` errors rather than silently prioritised. A combined description without a `lexer` section is a host-token unit, not a corpus executable: corpus cases are scanned from raw input. Every referenced file must remain inside the manifest directory: absolute paths, `..` traversal, and symlinks resolving outside are rejected before referenced files are read. Each case has a nonempty unique name and an input path relative to the manifest; accepted cases cannot include failure expectations, while rejected cases require a supported `failure_kind` (`unexpected_token`, `early_eof`, `lexical_failure`, `parse_conflict`, or `internal`). The optional `span` is a half-open UTF-8 byte range; endpoints must be ordered, in range, and on UTF-8 boundaries. Extra observed tree/structure assertions are intentionally not offered: the public source parse observer reports terminal/reduction events, not a constructed syntax tree.

```sh
cargo run --locked -p pyglot-lab -- corpus crates/pyglot-lab/parentheses-corpus.json
cargo run --locked -p pyglot-lab -- corpus crates/pyglot-lab/parentheses-corpus.json --format json
cargo run --locked -p pyglot-lab -- corpus crates/pyglot-lab/parentheses-combined-corpus.json --evidence tokens --format json
cargo run --locked -p pyglot-lab -- corpus crates/pyglot-lab/number-pairs-corpus.json
cargo run --locked -p pyglot-lab -- corpus crates/pyglot-lab/mini-script-corpus.json
```

The command generates parser and scanner plans once per manifest, then evaluates each case independently. Text output gives an aggregate and per-case result; process status is success only if all expectations match. JSON output uses protocol version 1 and includes ordered case outcomes and actual failure kind/span where available. This format is experimental, like the single-input JSON protocol.

`--evidence tokens` adds a `scanner` record to every JSON case row: the complete token observation sequence of the case input through the description's validated scanner plan — each token's emitted terminal identity, the authored lexical rule that produced it, its exact byte span and lexeme — followed by the scanner's own stop record (`end_of_input` with the committed offset, or `lexical_failure` with its span). Skipped trivia is evidenced by the spans: the gap between one token's end and the next token's start is exactly the consumed skip run; trivia trailing the last token is not separately visible, because the stop record reports the committed end-of-input cursor. The reported winner rule is the complete arbitration outcome of that position — plan validation refuses any observable lexical competition the authored dominance block does not resolve — while rule-set language equivalence beyond what any scan can observe remains the question core's lexical equivalence oracle answers. This evidence lets one consumer compare two descriptions of one language (a split pair against a combined candidate, or two candidate spellings) token identity by token identity, not only on accept/reject verdicts.

Evidence carries *authored* identities, so a migration that renames them — for example re-authoring `LPAREN = "(" -> LPAREN` as the bare literal `"("`, which emits the terminal `"("` — compares equal only under an explicitly declared old-to-new identity mapping (`LPAREN → "("`, `RPAREN → ")"`, everything else identity) supplied by the comparing tool. The runner never infers such a mapping: the manifest plus the declared mapping is the adoption contract between an authored description and the collection evidence that consumes it. `combined_description_matches_the_split_pair_evidence_and_verdicts` pins the identity-preserving case, byte-equal across both entries with evidence enabled.

`grammars/number-pairs-combined.pyglot` with `number-pairs-corpus.json` is the end-to-end example of one combined description used as a language, not only as corpus input: a `NUMBER`/`WS` lexer section plus a parser axiom whose rule authors its children with roles (`Pair = @left NUMBER @right NUMBER`). The corpus accepts `12 34` and `56 78` and refuses `12` with a located `early_eof` at the committed end-of-input byte. `tests/number_pairs_combined.rs` additionally drives the same description through the structural query API with all preparation built exactly once — `compile_with` opting in to authored roles, scanner plan, structural plan, schema-prepared queries — capturing `12` from `12 34` through the role-qualified query `(Pair left: (NUMBER) @first)`, then reusing that same prepared state to capture `7` from `7 89`: that is the reuse property, and the test pins schema-allocation identity across the two documents so no input can silently regenerate the grammar-side preparation. Each captured pair is then folded arithmetically (`12 + 34 = 46`, `7 + 89 = 96`). Role capture is opt-in: `source_environment::compile` — the corpus runner's recognition-only route — compiles this same file, but its plan carries no authored role projection, so the identical role-qualified query refuses preparation there; the test pins both sides of that contract. The ordinary entry for a description of this shape is the one-call `TextLanguage::build_with(source, BuildOptions { authored_roles: true, .. })` shown in the [quickstart](../quickstart/README.md#one-combined-description-one-call); this example keeps the intermediate `compile_with` handle deliberately, because the handle is what yields `scanner_plan()` as a value of its own — `Option<Result<..>>`, where the product hands out only the plan its build already validated.

`grammars/mini-script-combined.pyglot` with `mini-script-corpus.json` is the same route for a description that authors no named terminal vocabulary at all. `group Reserved "let" "return"` and a TAB-blocked `group Punctuation` emit the terminals `let`, `return`, `=` and `;` from their own spellings; `Reserved > NAME` arbitrates the keyword boundary; `fragment DIGIT`/`fragment HEX` feed `NUMBER = DIGIT+` and `COLOR = "#" HEX{6}`; and `WS = [" " \t \r \n]+ -> skip` is the only trivia rule. The parser section's quoted literals link to exactly those emitted identities, and its occurrences carry `@name`, `@value` and `@result`. The description is reached through the one-call product — `TextLanguage::build`, or `TextLanguage::build_with(source, BuildOptions { authored_roles: true, .. })` where role capture is wanted — and `tests/mini_script_combined.rs` pins what an author has to be able to rely on rather than only that it compiles: the emitted identity, lexeme and span of every token of `let x = 42;`; that `letx` is still one `NAME` while `let let = 1;` refuses the literal terminal in the name slot at bytes 4–7 with the expectation `NAME`; that `#a1b2c` produces no token at `#` at all while `#a1b2c3d` splits into `COLOR` plus `NAME` and is refused where `;` belongs; the expectation sets of the ordinary refusals (`["COLOR", "NUMBER"]`, `[";"]`); that skipped layout contributes no token and each gap between consecutive spans is exactly the consumed skip run; and the role-qualified captures that tell the bound name from the returned name, where the positional `(Statement (NAME) @any)` field cannot. The corpus manifest drives the same single file through the command-line route with no `--lexer` argument.
