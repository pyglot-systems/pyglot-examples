# Grammar engineering: checked nonterminal rename

The grammar lab can prepare a resolved nonterminal rename as an immutable preview. The feature is deliberately narrower than a grammar refactoring engine: it does not extract productions, compare language equivalence, or write source files.

From the examples workspace root, preview `Named` → `Identifier` in a grammar/lexer pair:

```sh
cargo run --locked -p pyglot-lab -- grammar-self rename \
  crates/pyglot-lab/grammars-self-analysis/rename-source.pyglot \
  crates/pyglot-lab/grammars-self-analysis/rename-source.lex \
  Named Identifier --preview
```

The command prints the complete proposed grammar to stdout. It always previews and never edits either input file; `--preview` is an explicit marker, not an apply switch. The checked-in sample includes a multibyte comment so its unrelated bytes are covered by the integration test.

## What the rename proves

`GrammarSelfSession` constructs the existing `GrammarSymbolIndex` from the generated grammar-description and lexer-description parsers. It does not implement a second resolver. A rename is allowed only for a unique nonterminal declaration whose current references resolve to that component. Duplicate/ambiguous declarations, unresolved or ambiguous references, invalid/reserved names, no-op renames, declaration collisions, and a new name that would capture an unresolved reference are typed refusals.

The API uses `RecipeDocumentSnapshot` for exact immutable source-buffer identity and `RecipeSchemaIdentity` for the active meta-schema generation. Each occurrence becomes a `CheckedEdit` with its exact UTF-8 byte span, expected old bytes, and replacement. `EditSet` validates the complete batch before applying it to a new in-memory string. The preview is then parsed and re-resolved by the same `GrammarSymbolIndex` under the same generated meta-schema plan revisions; the result must retain one declaration and the same resolved occurrence roles. The base snapshot and active schema identity are not replaced by this preview.

The core API is available to other consumers without file access:

```rust
use std::sync::Arc;
use pyglot_lab::grammar_self::GrammarSelfSession;
use pyglot_lab::recipe::RecipeDocumentSnapshot;

fn preview(grammar: &str, lexer: &str) -> Result<String, Box<dyn std::error::Error>> {
    let mut session = GrammarSelfSession::new(
        RecipeDocumentSnapshot::new("grammar://current", 7, Arc::<str>::from(grammar)),
        RecipeDocumentSnapshot::new("lexer://current", 3, Arc::<str>::from(lexer)),
    )?;
    let proposal = session.rename_nonterminal("Named", "Identifier")?;
    Ok(proposal.preview_source().to_owned())
}
```

The re-resolution check establishes that the renamed component and its observed references remain present in the preview under the active description schemas. It does **not** establish semantic equivalence of the target language, preserve downstream parser artifact bytes, or apply the preview. Extraction experiments and witness-based grammar-diff analysis are separate later slices.
