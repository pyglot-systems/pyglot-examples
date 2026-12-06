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
use pyglot_lab::analysis::{
    AnalysisDiagnostic, ByteSpan, DefinitionCache, InspectionReport, StructureNode,
};
use serde::Serialize;
use serde_json::{json, Value};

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
    /// One of the repository's own meta grammars did not compile, named by its
    /// language key. Nothing can be projected then, so a caller must report an error
    /// rather than a comparison result.
    MetaGrammar(&'static str),
}

/// Language keys and authored sources of the two meta grammars every snapshot is
/// projected through. These are the repository's own descriptions, shipped next to
/// this crate, not copies of them.
const GRAMMAR_META_KEY: &str = "pyglot-grammar-meta";
const LEXER_META_KEY: &str = "pyglot-lexer-meta";
const GRAMMAR_META_SOURCE: &str = include_str!("../../grammars/pyglot-grammar.pyglot");
const GRAMMAR_META_LEXER: &str = include_str!("../../grammars/pyglot-grammar.lex");
const LEXER_META_SOURCE: &str = include_str!("../../grammars/pyglot-lexer.pyglot");
const LEXER_META_LEXER: &str = include_str!("../../grammars/pyglot-lexer.lex");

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
    ///
    /// Both keys are configured up front even though a grammar-only projection needs
    /// only one of them: a half-configured parser set would let a lexical comparison
    /// silently fall back to a grammar projection, which would read as a lexical
    /// agreement.
    pub fn prepare() -> Result<Self, ProjectionError> {
        let mut cache = DefinitionCache::default();
        for (language, grammar_source, lexer_source) in [
            (GRAMMAR_META_KEY, GRAMMAR_META_SOURCE, GRAMMAR_META_LEXER),
            (LEXER_META_KEY, LEXER_META_SOURCE, LEXER_META_LEXER),
        ] {
            if !cache
                .configure(language, grammar_source, lexer_source)
                .ready
            {
                return Err(ProjectionError::MetaGrammar(language));
            }
        }
        Ok(Self { cache })
    }

    /// Project one authored description through `language`, accepting a missing final
    /// line ending and keeping every exposed span within `source`.
    fn inspect(&mut self, language: &str, source: &str) -> InspectionReport {
        self.cache.inspect_description(language, source)
    }
}

/// Collect every component node labelled `name` in authored observation order.
///
/// Nested matches are kept because `Expression` nests inside a parenthesised `Atom`;
/// the labels used by this projection never nest, so the extra descent costs nothing
/// and the helper stays correct for a nested label.
fn collect_components<'a>(
    nodes: &'a [StructureNode],
    name: &str,
    found: &mut Vec<&'a StructureNode>,
) {
    for node in nodes {
        if node.kind == "component" && node.name == name {
            found.push(node);
        }
        collect_components(&node.children, name, found);
    }
}

/// Direct child components labelled `name`, in authored order.
fn child_components<'a>(node: &'a StructureNode, name: &str) -> Vec<&'a StructureNode> {
    node.children
        .iter()
        .filter(|child| child.kind == "component" && child.name == name)
        .collect()
}

/// First direct child component labelled `name`.
fn first_component<'a>(node: &'a StructureNode, name: &str) -> Option<&'a StructureNode> {
    node.children
        .iter()
        .find(|child| child.kind == "component" && child.name == name)
}

/// First direct child terminal labelled `name`.
fn first_terminal<'a>(node: &'a StructureNode, name: &str) -> Option<&'a StructureNode> {
    node.children
        .iter()
        .find(|child| child.kind == "terminal" && child.name == name)
}

/// Whether `node` has a direct child terminal labelled `name`.
fn has_terminal(node: &StructureNode, name: &str) -> bool {
    node.children
        .iter()
        .any(|child| child.kind == "terminal" && child.name == name)
}

/// Slice a node's authored lexeme out of the source it was parsed from.
///
/// A structure label names a symbol; it is not the authored text. Only this slice is
/// evidence of an authored name or literal, and a node with no usable span yields
/// `None` so the caller records a projection gap instead of inventing a name.
fn lexeme<'a>(node: &StructureNode, source: &'a str) -> Option<&'a str> {
    let span = node.span.as_ref()?;
    source.get(span.start..span.end)
}

