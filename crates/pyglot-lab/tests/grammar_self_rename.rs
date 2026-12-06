use std::sync::Arc;

use pyglot_lab::grammar_self::{GrammarRenameError, GrammarSelfSession};
use pyglot_lab::recipe::RecipeDocumentSnapshot;

const LEXER: &str = "ID = /[a-z]+/ -> ID\n";
const SOURCE: &str =
    "# untouched λ comment\naxiom Unit\nterminal ID\nUnit = \"x\" | Named\nNamed = ID\n";

fn session(grammar: &str) -> GrammarSelfSession {
    GrammarSelfSession::new(
        RecipeDocumentSnapshot::new("grammar://sample", 17, Arc::<str>::from(grammar)),
        RecipeDocumentSnapshot::new("lexer://sample", 4, Arc::<str>::from(LEXER)),
    )
    .expect("the source pair and built-in meta schemas are accepted")
}

fn untouched_regions(
    base: &str,
    preview: &str,
    edits: &[pyglot_lab::grammar_self::GrammarRenameEdit],
) {
    let mut base_cursor = 0;
    let mut preview_cursor = 0;
    let mut delta = 0isize;
    for edit in edits {
        let preview_start = (edit.span.start as isize + delta) as usize;
        assert_eq!(
            &base.as_bytes()[base_cursor..edit.span.start],
            &preview.as_bytes()[preview_cursor..preview_start],
            "all bytes outside checked replacements are unchanged"
        );
        base_cursor = edit.span.end;
        preview_cursor = preview_start + edit.replacement.len();
        delta += edit.replacement.len() as isize - (edit.span.end - edit.span.start) as isize;
    }
    assert_eq!(
        &base.as_bytes()[base_cursor..],
        &preview.as_bytes()[preview_cursor..],
        "the trailing untouched bytes are unchanged"
    );
}

#[test]
fn resolved_nonterminal_rename_is_checked_re_resolved_and_preview_only() {
    let grammar = RecipeDocumentSnapshot::new("grammar://sample", 17, Arc::<str>::from(SOURCE));
    let lexer = RecipeDocumentSnapshot::new("lexer://sample", 4, Arc::<str>::from(LEXER));
    let mut session = GrammarSelfSession::new(grammar.clone(), lexer).unwrap();
    let schema = session.schema_identity().clone();

    let preview = session.rename_nonterminal("Named", "Identifier").unwrap();
    assert_eq!(
        preview.preview_source(),
        "# untouched λ comment\naxiom Unit\nterminal ID\nUnit = \"x\" | Identifier\nIdentifier = ID\n"
    );
    assert_eq!(preview.edits().len(), 2);
    assert!(preview.base_snapshot().same_instance(&grammar));
    let equal_text_new_buffer =
        RecipeDocumentSnapshot::new("grammar://sample", 17, Arc::<str>::from(SOURCE));
    assert!(!preview
        .base_snapshot()
        .same_instance(&equal_text_new_buffer));
    assert!(!preview.preview_snapshot().same_instance(&grammar));
    assert!(preview.schema_identity().same_instance(&schema));
    assert!(session.schema_identity().same_instance(&schema));
    assert!(session.snapshots().0.same_instance(&grammar));
    assert_eq!(session.snapshots().0.source(), SOURCE);
    let second_preview = session.rename_nonterminal("Named", "OtherName").unwrap();
    assert!(second_preview.schema_identity().same_instance(&schema));
    assert_eq!(session.snapshots().0.source(), SOURCE);
    assert_eq!(
        session.schema_identity().grammar_revision(),
        schema.grammar_revision()
    );
    assert_eq!(
        session.schema_identity().lexer_revision(),
        schema.lexer_revision()
    );
    untouched_regions(SOURCE, preview.preview_source(), preview.edits());
}

#[test]
fn rename_rejects_noop_invalid_reserved_and_colliding_names_with_typed_codes() {
    let mut session = session(SOURCE);
    assert_eq!(
        session.rename_nonterminal("Named", "Named").unwrap_err(),
        GrammarRenameError::NoOpRename
    );
    assert_eq!(
        session
            .rename_nonterminal("Named", "not-a-name")
            .unwrap_err(),
        GrammarRenameError::InvalidNewName
    );
    assert_eq!(
        session.rename_nonterminal("Named", "terminal").unwrap_err(),
        GrammarRenameError::ReservedNewName
    );
    assert_eq!(
        session.rename_nonterminal("Named", "Unit").unwrap_err(),
        GrammarRenameError::NameCollision
    );
}

#[test]
fn rename_refuses_unresolved_and_ambiguous_source_identities() {
    let unresolved = "axiom Unit\nterminal ID\nUnit = Missing\nNamed = ID\n";
    assert_eq!(
        session(unresolved)
            .rename_nonterminal("Missing", "Found")
            .unwrap_err(),
        GrammarRenameError::UnresolvedSymbol
    );

    let ambiguous = "axiom Unit\nterminal ID\nUnit = Item\nItem = ID\nItem = ID\n";
    assert_eq!(
        session(ambiguous)
            .rename_nonterminal("Item", "RenamedItem")
            .unwrap_err(),
        GrammarRenameError::AmbiguousSymbol
    );
}

#[test]
fn rename_refuses_capture_of_an_existing_unresolved_reference_and_terminals() {
    let source = "axiom Unit\nterminal ID\nUnit = Missing\nItem = ID\n";
    assert_eq!(
        session(source)
            .rename_nonterminal("Item", "Missing")
            .unwrap_err(),
        GrammarRenameError::WouldCaptureUnresolvedReference
    );
    assert_eq!(
        session(SOURCE)
            .rename_nonterminal("ID", "NewId")
            .unwrap_err(),
        GrammarRenameError::NotANonterminal
    );
}
