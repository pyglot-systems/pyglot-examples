//! Snapshot-bound, preview-only refactors for Pyglot grammar descriptions.
//!
//! This first slice renames one resolved nonterminal. Name resolution is always
//! delegated to [`GrammarSymbolIndex`]; this module only chooses a uniquely
//! identified component, applies its resolved occurrences through the shared
//! checked-edit primitive, and proves the preview resolves to the same shape.
//! The built-in grammar/lexer meta plans remain active throughout preview
//! validation, so a proposed target-grammar rename cannot reconfigure or
//! invalidate the schema identity used to inspect descriptions.

use std::fmt;

use crate::analysis::{DefinitionCache, InspectionReport};
use crate::grammar_symbols::{
    DescriptionDocument, GrammarSymbolIndex, OccurrenceRole, Resolution, SymbolKind,
    SymbolOccurrence,
};
use crate::recipe::checked_edit::{CheckedEdit, CheckedEditError, EditSet};
use crate::recipe::{ByteSpan, RecipeDocumentSnapshot, RecipeSchemaIdentity};

#[doc(hidden)]
pub mod cli;

const GRAMMAR_META_LANGUAGE: &str = "pyglot-grammar-meta";
const LEXER_META_LANGUAGE: &str = "pyglot-lexer-meta";
const GRAMMAR_META_SOURCE: &str = include_str!("../../grammars/pyglot-grammar.pyglot");
const GRAMMAR_META_LEXER: &str = include_str!("../../grammars/pyglot-grammar.lex");
const LEXER_META_SOURCE: &str = include_str!("../../grammars/pyglot-lexer.pyglot");
const LEXER_META_LEXER: &str = include_str!("../../grammars/pyglot-lexer.lex");

/// Stable refusal categories for a grammar nonterminal rename preview.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GrammarRenameError {
    MetaSchemaUnavailable,
    GrammarSourceRejected,
    LexerSourceRejected,
    SnapshotMismatch,
    NoSuchSymbol,
    NotANonterminal,
    UnresolvedSymbol,
    AmbiguousSymbol,
    InvalidNewName,
    ReservedNewName,
    NoOpRename,
    NameCollision,
    WouldCaptureUnresolvedReference,
    CheckedEditRejected,
    ReResolutionFailed,
    SchemaIdentityChanged,
}

impl GrammarRenameError {
    pub fn code(self) -> &'static str {
        match self {
            Self::MetaSchemaUnavailable => "meta_schema_unavailable",
            Self::GrammarSourceRejected => "grammar_source_rejected",
            Self::LexerSourceRejected => "lexer_source_rejected",
            Self::SnapshotMismatch => "snapshot_mismatch",
            Self::NoSuchSymbol => "no_such_symbol",
            Self::NotANonterminal => "not_a_nonterminal",
            Self::UnresolvedSymbol => "unresolved_symbol",
            Self::AmbiguousSymbol => "ambiguous_symbol",
            Self::InvalidNewName => "invalid_new_name",
            Self::ReservedNewName => "reserved_new_name",
            Self::NoOpRename => "no_op_rename",
            Self::NameCollision => "name_collision",
            Self::WouldCaptureUnresolvedReference => "would_capture_unresolved_reference",
            Self::CheckedEditRejected => "checked_edit_rejected",
            Self::ReResolutionFailed => "re_resolution_failed",
            Self::SchemaIdentityChanged => "schema_identity_changed",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::MetaSchemaUnavailable => {
                "the built-in grammar-description schemas are unavailable"
            }
            Self::GrammarSourceRejected => "the grammar description is not fully accepted",
            Self::LexerSourceRejected => "the lexer description is not fully accepted",
            Self::SnapshotMismatch => {
                "the symbol index does not match the retained source snapshots"
            }
            Self::NoSuchSymbol => "no grammar nonterminal with that name exists",
            Self::NotANonterminal => "the selected declaration is not a grammar nonterminal",
            Self::UnresolvedSymbol => "the selected name has unresolved references",
            Self::AmbiguousSymbol => "the selected name is ambiguous in the current symbol index",
            Self::InvalidNewName => "the new name is not a valid grammar identifier",
            Self::ReservedNewName => "the new name is reserved by the grammar-description syntax",
            Self::NoOpRename => "the old and new names are identical",
            Self::NameCollision => "the new name is already declared in the grammar/lexer pair",
            Self::WouldCaptureUnresolvedReference => {
                "the new name would capture an existing unresolved reference"
            }
            Self::CheckedEditRejected => {
                "the checked edit batch rejected the proposed source spans"
            }
            Self::ReResolutionFailed => {
                "the preview did not preserve a unique resolved nonterminal"
            }
            Self::SchemaIdentityChanged => {
                "preview validation did not use the active meta-schema identity"
            }
        }
    }
}