/// Decode a meta `STRING` atom into the literal text it denotes.
///
/// The meta grammar carries the atom as source text including its quotation marks, so
/// the sliced lexeme is unescaped here. An unknown escape or an unquoted lexeme yields
/// `None`: an invented literal could produce a witness the author never wrote.
fn decode_string_literal(lexeme: &str) -> Option<String> {
    let inner = lexeme
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))?;
    let mut decoded = String::with_capacity(inner.len());
    let mut characters = inner.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            decoded.push(character);
            continue;
        }
        match characters.next()? {
            'n' => decoded.push('\n'),
            'r' => decoded.push('\r'),
            't' => decoded.push('\t'),
            '0' => decoded.push('\0'),
            '\\' => decoded.push('\\'),
            '"' => decoded.push('"'),
            '\'' => decoded.push('\''),
            _ => return None,
        }
    }
    Some(decoded)
}

/// Project an `Expression` node: one sequence, or the authored alternation.
fn project_expression(expression: &StructureNode, source: &str) -> Shape {
    let sequences = child_components(expression, "Sequence");
    if sequences.is_empty() {
        return Shape::Unreadable;
    }
    let mut alternatives: Vec<Shape> = sequences
        .into_iter()
        .map(|sequence| project_sequence(sequence, source))
        .collect();
    if alternatives.len() == 1 {
        return alternatives.pop().expect("one alternative was checked");
    }
    Shape::Choice { alternatives }
}

/// Project a `Sequence` node: one element, or juxtaposition in authored order.
fn project_sequence(sequence: &StructureNode, source: &str) -> Shape {
    let post_fixes = child_components(sequence, "Postfix");
    if post_fixes.is_empty() {
        return Shape::Unreadable;
    }
    let mut items: Vec<Shape> = post_fixes
        .into_iter()
        .map(|post_fix| project_postfix(post_fix, source))
        .collect();
    if items.len() == 1 {
        return items.pop().expect("one element was checked");
    }
    Shape::Sequence { items }
}

/// Project a `Postfix` node, folding the quantifier into `Shape::Repeat`.
fn project_postfix(post_fix: &StructureNode, source: &str) -> Shape {
    let Some(atom) = first_component(post_fix, "Atom") else {
        return Shape::Unreadable;
    };
    let body = project_atom(atom, source);
    match first_component(post_fix, "Quantifier").and_then(quantifier_name) {
        Some(quantifier) => Shape::Repeat {
            quantifier,
            body: Box::new(body),
        },
        None => body,
    }
}

/// Closed quantifier name for a `Quantifier` node.
fn quantifier_name(quantifier: &StructureNode) -> Option<&'static str> {
    if has_terminal(quantifier, "OPTIONAL") {
        Some("optional")
    } else if has_terminal(quantifier, "STAR") {
        Some("star")
    } else if has_terminal(quantifier, "PLUS") {
        Some("plus")
    } else {
        None
    }
}

/// Project an `Atom` node: a reference, a decoded literal, or a parenthesised body.
fn project_atom(atom: &StructureNode, source: &str) -> Shape {
    if let Some(identifier) = first_terminal(atom, "IDENT") {
        return lexeme(identifier, source)
            .map(|name| Shape::Reference {
                name: name.to_owned(),
            })
            .unwrap_or(Shape::Unreadable);
    }
    if let Some(literal) = first_terminal(atom, "STRING") {
        return match lexeme(literal, source).and_then(decode_string_literal) {
            Some(value) => Shape::Literal { value },
            None => Shape::Unreadable,
        };
    }
    if has_terminal(atom, "LPAREN") {
        return first_component(atom, "Expression")
            .map(|expression| project_expression(expression, source))
            .unwrap_or(Shape::Unreadable);
    }
    Shape::Unreadable
}

/// Closed evidence for diagnostics that made a projection fail: categories, spans, and
/// the core message text as evidence only.
fn diagnostics_evidence(diagnostics: &[AnalysisDiagnostic]) -> Value {
    Value::Array(
        diagnostics
            .iter()
            .map(|diagnostic| {
                json!({
                    "category": diagnostic.category,
                    "span": diagnostic.span,
                    "detail": diagnostic.message,
                })
            })
            .collect(),
    )
}

