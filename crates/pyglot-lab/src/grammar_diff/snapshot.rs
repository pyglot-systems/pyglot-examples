//! Versioned report envelope for `grammar-diff`.
//!
//! The envelope is machine-readable and versioned so a consumer can pin it. It
//! carries closed categories only: every enum below serializes to a fixed snake_case
//! code and no variant contains caller- or core-produced text, so a code can be
//! matched by a script without parsing prose. Descriptive evidence lives beside the
//! codes, never inside them.

// The envelope types below are consumed by the report builder in follow-up.
#![allow(dead_code)]

use pyglot::lex::GlobalScannerPlan;
use pyglot::parser::ParserPlan;
use pyglot_lab::analysis::{ByteSpan, DefinitionCache};
use serde::Serialize;
use serde_json::Value;

/// Protocol version of the `grammar-diff` report envelope.
pub const PROTOCOL: u32 = 1;

/// Why two definitions were treated as the same definition.
///
/// Identity is authored, not inferred: it comes from a shared authored rule name or
/// from an explicit `--map OLD=NEW`, and never from spelling similarity, declaration
/// order, or any snapshot-local numeric identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentitySource {
    /// Both sides declare the same authored rule name.
    SharedName,
    /// The pairing holds only because the user asserted `--map OLD=NEW`.
    ExplicitMap,
}

/// Closed behavioural outcome of one witness probe, in witness-precedence order.
///
/// Precedence: an unprobeable side wins over everything (`Inconclusive`); then a
/// token-stream difference (`LexicalDisagreement`); then the accept/reject pair
/// comparisons; then single-side acceptance (`OldOnly`/`NewOnly`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DifferenceCategory {
    /// Both sides produced the same observation for this witness.
    Agree,
    /// OLD accepted the witness and NEW did not.
    OldOnly,
    /// NEW accepted the witness and OLD did not.
    NewOnly,
    /// Both accepted, but their observation sequences differ.
    BothAcceptStructureDiffers,
    /// Both rejected, but their `(kind, span, expected)` diagnostics differ.
    BothRejectDifferingDiagnostics,
    /// The two sides tokenized the witness differently, so no parse comparison
    /// is meaningful.
    LexicalDisagreement,
    /// No decisive evidence was obtained, for example because one side has no
    /// plan or scanner, or because the candidate bound was reached. The bound is
    /// reported beside this category, never omitted.
    Inconclusive,
}

/// Top-level report envelope: version marker, per-side snapshots, differences, and
/// the explicit list of things this report does **not** establish.
#[derive(Clone, Debug, Serialize)]
pub struct DiffReport {
    /// Envelope protocol version ([`PROTOCOL`]).
    pub protocol: u32,
    /// Command mode name, mirroring the other `pyglot-lab` reports.
    pub mode: &'static str,
    /// Closed limitation codes this report is bound by, for example
    /// `lexical_definitions_not_compared`.
    pub non_claims: Vec<String>,
}