impl fmt::Display for GrammarRenameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for GrammarRenameError {}

/// A unique source replacement in a grammar-rename preview.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GrammarRenameEdit {
    /// Half-open UTF-8 byte range in the base grammar snapshot.
    pub span: ByteSpan,
    /// Replacement spelling for this resolved occurrence.
    pub replacement: String,
}

/// An immutable preview produced from one exact grammar snapshot.
#[derive(Clone, Debug)]
pub struct GrammarRenamePreview {
    base_snapshot: RecipeDocumentSnapshot,
    preview_snapshot: RecipeDocumentSnapshot,
    schema_identity: RecipeSchemaIdentity,
    old_name: String,
    new_name: String,
    edits: Vec<GrammarRenameEdit>,
}

impl GrammarRenamePreview {
    /// The exact caller-owned grammar buffer whose spans were checked.
    pub fn base_snapshot(&self) -> &RecipeDocumentSnapshot {
        &self.base_snapshot
    }

    /// The proposed immutable text. The base buffer is never modified or written.
    pub fn preview_source(&self) -> &str {
        self.preview_snapshot.source()
    }

    /// A separate snapshot for validating the proposed source; it is not the base identity.
    pub fn preview_snapshot(&self) -> &RecipeDocumentSnapshot {
        &self.preview_snapshot
    }

    /// The same active meta-schema generation token used to resolve the base source.
    pub fn schema_identity(&self) -> &RecipeSchemaIdentity {
        &self.schema_identity
    }

    pub fn old_name(&self) -> &str {
        &self.old_name
    }

    pub fn new_name(&self) -> &str {
        &self.new_name
    }

    /// Unique checked replacements, in ascending source order.
    pub fn edits(&self) -> &[GrammarRenameEdit] {
        &self.edits
    }
}

/// Analysis and preview session for one grammar/lexer source pair.
///
/// The session owns immutable document snapshots and a fixed pair of generated
/// meta-language plans. It never configures the target language with the preview;
/// instead it re-inspects the preview using those unchanged plans. `rename_nonterminal`
/// is pure with respect to both source files and the active schema identity.
pub struct GrammarSelfSession {
    meta_cache: DefinitionCache,
    grammar_snapshot: RecipeDocumentSnapshot,
    lexer_snapshot: RecipeDocumentSnapshot,
    schema_identity: RecipeSchemaIdentity,
    index: GrammarSymbolIndex,
}

impl GrammarSelfSession {
    /// Build a source-backed symbol index for accepted grammar and lexer snapshots.
    pub fn new(
        grammar_snapshot: RecipeDocumentSnapshot,
        lexer_snapshot: RecipeDocumentSnapshot,
    ) -> Result<Self, GrammarRenameError> {
        let mut meta_cache = DefinitionCache::default();
        let grammar_meta = meta_cache.configure(
            GRAMMAR_META_LANGUAGE,
            GRAMMAR_META_SOURCE,
            GRAMMAR_META_LEXER,
        );
        let lexer_meta =
            meta_cache.configure(LEXER_META_LANGUAGE, LEXER_META_SOURCE, LEXER_META_LEXER);
        let grammar_revision = grammar_meta
            .plan_revision
            .filter(|_| grammar_meta.ready)
            .ok_or(GrammarRenameError::MetaSchemaUnavailable)?;
        let lexer_revision = lexer_meta
            .plan_revision
            .filter(|_| lexer_meta.ready)
            .ok_or(GrammarRenameError::MetaSchemaUnavailable)?;
        let schema_identity = RecipeSchemaIdentity::new(
            GRAMMAR_META_LANGUAGE,
            grammar_revision,
            LEXER_META_LANGUAGE,
            lexer_revision,
        );
        let index = inspect_pair(
            &mut meta_cache,
            &schema_identity,
            grammar_snapshot.source(),
            lexer_snapshot.source(),
        )?;
        if !index.matches_snapshot(grammar_snapshot.source(), lexer_snapshot.source()) {
            return Err(GrammarRenameError::SnapshotMismatch);
        }
        Ok(Self {
            meta_cache,
            grammar_snapshot,
            lexer_snapshot,
            schema_identity,
            index,
        })
    }