impl GrammarSnapshot {
    /// Project the authored structure of one grammar description.
    ///
    /// The projection runs only when the meta parse accepted the whole text. A partial
    /// parse is not projected: a missing `RuleDefinition` node would otherwise be
    /// reported as a deleted definition, which is the worst possible false claim for
    /// this command, so the whole grammar layer is withheld with
    /// `meta_parse_rejected` and its diagnostic evidence instead.
    ///
    /// `plan` and `schema` stay `None` here: those layers are attached by
    /// [`Snapshot::build`], and until they land `None` means "not projected", which
    /// covers both the withheld case and the not-yet-implemented case.
    pub fn project(grammar_source: &str, meta: &mut MetaParsers) -> Self {
        let report = meta.inspect(GRAMMAR_META_KEY, grammar_source);
        if !report.accepted {
            return Self {
                withheld: Some(Withheld {
                    reason: "meta_parse_rejected",
                    evidence: json!({ "diagnostics": diagnostics_evidence(&report.diagnostics) }),
                }),
                axiom: None,
                declared_terminals: Vec::new(),
                rules: Vec::new(),
                duplicate_authored_names: Vec::new(),
                plan: None,
                schema: None,
            };
        }
        let mut headers = Vec::new();
        collect_components(&report.structure, "HeaderDeclaration", &mut headers);
        let mut axiom = None;
        let mut declared_terminals = Vec::new();
        for header in headers {
            let kind = first_component(header, "DeclarationKind")
                .and_then(|kind| first_terminal(kind, "IDENT"))
                .and_then(|terminal| lexeme(terminal, grammar_source));
            let name = first_component(header, "DeclarationName")
                .and_then(|name| first_terminal(name, "IDENT"))
                .and_then(|terminal| lexeme(terminal, grammar_source));
            match (kind, name) {
                // A repeated axiom or terminal declaration adds no authored identity;
                // the plan layer reports the core's own duplicate diagnostics.
                (Some("axiom"), Some(name)) if axiom.is_none() => axiom = Some(name.to_owned()),
                (Some("terminal"), Some(name)) => declared_terminals.push(name.to_owned()),
                _ => {}
            }
        }
        let mut definitions = Vec::new();
        collect_components(&report.structure, "RuleDefinition", &mut definitions);
        let mut rules: Vec<AuthoredRule> = Vec::new();
        let mut duplicate_authored_names = Vec::new();
        for definition in definitions {
            let Some(name) = first_terminal(definition, "IDENT")
                .and_then(|name| lexeme(name, grammar_source))
                .map(str::to_owned)
            else {
                continue;
            };
            if rules.iter().any(|rule| rule.name == name) {
                duplicate_authored_names.push(name);
                continue;
            }
            let body = first_component(definition, "Expression")
                .map(|expression| project_expression(expression, grammar_source))
                .unwrap_or(Shape::Unreadable);
            rules.push(AuthoredRule {
                name,
                span: definition.span,
                body,
            });
        }
        // A repeated authored name is a set, so it is sorted rather than left in
        // observation order; the rule lists above stay in authored order on purpose.
        duplicate_authored_names.sort();
        duplicate_authored_names.dedup();
        Self {
            withheld: None,
            axiom,
            declared_terminals,
            rules,
            duplicate_authored_names,
            plan: None,
            schema: None,
        }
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
    /// Plan layer. `None` means the layer was not projected: either the authored
    /// structure was withheld, or the layer is not implemented yet.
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
    use super::{
        decode_string_literal, DifferenceCategory, GrammarSnapshot, IdentitySource, MetaParsers,
        ProjectionError, Shape, Snapshot,
    };

    #[test]
    fn scaffold_reports_not_implemented() {
        let mut meta = MetaParsers::prepare().expect("the repository meta grammars must compile");
        let error = Snapshot::build("A = B\n", None, &mut meta)
            .err()
            .expect("the entry point stays fail-closed until both layers are projected");
        assert!(
            matches!(&error, ProjectionError::NotImplemented(stage) if *stage == "snapshot projection"),
            "{error:?}"
        );
    }

    /// The repository's own JSON grammar is asserted structurally rather than as
    /// rendered text, so reformatting the authored file cannot silently move these
    /// expectations, and a projection that only looks right when printed cannot pass.
    #[test]
    fn json_grammar_projects_authored_structure() {
        let source = include_str!("../../grammars/json.pyglot");
        let mut meta = MetaParsers::prepare().expect("the repository meta grammars must compile");
        let snapshot = GrammarSnapshot::project(source, &mut meta);
        assert!(snapshot.withheld.is_none(), "{:?}", snapshot.withheld);
        assert_eq!(snapshot.axiom.as_deref(), Some("Value"));
        assert_eq!(
            snapshot.declared_terminals.first().map(String::as_str),
            Some("LBRACE")
        );
        assert_eq!(snapshot.declared_terminals.len(), 11);
        assert!(snapshot.duplicate_authored_names.is_empty());
        let array = snapshot
            .rules
            .iter()
            .find(|rule| rule.name == "Array")
            .expect("Array rule");
        let expected = Shape::Sequence {
            items: vec![
                Shape::Reference {
                    name: "LBRACKET".to_owned(),
                },
                Shape::Repeat {
                    quantifier: "optional",
                    body: Box::new(Shape::Reference {
                        name: "Elements".to_owned(),
                    }),
                },
                Shape::Reference {
                    name: "RBRACKET".to_owned(),
                },
            ],
        };
        assert_eq!(array.body, expected);
        let span = array.span.expect("rule span");
        assert!(source
            .get(span.start..span.end)
            .expect("span inside source")
            .starts_with("Array ="));
        let value = snapshot
            .rules
            .iter()
            .find(|rule| rule.name == "Value")
            .expect("Value rule");
        let Shape::Choice { alternatives } = &value.body else {
            panic!("Value is an alternation: {:?}", value.body)
        };
        assert_eq!(alternatives.len(), 7);
    }

    /// Quantifiers and parenthesised groups are structure, and a literal atom is
    /// decoded to the text it denotes instead of being kept as quoted source.
    #[test]
    fn quantifier_group_and_literal_are_projected() {
        let source = "axiom Root\nRoot = A (B | C)* \"x\\ty\"\nA = B?\n";
        let mut meta = MetaParsers::prepare().expect("the repository meta grammars must compile");
        let snapshot = GrammarSnapshot::project(source, &mut meta);
        assert!(snapshot.withheld.is_none(), "{:?}", snapshot.withheld);
        let root = snapshot
            .rules
            .iter()
            .find(|rule| rule.name == "Root")
            .expect("Root rule");
        let Shape::Sequence { items } = &root.body else {
            panic!("Root is a sequence: {:?}", root.body)
        };
        assert_eq!(items.len(), 3);
        assert_eq!(
            items[1],
            Shape::Repeat {
                quantifier: "star",
                body: Box::new(Shape::Choice {
                    alternatives: vec![
                        Shape::Reference {
                            name: "B".to_owned()
                        },
                        Shape::Reference {
                            name: "C".to_owned()
                        },
                    ]
                }),
            }
        );
        assert_eq!(
            items[2],
            Shape::Literal {
                value: "x\ty".to_owned()
            }
        );
        let a = snapshot
            .rules
            .iter()
            .find(|rule| rule.name == "A")
            .expect("A rule");
        assert_eq!(
            a.body,
            Shape::Repeat {
                quantifier: "optional",
                body: Box::new(Shape::Reference {
                    name: "B".to_owned()
                }),
            }
        );
    }

    /// An `@` annotation is not syntax of the repository meta grammar, so the whole
    /// grammar layer is withheld with a named reason instead of a partial projection
    /// that would report the unreadable rules as deleted.
    #[test]
    fn annotated_grammar_withholds_the_whole_layer() {
        let source = "axiom Member\nMember = @key STRING COLON Value\n";
        let mut meta = MetaParsers::prepare().expect("the repository meta grammars must compile");
        let snapshot = GrammarSnapshot::project(source, &mut meta);
        let withheld = snapshot
            .withheld
            .expect("an @ annotation is not meta-grammar syntax");
        assert_eq!(withheld.reason, "meta_parse_rejected");
        assert!(
            snapshot.rules.is_empty() && snapshot.axiom.is_none() && snapshot.plan.is_none(),
            "a withheld layer claims nothing"
        );
    }

    /// A literal that cannot be decoded stays a projection gap: an invented literal
    /// could produce a witness the author never wrote.
    #[test]
    fn literal_decoding_rejects_unknown_escapes() {
        assert_eq!(decode_string_literal("\"a\\nb\"").as_deref(), Some("a\nb"));
        assert_eq!(
            decode_string_literal("\"\\\"quoted\\\"\"").as_deref(),
            Some("\"quoted\"")
        );
        assert_eq!(decode_string_literal("\"unclosed"), None);
        assert_eq!(decode_string_literal("\"unknown \\q escape\""), None);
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