/// Why no snapshot could be produced at all.
///
/// This is not a withheld layer. A withheld layer is a normal result for one side
/// (for example a missing sibling `.lex`), while a failure here means nothing was
/// compared and the caller must exit 2 instead of reporting "no differences".
#[derive(Clone, Debug)]
pub enum ProjectionError {
    /// Scaffold state: the projection step named here is not implemented yet. Every
    /// scaffold entry point fails closed with this variant, so an unimplemented
    /// projection can never be mistaken for an empty snapshot that compares equal.
    NotImplemented(&'static str),
}

/// Owns the two Pyglot meta grammars that every authored description is projected
/// through: `pyglot-grammar-meta` (`grammars/pyglot-grammar.pyglot` plus its sibling
/// `.lex`) and `pyglot-lexer-meta` (`grammars/pyglot-lexer.pyglot` plus its sibling
/// `.lex`).
///
/// Both languages are configured once per process, so comparing two files reuses one
/// language plan per side kind. Projection then uses only
/// `DefinitionCache::inspect_description`, which accepts a missing final line ending
/// and clips exposed spans to the caller's exact bytes, keeping authored spans
/// comparable between two sides whose files differ in trailing newline.
pub struct MetaParsers {
    cache: DefinitionCache,
}

impl MetaParsers {
    /// Configure both meta languages before any authored file is opened.
    pub fn prepare() -> Result<Self, ProjectionError> {
        Err(ProjectionError::NotImplemented("meta parser configuration"))
    }
}

/// One snapshot layer that was deliberately not projected.
///
/// `reason` is one of the closed names `meta_parse_rejected`,
/// `lexer_source_missing`, `lexer_meta_parse_rejected`, `lexical_spec_rejected`. A
/// withheld layer never produces an added/removed difference — absence of evidence is
/// reported as absence of evidence — but it does force a non-zero exit, so exit 0
/// always means "every layer of both sides was projected and nothing differed".
#[derive(Clone, Debug)]
pub struct Withheld {
    /// Closed reason name.
    pub reason: &'static str,
    /// Evidence available at that point (diagnostic categories and spans), never a
    /// claim about what the authored text meant.
    pub evidence: Value,
}

/// Closed plan or scanner construction failure.
///
/// `category` is a closed code (`grammar_source`, `grammar_unsupported`,
/// `grammar_conflict`, `grammar_resource_limit`, `grammar_internal`,
/// `grammar_artifact`, `lexical_scanner_*`). Core-produced message text never enters
/// a category; it is only ever placed in `evidence`. `authored` names the authored
/// rule the core blames, when the core reports one.
#[derive(Clone, Debug)]
pub struct PlanFailure {
    /// Closed failure category.
    pub category: &'static str,
    /// Authored rule name blamed by the core, when reported.
    pub authored: Option<String>,
    /// Closed sub-cases and spans from the core error.
    pub evidence: Value,
}

/// Executable-plan layer of one grammar side.
pub enum PlanState {
    /// The authored grammar compiled to a runnable plan.
    Ready {
        /// The plan a witness runs against.
        plan: ParserPlan,
        /// Byte length of `ParserPlan::canonical_grammar_bytes`, compared by length
        /// only: the bytes themselves are backend rule/node coordinates and their
        /// ordering follows authored order, so byte equality would silently reward
        /// declaration-order stability instead of authored equivalence.
        canonical_grammar_bytes_length: usize,
    },
    /// The authored grammar did not compile; the authored structure above is still
    /// reported, because a plan failure is evidence about behaviour, not about
    /// whether the author wrote a definition.
    Failed(PlanFailure),
}

/// Structural layer prepared from the same source snapshot as the plan.
pub struct SchemaEvidence {
    /// Nonterminal owners, sorted: this is a set, and an order copied from a hash map
    /// would make two runs of a byte-identical pair disagree.
    pub components: Vec<String>,
    /// Declared terminals, sorted for the same reason as [`Self::components`].
    pub terminals: Vec<String>,
    /// Authored role descriptors, always empty at pinned core ad351a40: the
    /// repository's meta grammars have no `@role` syntax, so the report states the
    /// `authored_roles_unavailable` limitation instead of claiming role-level equality.
    /// Re-check at re-pin.
    pub roles: Result<Vec<Value>, PlanFailure>,
}

/// One authored grammar rule as the meta grammar projects it.
pub struct AuthoredRule {
    /// Authored left-hand-side name: the first `IDENT` lexeme of the rule
    /// definition, sliced out of the authored source by span. This is the only
    /// identity a diff may use.
    pub name: String,
    /// Span of the whole rule definition, for locating a difference.
    pub span: Option<ByteSpan>,
    /// Projected right-hand-side structure.
    pub body: Shape,
}

/// Closed projection of one authored rule body.
///
/// Structure is compared structurally, never by rendered text: `A B | C` and
/// `(A B) | C` are the same authored structure and must not be reported as a change
/// because of parentheses alone. `Unreadable` means the meta parse produced a node
/// this projection cannot read; the differ treats it as *not equal* to anything,
/// including another `Unreadable`, so a projection gap surfaces as a reported
/// difference with reason `unreadable_body` rather than as false equality.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shape {
    /// A reference to another authored rule or declared terminal.
    Reference {
        /// Authored name.
        name: String,
    },
    /// An inline literal terminal.
    Literal {
        /// Decoded literal text, quotation and escapes resolved.
        value: String,
    },
    /// Juxtaposition, in authored order.
    Sequence {
        /// Ordered elements.
        items: Vec<Shape>,
    },
    /// Alternation, in authored order.
    Choice {
        /// Ordered alternatives.
        alternatives: Vec<Shape>,
    },
    /// A postfix-quantified element.
    Repeat {
        /// Closed quantifier name: `optional`, `star`, or `plus`.
        quantifier: &'static str,
        /// The quantified element.
        body: Box<Shape>,
    },
    /// A projection gap, never evidence of equality.
    Unreadable,
}