    /// Current exact source and schema identities; cloning either preserves its token.
    pub fn snapshots(&self) -> (&RecipeDocumentSnapshot, &RecipeDocumentSnapshot) {
        (&self.grammar_snapshot, &self.lexer_snapshot)
    }

    pub fn schema_identity(&self) -> &RecipeSchemaIdentity {
        &self.schema_identity
    }

    /// The integrated source-backed index used to resolve grammar names.
    pub fn symbol_index(&self) -> &GrammarSymbolIndex {
        &self.index
    }

    /// Preview a rename selected by the unique current nonterminal spelling.
    ///
    /// The name selects only within this snapshot; it is not a persistent symbol
    /// identity. Duplicate declarations, ambiguous references, unresolved references,
    /// invalid/reserved names, and name capture are refused before edits are applied.
    /// The edit set is bound to the exact `RecipeDocumentSnapshot` Arc and produces a
    /// new string only. The preview is then parsed and re-resolved by the same
    /// `GrammarSymbolIndex` under the unchanged active meta-schema plans.
    pub fn rename_nonterminal(
        &mut self,
        old_name: &str,
        new_name: &str,
    ) -> Result<GrammarRenamePreview, GrammarRenameError> {
        if !self
            .index
            .matches_snapshot(self.grammar_snapshot.source(), self.lexer_snapshot.source())
        {
            return Err(GrammarRenameError::SnapshotMismatch);
        }
        if old_name == new_name {
            return Err(GrammarRenameError::NoOpRename);
        }
        if !valid_identifier(new_name) {
            return Err(GrammarRenameError::InvalidNewName);
        }
        if matches!(new_name, "axiom" | "terminal" | "skip") {
            return Err(GrammarRenameError::ReservedNewName);
        }

        let declaration_indices = self
            .index
            .occurrences
            .iter()
            .enumerate()
            .filter(|(_, occurrence)| {
                occurrence.document == DescriptionDocument::Grammar
                    && occurrence.role == OccurrenceRole::Declaration
                    && occurrence.name == old_name
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        let component_declarations = declaration_indices
            .iter()
            .filter(|index| self.index.occurrences[**index].kind == SymbolKind::Component)
            .copied()
            .collect::<Vec<_>>();
        if component_declarations.len() > 1 {
            return Err(GrammarRenameError::AmbiguousSymbol);
        }
        let Some(declaration_index) = component_declarations.first().copied() else {
            if declaration_indices.is_empty() {
                return Err(classify_missing_name(&self.index, old_name));
            }
            return Err(GrammarRenameError::NotANonterminal);
        };
        let declaration = &self.index.occurrences[declaration_index];
        if declaration.resolution == Resolution::Ambiguous {
            return Err(GrammarRenameError::AmbiguousSymbol);
        }
        if declaration.resolution != Resolution::Declaration {
            return Err(GrammarRenameError::UnresolvedSymbol);
        }
        let symbol = declaration
            .symbol
            .ok_or(GrammarRenameError::AmbiguousSymbol)?;

        // A shared spelling across namespaces can make a syntactically valid reference
        // ambiguous even though a component declaration itself is unique. Do not select
        // or rewrite just one interpretation.
        if self.index.occurrences.iter().any(|occurrence| {
            occurrence.role == OccurrenceRole::Declaration
                && occurrence.name == old_name
                && occurrence.symbol != Some(symbol)
        }) {
            return Err(GrammarRenameError::AmbiguousSymbol);
        }
        for occurrence in self.index.occurrences.iter().filter(|occurrence| {
            occurrence.name == old_name && occurrence.role != OccurrenceRole::Declaration
        }) {
            match occurrence.resolution {
                Resolution::Ambiguous => return Err(GrammarRenameError::AmbiguousSymbol),
                Resolution::Undefined => return Err(GrammarRenameError::UnresolvedSymbol),
                Resolution::Recovered => return Err(GrammarRenameError::GrammarSourceRejected),
                Resolution::Resolved if occurrence.symbol != Some(symbol) => {
                    return Err(GrammarRenameError::AmbiguousSymbol)
                }
                Resolution::Resolved | Resolution::Declaration => {}
            }
        }

        if self.index.occurrences.iter().any(|occurrence| {
            occurrence.role == OccurrenceRole::Declaration && occurrence.name == new_name
        }) {
            return Err(GrammarRenameError::NameCollision);
        }
        for occurrence in self.index.occurrences.iter().filter(|occurrence| {
            occurrence.name == new_name && occurrence.role != OccurrenceRole::Declaration
        }) {
            match occurrence.resolution {
                Resolution::Undefined => {
                    return Err(GrammarRenameError::WouldCaptureUnresolvedReference)
                }
                Resolution::Ambiguous => return Err(GrammarRenameError::NameCollision),
                Resolution::Recovered => return Err(GrammarRenameError::GrammarSourceRejected),
                Resolution::Resolved | Resolution::Declaration => {}
            }
        }

        let related = self
            .index
            .related_occurrences(symbol)
            .cloned()
            .collect::<Vec<_>>();
        if related.is_empty()
            || related.iter().any(|occurrence| {
                occurrence.document != DescriptionDocument::Grammar
                    || occurrence.kind != SymbolKind::Component
                    || !matches!(
                        occurrence.resolution,
                        Resolution::Resolved | Resolution::Declaration
                    )
                    || occurrence.symbol != Some(symbol)
                    || self
                        .grammar_snapshot
                        .source()
                        .get(occurrence.span.start..occurrence.span.end)
                        != Some(old_name)
            })
        {
            return Err(GrammarRenameError::UnresolvedSymbol);
        }
        let original_roles = role_counts(&related);
        let checked_snapshot = self.grammar_snapshot.checked_snapshot();
        let proposals = related
            .iter()
            .map(|occurrence| {
                CheckedEdit::new(
                    checked_snapshot.clone(),
                    occurrence.span.start..occurrence.span.end,
                    old_name.as_bytes().to_vec(),
                    new_name.to_owned(),
                )
            })
            .collect::<Vec<_>>();
        let edit_set = EditSet::validate(&checked_snapshot, &proposals).map_err(map_edit_error)?;
        let preview_source = edit_set.apply();
        let preview_snapshot = RecipeDocumentSnapshot::new(
            self.grammar_snapshot.name().to_owned(),
            self.grammar_snapshot.revision(),
            preview_source,
        );
        let preview_index = inspect_pair(
            &mut self.meta_cache,
            &self.schema_identity,
            preview_snapshot.source(),
            self.lexer_snapshot.source(),
        )?;
        verify_preview(
            &preview_index,
            preview_snapshot.source(),
            new_name,
            related.len(),
            original_roles,
        )?;
        let grammar_status = self
            .meta_cache
            .status(GRAMMAR_META_LANGUAGE)
            .ok_or(GrammarRenameError::MetaSchemaUnavailable)?;
        let lexer_status = self
            .meta_cache
            .status(LEXER_META_LANGUAGE)
            .ok_or(GrammarRenameError::MetaSchemaUnavailable)?;
        if grammar_status.plan_revision != Some(self.schema_identity.grammar_revision())
            || lexer_status.plan_revision != Some(self.schema_identity.lexer_revision())
        {
            return Err(GrammarRenameError::SchemaIdentityChanged);
        }

        let edits = edit_set
            .edits()
            .iter()
            .map(|edit| GrammarRenameEdit {
                span: ByteSpan {
                    start: edit.range().start,
                    end: edit.range().end,
                },
                replacement: edit.replacement().to_owned(),
            })
            .collect();
        Ok(GrammarRenamePreview {
            base_snapshot: self.grammar_snapshot.clone(),
            preview_snapshot,
            schema_identity: self.schema_identity.clone(),
            old_name: old_name.to_owned(),
            new_name: new_name.to_owned(),
            edits,
        })
    }
}

fn inspect_pair(
    cache: &mut DefinitionCache,
    schema_identity: &RecipeSchemaIdentity,
    grammar_source: &str,
    lexer_source: &str,
) -> Result<GrammarSymbolIndex, GrammarRenameError> {
    let grammar_report = cache.inspect_description(GRAMMAR_META_LANGUAGE, grammar_source);
    let lexer_report = cache.inspect_description(LEXER_META_LANGUAGE, lexer_source);
    require_same_meta_schema(schema_identity, &grammar_report, &lexer_report)?;
    if !grammar_report.accepted {
        return Err(GrammarRenameError::GrammarSourceRejected);
    }
    if !lexer_report.accepted {
        return Err(GrammarRenameError::LexerSourceRejected);
    }
    let index =
        GrammarSymbolIndex::build(grammar_source, &grammar_report, lexer_source, &lexer_report);
    if !index.grammar_complete || !index.lexer_complete {
        return Err(GrammarRenameError::SnapshotMismatch);
    }
    Ok(index)
}

fn require_same_meta_schema(
    identity: &RecipeSchemaIdentity,
    grammar: &InspectionReport,
    lexer: &InspectionReport,
) -> Result<(), GrammarRenameError> {
    if grammar.language != identity.grammar_name()
        || grammar.plan_revision != Some(identity.grammar_revision())
        || lexer.language != identity.lexer_name()
        || lexer.plan_revision != Some(identity.lexer_revision())
    {
        return Err(GrammarRenameError::SchemaIdentityChanged);
    }
    Ok(())
}

fn verify_preview(
    index: &GrammarSymbolIndex,
    preview_source: &str,
    new_name: &str,
    expected_occurrence_count: usize,
    expected_roles: [usize; 4],
) -> Result<(), GrammarRenameError> {
    if !index.grammar_complete || !index.lexer_complete {
        return Err(GrammarRenameError::ReResolutionFailed);
    }
    let declarations = index
        .occurrences
        .iter()
        .filter(|occurrence| {
            occurrence.document == DescriptionDocument::Grammar
                && occurrence.role == OccurrenceRole::Declaration
                && occurrence.kind == SymbolKind::Component
                && occurrence.name == new_name
                && occurrence.resolution == Resolution::Declaration
        })
        .collect::<Vec<_>>();
    if declarations.len() != 1 {
        return Err(GrammarRenameError::ReResolutionFailed);
    }
    let symbol = declarations[0]
        .symbol
        .ok_or(GrammarRenameError::ReResolutionFailed)?;
    let related = index
        .related_occurrences(symbol)
        .cloned()
        .collect::<Vec<_>>();
    if related.len() != expected_occurrence_count
        || role_counts(&related) != expected_roles
        || related.iter().any(|occurrence| {
            occurrence.document != DescriptionDocument::Grammar
                || occurrence.kind != SymbolKind::Component
                || !matches!(
                    occurrence.resolution,
                    Resolution::Resolved | Resolution::Declaration
                )
                || preview_source.get(occurrence.span.start..occurrence.span.end) != Some(new_name)
        })
    {
        return Err(GrammarRenameError::ReResolutionFailed);
    }
    Ok(())
}

fn role_counts(occurrences: &[SymbolOccurrence]) -> [usize; 4] {
    let mut counts = [0; 4];
    for occurrence in occurrences {
        let index = match occurrence.role {
            OccurrenceRole::Declaration => 0,
            OccurrenceRole::Reference => 1,
            OccurrenceRole::AxiomReference => 2,
            OccurrenceRole::EmittedTerminal => 3,
        };
        counts[index] += 1;
    }
    counts
}

fn classify_missing_name(index: &GrammarSymbolIndex, name: &str) -> GrammarRenameError {
    match index
        .occurrences
        .iter()
        .find(|occurrence| occurrence.name == name)
    {
        Some(SymbolOccurrence {
            resolution: Resolution::Ambiguous,
            ..
        }) => GrammarRenameError::AmbiguousSymbol,
        Some(SymbolOccurrence {
            resolution: Resolution::Undefined,
            ..
        }) => GrammarRenameError::UnresolvedSymbol,
        Some(SymbolOccurrence {
            kind: SymbolKind::Terminal | SymbolKind::LexerRule,
            ..
        }) => GrammarRenameError::NotANonterminal,
        Some(SymbolOccurrence {
            resolution: Resolution::Recovered,
            ..
        }) => GrammarRenameError::GrammarSourceRejected,
        _ => GrammarRenameError::NoSuchSymbol,
    }
}

fn valid_identifier(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn map_edit_error(error: CheckedEditError) -> GrammarRenameError {
    match error {
        CheckedEditError::SnapshotMismatch => GrammarRenameError::SnapshotMismatch,
        CheckedEditError::ReversedRange
        | CheckedEditError::OutOfSnapshot
        | CheckedEditError::NotCharBoundary
        | CheckedEditError::ExpectedLengthMismatch
        | CheckedEditError::StaleExpectedSlice
        | CheckedEditError::OverlappingEdits
        | CheckedEditError::SamePointInsertionCollision
        | CheckedEditError::InsertionBoundaryCollision => GrammarRenameError::CheckedEditRejected,
    }
}