/// Authored plus executable view of one grammar side.
pub struct GrammarSnapshot {
    /// Set when the authored structure could not be projected; then nothing below is
    /// claimed.
    pub withheld: Option<Withheld>,
    /// Authored axiom rule name, when the structure was projected.
    pub axiom: Option<String>,
    /// Authored `terminal` declarations in authored order.
    pub declared_terminals: Vec<String>,
    /// Authored rules in authored declaration order. Order is evidence for locating a
    /// change; it is never identity, so a pure reordering reports no difference.
    pub rules: Vec<AuthoredRule>,
    /// Repeated authored rule names, sorted. A duplicate makes the side's plan fail,
    /// and is reported here as well so the authored projection is not silently
    /// truncated to the first definition.
    pub duplicate_authored_names: Vec<String>,
    /// Plan layer, or `None` when it was not attempted because the structure was
    /// withheld.
    pub plan: Option<PlanState>,
    /// Structural layer, `None` under the same condition as [`Self::plan`].
    pub schema: Option<SchemaEvidence>,
}

/// One authored lexer rule as the semantic specification reports it.
pub struct LexicalRuleEvidence {
    /// Authored rule name, from specification provenance. Never a numeric rule id.
    pub authored: Option<String>,
    /// Closed disposition name: `emit` or `skip`.
    pub disposition: &'static str,
    /// Emitted terminal name for an `emit` rule.
    pub terminal: Option<String>,
    /// Deterministic rendering of the pattern (`Pattern::to_pattern_string`), used
    /// only to *locate* a difference; equality of renderings is never claimed as
    /// equality of languages.
    pub pattern: String,
    /// The exact lexeme for a plain literal pattern, which is all a synthesized
    /// witness may use. Non-literal patterns contribute nothing.
    pub literal: Option<String>,
    /// Authored span, when the structure layer projected one.
    pub span: Option<ByteSpan>,
}

/// One authored dominance declaration, expressed through provenance.
///
/// `LexicalRuleId` is snapshot-local, so dominance pairs are remapped to authored
/// rule names before leaving this module and a numeric id never reaches a report.
pub struct AuthoredDominance {
    /// Authored name of the dominating rule.
    pub dominant: String,
    /// Authored name of the dominated rule.
    pub submissive: String,
}

/// Lexical layer of one side: the authored lexer plus the scanner a witness tokenizes
/// with.
pub struct LexicalSnapshot {
    /// Set when the lexer could not be projected at all.
    pub withheld: Option<Withheld>,
    /// Authored lexer rules in authored order.
    pub rules: Vec<LexicalRuleEvidence>,
    /// Named reusable definitions, inventoried and sorted but never compared —
    /// `lexical_definitions_not_compared`.
    pub named_definitions: Vec<String>,
    /// Authored dominance pairs, sorted by `(dominant, submissive)`.
    pub dominance: Vec<AuthoredDominance>,
    /// Scanner plan a witness uses, when it could be built.
    pub scanner: Option<GlobalScannerPlan>,
    /// Scanner construction failure, closed-category coded.
    pub scanner_failure: Option<PlanFailure>,
}

/// Both sides of one comparison, as projected snapshots.
pub struct Snapshot {
    /// Grammar side.
    pub grammar: GrammarSnapshot,
    /// Lexical side, from the sibling `.lex` next to that grammar file.
    pub lexical: LexicalSnapshot,
}

impl Snapshot {
    /// Project one authored pair: `grammar_source` is the `.pyglot` text and
    /// `lexer_source` is the text of the sibling `.lex` resolved by the caller, or
    /// `None` when no sibling exists. A missing sibling withholds the lexical layer
    /// with `lexer_source_missing`; it is never treated as an empty lexer, which would
    /// invent a side that rejects every witness.
    pub fn build(
        grammar_source: &str,
        lexer_source: Option<&str>,
        _meta: &mut MetaParsers,
    ) -> Result<Self, ProjectionError> {
        let _ = (grammar_source, lexer_source);
        Err(ProjectionError::NotImplemented("snapshot projection"))
    }
}

#[cfg(test)]
mod tests {
    use super::{DifferenceCategory, IdentitySource, MetaParsers, ProjectionError};

    /// The scaffold fails closed: it reports a typed not-implemented state instead of
    /// an empty snapshot, which a caller could misread as "the two grammars agree".
    #[test]
    fn scaffold_reports_not_implemented() {
        let error = MetaParsers::prepare()
            .err()
            .expect("scaffold must not report prepared parsers");
        assert!(
            matches!(&error, ProjectionError::NotImplemented(stage) if *stage == "meta parser configuration"),
            "{error:?}"
        );
    }

    /// The snake_case codes are the report's contract with scripts, so the spelling is
    /// pinned here before a consumer pins it.
    #[test]
    fn envelope_codes_are_snake_case() {
        let old_only =
            serde_json::to_value(DifferenceCategory::OldOnly).expect("category serializes");
        let shared = serde_json::to_value(IdentitySource::SharedName).expect("identity serializes");
        assert_eq!(old_only, serde_json::Value::String("old_only".to_owned()));
        assert_eq!(shared, serde_json::Value::String("shared_name".to_owned()));
    }
}
