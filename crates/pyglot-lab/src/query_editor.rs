//! Shared editor feedback for Pyglot's small structural-query syntax.
//!
//! This module deliberately accepts only a query snapshot and an owned-schema view. It has no
//! target document, scanner, or mutable definition cache, so query-only feedback cannot parse a
//! target. The tolerant projection is editor data only; the strict Pyglot compiler remains the
//! sole authority for executable syntax.
//!
//! Two representations are kept apart on purpose. The strict compiled query is asked about the
//! exact analyzed bytes and nothing else; the recovered pattern tree, field facts, and diagnostics
//! are editor facts that are never serialized back into compiler input. Tolerant recovery may
//! therefore record more structure than the compiler accepted, but it can never mark an invalid
//! query complete: every recovered field label must be followed by the child pattern it
//! introduces, and any unresolved label is diagnosed instead of attached.
//!
//! Two cosmetic divergences from the core's error strings are intentional, and both were verified
//! behavior-equivalent against the pinned compiler. The core calls field tokens *role fields*
//! (its dangling-label message reads "expected a child pattern after role field"); this module
//! says *field label*. And for a colon-only spelling in child position such as `(X : (Y))`, the
//! core reports "expected a role name before ':'", while this projection emits
//! [`QueryDiagnosticKind::UnexpectedToken`] with `expected: None`: the expectation vocabulary
//! ([`ExpectedCategory`]) has no role-name variant, and `None` is the honest answer for a position
//! whose legal continuations the projection does not narrow. Neither divergence changes whether a
//! query is valid or where the boundary spans sit. A future `ExpectedRoleName` category is the
//! alternative if a client ever needs the stricter expectation surfaced.
//!
//! Every range and cursor here is a half-open UTF-8 byte offset into the exact snapshot that was
//! analyzed, never a line/column cursor or a UTF-16 offset. A protocol position is only meaningful
//! together with the encoding a client negotiated (UTF-8, UTF-16, or UTF-32 columns) and with how
//! the adapter reads lone `CR` and `CRLF`; a query snapshot also has no line structure of its own,
//! because the host chooses how to embed it. Byte offsets are the one coordinate that survives that
//! conversion unchanged, so this projection stores them and leaves encoding conversion to adapters.

use pyglot::structural::{compile_query, validate_query, QueryPattern, StructuralSchema};

use crate::analysis::ByteSpan;
use crate::query_file::{QueryFileAnalysis, QueryFileSource};

/// The strict compiler's UTF-8 byte limit. Editor tokenization is bounded by the same source limit.
pub const MAX_QUERY_BYTES: usize = 16_384;
const MAX_QUERY_DEPTH: usize = 128;

/// Adapter-neutral class for one query-source token. Whitespace is retained for editor clients.
///
/// Token classes are resolved with the position the projection sees, because the same spelling
/// means different things in different positions: a name ending in `:` with a nonempty prefix is
/// a [`FieldName`] plus [`FieldDelimiter`] in child position, but in head position it is a
/// (possibly qualified) [`KindName`] interpreted by the head rule. An ambiguous or unexpected
/// position still emits its lexical class; validity is a diagnostic fact, not a token fact.
///
/// [`QueryTokenKind::Comment`] exists for the file dialect only. The raw-syntax lexer never
/// produces it and keeps `#` as an ordinary name character; file-dialect consumers adapt comments
/// out of the source first (`crate::query_file`) and derive comment tokens from the recorded
/// comment spans so comment regions can be styled without being mistaken for delimiters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryTokenKind {
    OpenDelimiter,
    CloseDelimiter,
    CategoryPrefix,
    KindName,
    /// Label portion of a field token, excluding the trailing `:`.
    FieldName,
    /// Trailing `:` of a field token.
    FieldDelimiter,
    CaptureMarker,
    CaptureName,
    Whitespace,
    /// A file-dialect `#` comment region; never produced by raw-syntax analysis.
    Comment,
}

/// One query token's half-open UTF-8 byte span in the exact query snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryToken {
    pub kind: QueryTokenKind,
    pub span: ByteSpan,
}

/// Explicit category qualifier supported by the strict query compiler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum QueryCategory {
    Component,
    Terminal,
}

/// The name and source spelling of one pattern head in the tolerant projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryHead {
    pub name: String,
    pub category: Option<QueryCategory>,
    /// Full lexical head span, including an explicit category prefix when present.
    pub span: ByteSpan,
    /// Name spelling only; an incomplete category prefix has a zero-width name range.
    pub name_span: ByteSpan,
    pub category_span: Option<ByteSpan>,
}

/// A field label recovered between a pattern head and the child pattern it introduces.
///
/// The strict compiler binds this label to the following child pattern; the editor records the
/// same fact with source spans for highlighting and navigation. This is recovery data only: the
/// recovered tree is never compiled, and a label whose child pattern never arrived is diagnosed
/// instead of being attached to any node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryField {
    /// Label spelling without the trailing `:` — the core field label.
    pub name: String,
    /// Full field token span, including the trailing `:`.
    pub span: ByteSpan,
    /// Label spelling only, excluding the delimiter.
    pub name_span: ByteSpan,
}

/// A recovered pattern occurrence. These nodes are never converted into compiler input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryPatternNode {
    pub parent: Option<usize>,
    pub opening: ByteSpan,
    pub closing: Option<ByteSpan>,
    /// Exact open-to-close extent, or open-to-end-of-analyzed-prefix for an unclosed node.
    pub span: ByteSpan,
    pub head: Option<QueryHead>,
    /// Field label this node was introduced by, when a parent recovered one before its opener.
    pub field: Option<QueryField>,
    pub children: Vec<usize>,
    pub capture: Option<QueryCapture>,
}

/// A capture occurrence attached to a recovered closed pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryCapture {
    pub name: String,
    pub marker: ByteSpan,
    pub name_span: ByteSpan,
}

/// Delimiter-side fact; a missing counterpart means no matching delimiter was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryBracketSide {
    Open,
    Close,
}

/// Parenthesis facts in lexical order. In the raw syntax the query language has no string or
/// comment syntax, so every parenthesis token in the analyzed snapshot is an actual query
/// delimiter. File-dialect consumers strip `#` comments before analysis (`crate::query_file`), so
/// parentheses inside comments never reach this projection either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryBracketFact {
    pub side: QueryBracketSide,
    pub span: ByteSpan,
    /// Zero-based nesting depth for matched delimiters; unmatched closes use current stack depth.
    pub depth: usize,
    pub matching: Option<ByteSpan>,
}

/// Syntax or schema diagnostic category; budget diagnostics belong to later evaluation services.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryDiagnosticKind {
    UnexpectedToken,
    MissingPattern,
    MissingKind,
    MissingCaptureName,
    /// A recovered field label was not followed by the child pattern it introduces.
    ExpectedChildPattern,
    UnclosedPattern,
    QueryTooLarge,
    NestingLimit,
    UnknownKind,
    SchemaValidation,
}

/// Semantic phase that owns a query diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryDiagnosticPhase {
    Syntax,
    Schema,
}

/// Expected source category when it can be stated without guessing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpectedCategory {
    OpeningDelimiter,
    PatternHead,
    Component,
    Terminal,
    CaptureName,
    ClosingDelimiter,
}

/// A protocol-neutral diagnostic with query-source coordinates only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryDiagnostic {
    pub kind: QueryDiagnosticKind,
    pub primary: Option<ByteSpan>,
    pub related: Option<ByteSpan>,
    /// What the language accepts at the primary span, when exactly one category is sound.
    ///
    /// `None` is the honest answer wherever several different tokens are legitimately next, which in
    /// this single-root language is usually end-of-input: naming one category there would send the
    /// author to type something the grammar does not require.
    pub expected: Option<ExpectedCategory>,
    /// Present for a schema diagnostic that names an unresolved spelling.
    pub spelling: Option<String>,
}

impl QueryDiagnostic {
    pub fn phase(&self) -> QueryDiagnosticPhase {
        match self.kind {
            QueryDiagnosticKind::UnknownKind | QueryDiagnosticKind::SchemaValidation => {
                QueryDiagnosticPhase::Schema
            }
            _ => QueryDiagnosticPhase::Syntax,
        }
    }

    /// Human-readable text is derived from typed facts rather than parsed from compiler messages.
    pub fn message(&self) -> String {
        match self.kind {
            QueryDiagnosticKind::UnexpectedToken => "unexpected query token".into(),
            QueryDiagnosticKind::MissingPattern => "expected a query pattern".into(),
            QueryDiagnosticKind::MissingKind => {
                "expected a node kind after the pattern opener or category prefix".into()
            }
            QueryDiagnosticKind::MissingCaptureName => "expected a name after `@`".into(),
            QueryDiagnosticKind::ExpectedChildPattern => {
                "expected a child pattern after the field label".into()
            }
            QueryDiagnosticKind::UnclosedPattern => "query pattern is not closed".into(),
            QueryDiagnosticKind::QueryTooLarge => {
                format!("query exceeds the {MAX_QUERY_BYTES}-byte limit")
            }
            QueryDiagnosticKind::NestingLimit => {
                format!("query nesting exceeds {MAX_QUERY_DEPTH} patterns")
            }
            QueryDiagnosticKind::UnknownKind => match &self.spelling {
                Some(name) => format!("unknown node kind {name:?} in this grammar schema"),
                None => "unknown node kind in this grammar schema".into(),
            },
            QueryDiagnosticKind::SchemaValidation => {
                "query could not be validated against this grammar schema".into()
            }
        }
    }
}

/// Tolerant query-editor projection. It is intentionally not an executable pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryEditorAnalysis {
    pub tokens: Vec<QueryToken>,
    pub patterns: Vec<QueryPatternNode>,
    pub bracket_facts: Vec<QueryBracketFact>,
    pub diagnostics: Vec<QueryDiagnostic>,
    /// Whether the query's names resolve against a supplied schema; absent until strict syntax is valid.
    pub schema_valid: Option<bool>,
    /// Whether the stack projection sees exactly one complete, well-formed query pattern.
    pub tolerant_complete: bool,
    /// Whether Pyglot's unchanged strict compiler accepted the exact source snapshot.
    pub strict_syntax_valid: bool,
    /// Whether editor tokenization stopped at the shared byte-size bound.
    pub truncated: bool,
}

/// Schema-aware query editor facade. It owns no parser, target tree, scanner, or document cache.
///
/// The borrowed schema is a snapshot of one prepared plan, not a live view: the kinds offered and
/// validated here are only claims about that snapshot, and Pyglot refuses a prepared query applied
/// to a tree from a different schema. A definition change must therefore produce a fresh
/// `QueryEditor`: the borrow keeps this one pinned to the snapshot it was built from instead of
/// silently republishing kinds a newer plan removed.
///
/// Schema absence is the owner's semantic decision, not a consumer policy: `None` means no grammar
/// is associated, so schema-phase diagnostics (unknown-kind, schema-validation) are undefined — not
/// false — and this facade suppresses them. `Some(empty_schema)` means a grammar is associated and
/// it has no kinds: every kind reference is genuinely unknown in that grammar, and the diagnostics
/// fire normally. A consumer must never fabricate an empty schema to simulate absence.
pub struct QueryEditor<'schema> {
    schema: Option<&'schema StructuralSchema>,
}

impl<'schema> QueryEditor<'schema> {
    /// Bind lightweight query feedback to one prepared schema without retaining the parser.
    ///
    /// Pass `None` when no structural schema is associated with the query source: schema-phase
    /// diagnostics are then suppressed at the owner (absence means undefined, not false), and
    /// completion proposes no kind names. Pass `Some(schema)` — including a zero-kind schema —
    /// when a grammar is associated; even an empty grammar makes kind references genuinely
    /// unknown.
    pub fn new(schema: Option<&'schema StructuralSchema>) -> Self {
        Self { schema }
    }

    /// Analyze one query snapshot. The recovered projection never supplies input to strict compile.
    ///
    /// Schema-phase diagnostics (unknown-kind, schema-validation) are produced only when a schema
    /// is associated (`Some`). With no schema (`None`), `schema_valid` stays `None` and no
    /// schema-phase diagnostic is appended: a kind reference against no grammar is undefined, not
    /// a false claim about a real one.
    pub fn analyze(&self, source: &str) -> QueryEditorAnalysis {
        let (mut analysis, strict_pattern) = analyze_syntax(source);
        if let (Some(schema), Some(pattern)) = (self.schema, strict_pattern) {
            analysis.schema_valid = Some(append_schema_diagnostics(
                &mut analysis.diagnostics,
                &analysis.patterns,
                schema,
                &pattern,
            ));
        }
        analysis
    }

    /// Complete the query fragment at a UTF-8 byte cursor using globally known schema kinds.
    pub fn complete(
        &self,
        source: &str,
        cursor: usize,
    ) -> Result<QueryCompletion, QueryCompletionError> {
        complete_query(source, cursor, self.schema)
    }

    /// Analyze one query **file** in the file dialect, returning editor facts in original-file
    /// coordinates.
    ///
    /// This is the whole file-mode surface: [`QueryFileSource`] adapts the bytes (every `#` comment
    /// is stripped to its terminating line ending, byte-for-byte), the analysis above runs on the
    /// stripped text, and the result additionally carries merged tokens and diagnostics in
    /// original-file bytes plus [`QueryFileAnalysis::complete`] for file cursors. `analyze` and
    /// [`complete_query`] remain the inline surface, where `#` is an ordinary name character and
    /// the bytes analyzed are the bytes handed in.
    ///
    /// The two dialects are not interchangeable, and this entry point does not hide that: `(#) ` is
    /// valid inline and invalid as a file, `(X) @#` likewise, while `(A)# c\n` is a valid file and
    /// invalid inline. The mode is always the caller's decision, never inferred from bytes or from
    /// a file extension; a caller that has already been handed exact query text uses `analyze`.
    ///
    /// The bytes the strict compiler may see are the snapshot's stripped text and nothing else —
    /// the recovered projection is editor data, and its translated spans are derived by retained-run
    /// intersection, never by mapping two endpoints and keeping the hull.
    pub fn analyze_file(&self, source: &str) -> QueryFileAnalysis<'schema> {
        let snapshot = QueryFileSource::from_file_text(source);
        // Everything below is asked about the stripped bytes: original-file bytes, comment text
        // included, must never reach the analysis or the compiler.
        let inline = self.analyze(snapshot.text());
        QueryFileAnalysis::from_parts(snapshot, self.schema, inline)
    }
}

/// Context presented by the shared completion service; it is not a positional grammar proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryCompletionContext {
    PatternHead,
    CategoryPrefix,
    KindName(Option<QueryCategory>),
    CaptureName,
    AfterPattern,
    Other,
}

/// Semantic class for a completion item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum QueryCompletionKind {
    CategoryPrefix,
    ComponentKind,
    TerminalKind,
    Capture,
}

/// Completion suggestion with exact insert spelling and semantic category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryCompletionItem {
    pub label: String,
    pub insert_text: String,
    pub kind: QueryCompletionKind,
}

/// Completion result with an exact query-snapshot replacement range.
///
/// The range must cover the entire fragment a candidate replaces, including letters already typed,
/// because an adapter splices it verbatim and does not re-parse the result. A range that stops short
/// of the fragment leaves the remainder beside the candidate, and the query language has no escape
/// or quoting syntax to absorb that leftover, so the spliced text becomes a query the strict compiler
/// rejects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryCompletion {
    pub context: QueryCompletionContext,
    pub replacement: ByteSpan,
    pub items: Vec<QueryCompletionItem>,
}

/// Invalid cursor coordinates are rejected instead of clamped into a plausible source range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryCompletionError {
    CursorOutOfBounds,
    CursorNotCharBoundary,
    CursorBeyondAnalyzedLimit,
}

#[derive(Clone, Debug)]
enum LexemeKind {
    Open,
    Close,
    Name {
        spelling: String,
        name_span: ByteSpan,
        category: Option<QueryCategory>,
        category_span: Option<ByteSpan>,
    },
    Capture {
        marker: ByteSpan,
        name: Option<String>,
        name_span: Option<ByteSpan>,
    },
    Whitespace,
}

#[derive(Clone, Debug)]
struct Lexeme {
    kind: LexemeKind,
    span: ByteSpan,
}

fn byte_span(start: usize, end: usize) -> ByteSpan {
    ByteSpan { start, end }
}

/// Select a UTF-8-safe scan boundary no later than the strict compiler's byte limit.
fn bounded_scan_end(source: &str) -> usize {
    if source.len() <= MAX_QUERY_BYTES {
        return source.len();
    }
    source
        .char_indices()
        .take_while(|(offset, character)| offset + character.len_utf8() <= MAX_QUERY_BYTES)
        .last()
        .map_or(0, |(offset, character)| offset + character.len_utf8())
}

/// The existing compiler treats all Unicode whitespace as separators and otherwise accepts any
/// spelling up to `(`, `)`, or `@`. This scanner preserves that lexical boundary while adding
/// byte ranges; it does not narrow the accepted name alphabet.
///
/// The scanner emits lexemes only. Token classes that depend on position — a field-shaped name
/// means different things in head and child position — are resolved by the projection pass, which
/// sees the enclosing pattern state alongside each lexeme.
fn lex_with_ranges(source: &str, scan_end: usize) -> Vec<Lexeme> {
    let mut chars = source.char_indices().peekable();
    let mut lexemes = Vec::new();

    while let Some((start, character)) = chars.next() {
        if start >= scan_end {
            break;
        }
        match character {
            '(' => {
                let span = byte_span(start, start + 1);
                lexemes.push(Lexeme {
                    kind: LexemeKind::Open,
                    span,
                });
            }
            ')' => {
                let span = byte_span(start, start + 1);
                lexemes.push(Lexeme {
                    kind: LexemeKind::Close,
                    span,
                });
            }
            '@' => {
                let marker = byte_span(start, start + 1);
                let mut end = marker.end;
                let mut name = String::new();
                while let Some(&(offset, next)) = chars.peek() {
                    if offset >= scan_end || is_separator(next) {
                        break;
                    }
                    chars.next();
                    end = offset + next.len_utf8();
                    name.push(next);
                }
                let name_span = (end > marker.end).then_some(byte_span(marker.end, end));
                let span = byte_span(start, end);
                lexemes.push(Lexeme {
                    kind: LexemeKind::Capture {
                        marker,
                        name: (!name.is_empty()).then_some(name),
                        name_span,
                    },
                    span,
                });
            }
            character if character.is_whitespace() => {
                let mut end = start + character.len_utf8();
                while let Some(&(offset, next)) = chars.peek() {
                    if offset >= scan_end || !next.is_whitespace() {
                        break;
                    }
                    chars.next();
                    end = offset + next.len_utf8();
                }
                let span = byte_span(start, end);
                lexemes.push(Lexeme {
                    kind: LexemeKind::Whitespace,
                    span,
                });
            }
            first => {
                let mut end = start + first.len_utf8();
                let mut spelling = String::from(first);
                while let Some(&(offset, next)) = chars.peek() {
                    if offset >= scan_end || is_separator(next) {
                        break;
                    }
                    chars.next();
                    end = offset + next.len_utf8();
                    spelling.push(next);
                }
                let span = byte_span(start, end);
                let (category, category_span, _, name_span) = split_category(&spelling, start);
                lexemes.push(Lexeme {
                    kind: LexemeKind::Name {
                        spelling,
                        name_span,
                        category,
                        category_span,
                    },
                    span,
                });
            }
        }
    }
    lexemes
}

fn is_separator(character: char) -> bool {
    character.is_whitespace() || matches!(character, '(' | ')' | '@')
}

fn split_category(
    spelling: &str,
    start: usize,
) -> (Option<QueryCategory>, Option<ByteSpan>, String, ByteSpan) {
    let (category, prefix) = if let Some(name) = spelling.strip_prefix("terminal:") {
        (Some(QueryCategory::Terminal), Some(("terminal:", name)))
    } else if let Some(name) = spelling.strip_prefix("component:") {
        (Some(QueryCategory::Component), Some(("component:", name)))
    } else {
        (None, None)
    };
    if let Some((prefix, name)) = prefix {
        let prefix_end = start + prefix.len();
        let name_span = byte_span(prefix_end, prefix_end + name.len());
        (
            category,
            Some(byte_span(start, prefix_end)),
            name.to_owned(),
            name_span,
        )
    } else {
        (
            None,
            None,
            spelling.to_owned(),
            byte_span(start, start + spelling.len()),
        )
    }
}

fn bracket_facts(lexemes: &[Lexeme]) -> Vec<QueryBracketFact> {
    let mut facts = Vec::new();
    let mut open_stack = Vec::new();
    for lexeme in lexemes {
        match &lexeme.kind {
            LexemeKind::Open => {
                let index = facts.len();
                facts.push(QueryBracketFact {
                    side: QueryBracketSide::Open,
                    span: lexeme.span,
                    depth: open_stack.len(),
                    matching: None,
                });
                open_stack.push(index);
            }
            LexemeKind::Close => {
                let index = facts.len();
                let matching_open = open_stack.pop();
                facts.push(QueryBracketFact {
                    side: QueryBracketSide::Close,
                    span: lexeme.span,
                    depth: matching_open
                        .map(|open| facts[open].depth)
                        .unwrap_or(open_stack.len()),
                    matching: matching_open.map(|open| facts[open].span),
                });
                if let Some(open) = matching_open {
                    facts[open].matching = Some(lexeme.span);
                    facts[index].matching = Some(facts[open].span);
                }
            }
            _ => {}
        }
    }
    facts
}

fn syntax_diagnostic(
    kind: QueryDiagnosticKind,
    primary: Option<ByteSpan>,
    related: Option<ByteSpan>,
    expected: Option<ExpectedCategory>,
) -> QueryDiagnostic {
    QueryDiagnostic {
        kind,
        primary,
        related,
        expected,
        spelling: None,
    }
}

fn head_from_lexeme(lexeme: &Lexeme) -> Option<QueryHead> {
    let LexemeKind::Name {
        spelling,
        name_span,
        category,
        category_span,
    } = &lexeme.kind
    else {
        return None;
    };
    let name = match category {
        Some(_) => spelling
            .strip_prefix("terminal:")
            .or_else(|| spelling.strip_prefix("component:"))
            .unwrap_or_default(),
        None => spelling.as_str(),
    };
    Some(QueryHead {
        name: name.to_owned(),
        category: *category,
        span: lexeme.span,
        name_span: *name_span,
        category_span: *category_span,
    })
}

/// Core's field rule: a name token in child position introduces a field constraint exactly when
/// it ends in `:` with a nonempty prefix. A colon-only spelling is not a field label, and the
/// same spelling in head position is interpreted by the head rule instead, so this fact is only
/// meaningful together with the position the projection resolves.
fn field_from_lexeme(lexeme: &Lexeme) -> Option<QueryField> {
    let LexemeKind::Name { spelling, .. } = &lexeme.kind else {
        return None;
    };
    let label = spelling.strip_suffix(':')?;
    if label.is_empty() {
        return None;
    }
    Some(QueryField {
        name: label.to_owned(),
        span: lexeme.span,
        // `:` is one ASCII byte, so the label span always ends on a char boundary.
        name_span: byte_span(lexeme.span.start, lexeme.span.end - 1),
    })
}

/// One open pattern frame: the recovered node plus the optional field label recovered after its
/// head. The pending label is resolved by the next significant token: an opener consumes it into
/// the child pattern it starts; a closer, end-of-input, or any other token leaves it unresolved
/// and diagnoses at its boundary. An unresolved label is never attached to a node, so recovery
/// cannot make a field-without-child query look complete or executable.
struct OpenFrame {
    node: usize,
    pending_field: Option<QueryField>,
}

/// A recovered field label whose child pattern never arrived. The primary span is the label's
/// full boundary; what the grammar requires next is the child pattern's opening delimiter.
fn expected_child_pattern_diagnostic(
    field: &QueryField,
    node_opening: ByteSpan,
) -> QueryDiagnostic {
    syntax_diagnostic(
        QueryDiagnosticKind::ExpectedChildPattern,
        Some(field.span),
        Some(node_opening),
        Some(ExpectedCategory::OpeningDelimiter),
    )
}

/// Build the stack projection independently, then ask the unchanged strict compiler about the
/// original bytes. Recovery nodes are never serialized back into source or passed to compilation.
fn analyze_syntax(source: &str) -> (QueryEditorAnalysis, Option<QueryPattern>) {
    let scan_end = bounded_scan_end(source);
    let truncated = scan_end < source.len();
    let lexemes = lex_with_ranges(source, scan_end);
    let bracket_facts = bracket_facts(&lexemes);
    // Tokens are resolved with the position the projection sees, so they are emitted here rather
    // than by the position-blind scanner: a field-shaped name is a label plus delimiter only in
    // child position, and every other position keeps its lexical class.
    let mut tokens: Vec<QueryToken> = Vec::new();
    let mut patterns: Vec<QueryPatternNode> = Vec::new();
    let mut stack: Vec<OpenFrame> = Vec::new();
    let mut diagnostics = Vec::new();
    let mut tolerant_complete = true;
    let mut root_count = 0usize;
    let mut last_closed = None;
    let mut nesting_limit_reported = false;

    for lexeme in &lexemes {
        match &lexeme.kind {
            LexemeKind::Whitespace => {
                tokens.push(QueryToken {
                    kind: QueryTokenKind::Whitespace,
                    span: lexeme.span,
                });
            }
            LexemeKind::Open => {
                last_closed = None;
                tokens.push(QueryToken {
                    kind: QueryTokenKind::OpenDelimiter,
                    span: lexeme.span,
                });
                if stack.is_empty() {
                    if root_count > 0 {
                        diagnostics.push(syntax_diagnostic(
                            QueryDiagnosticKind::UnexpectedToken,
                            Some(lexeme.span),
                            None,
                            None,
                        ));
                        tolerant_complete = false;
                    }
                    root_count += 1;
                } else if patterns[stack[stack.len() - 1].node].head.is_none() {
                    let parent = stack[stack.len() - 1].node;
                    diagnostics.push(syntax_diagnostic(
                        QueryDiagnosticKind::MissingKind,
                        Some(byte_span(lexeme.span.start, lexeme.span.start)),
                        Some(patterns[parent].opening),
                        Some(ExpectedCategory::PatternHead),
                    ));
                    tolerant_complete = false;
                }
                if stack.len() >= MAX_QUERY_DEPTH && !nesting_limit_reported {
                    diagnostics.push(syntax_diagnostic(
                        QueryDiagnosticKind::NestingLimit,
                        Some(lexeme.span),
                        None,
                        None,
                    ));
                    nesting_limit_reported = true;
                    tolerant_complete = false;
                }
                // A pending field label belongs to the child pattern this opener starts: the
                // label is consumed here, and a frame never keeps it past its child.
                let parent = stack.last().map(|frame| frame.node);
                let field = stack
                    .last_mut()
                    .and_then(|frame| frame.pending_field.take());
                let node_id = patterns.len();
                patterns.push(QueryPatternNode {
                    parent,
                    opening: lexeme.span,
                    closing: None,
                    span: byte_span(lexeme.span.start, scan_end),
                    head: None,
                    field,
                    children: Vec::new(),
                    capture: None,
                });
                if let Some(parent) = parent {
                    patterns[parent].children.push(node_id);
                }
                stack.push(OpenFrame {
                    node: node_id,
                    pending_field: None,
                });
            }
            LexemeKind::Close => {
                last_closed = None;
                tokens.push(QueryToken {
                    kind: QueryTokenKind::CloseDelimiter,
                    span: lexeme.span,
                });
                if let Some(frame) = stack.pop() {
                    let node_id = frame.node;
                    // A field label whose child pattern never arrived is reported at the
                    // label's boundary; the closed node simply carries no field fact.
                    if let Some(pending) = frame.pending_field {
                        diagnostics.push(expected_child_pattern_diagnostic(
                            &pending,
                            patterns[node_id].opening,
                        ));
                        tolerant_complete = false;
                    }
                    if patterns[node_id].head.is_none() {
                        diagnostics.push(syntax_diagnostic(
                            QueryDiagnosticKind::MissingKind,
                            Some(byte_span(
                                patterns[node_id].opening.end,
                                patterns[node_id].opening.end,
                            )),
                            Some(patterns[node_id].opening),
                            Some(ExpectedCategory::PatternHead),
                        ));
                        tolerant_complete = false;
                    }
                    patterns[node_id].closing = Some(lexeme.span);
                    patterns[node_id].span =
                        byte_span(patterns[node_id].opening.start, lexeme.span.end);
                    last_closed = Some(node_id);
                } else {
                    let expected = (root_count == 0).then_some(ExpectedCategory::OpeningDelimiter);
                    diagnostics.push(syntax_diagnostic(
                        QueryDiagnosticKind::UnexpectedToken,
                        Some(lexeme.span),
                        None,
                        expected,
                    ));
                    tolerant_complete = false;
                }
            }
            LexemeKind::Name {
                name_span,
                category_span,
                ..
            } => {
                last_closed = None;
                // Position decides token class: a field-shaped name in child position is a
                // label plus delimiter, while the same spelling in head position stays a
                // (possibly qualified) kind name interpreted by the head rule.
                let in_child_position = stack
                    .last()
                    .is_some_and(|frame| patterns[frame.node].head.is_some());
                let field = if in_child_position {
                    field_from_lexeme(lexeme)
                } else {
                    None
                };
                match &field {
                    Some(field) => {
                        tokens.push(QueryToken {
                            kind: QueryTokenKind::FieldName,
                            span: field.name_span,
                        });
                        tokens.push(QueryToken {
                            kind: QueryTokenKind::FieldDelimiter,
                            span: byte_span(field.span.end - 1, field.span.end),
                        });
                    }
                    None => {
                        if let Some(category_span) = category_span {
                            tokens.push(QueryToken {
                                kind: QueryTokenKind::CategoryPrefix,
                                span: *category_span,
                            });
                            if name_span.end > name_span.start {
                                tokens.push(QueryToken {
                                    kind: QueryTokenKind::KindName,
                                    span: *name_span,
                                });
                            }
                        } else {
                            tokens.push(QueryToken {
                                kind: QueryTokenKind::KindName,
                                span: lexeme.span,
                            });
                        }
                    }
                }
                let Some(frame) = stack.last_mut() else {
                    let expected = (root_count == 0).then_some(ExpectedCategory::OpeningDelimiter);
                    diagnostics.push(syntax_diagnostic(
                        QueryDiagnosticKind::UnexpectedToken,
                        Some(lexeme.span),
                        None,
                        expected,
                    ));
                    tolerant_complete = false;
                    continue;
                };
                if patterns[frame.node].head.is_some() {
                    match field {
                        Some(field) => {
                            if frame.pending_field.is_some() {
                                // The previous label introduced no child pattern: report it at
                                // its boundary before this label starts its own pending.
                                let previous = frame.pending_field.take().expect("checked above");
                                diagnostics.push(expected_child_pattern_diagnostic(
                                    &previous,
                                    patterns[frame.node].opening,
                                ));
                                tolerant_complete = false;
                            }
                            frame.pending_field = Some(field);
                        }
                        None => {
                            // Not field-shaped: any unresolved pending label is reported at its
                            // boundary, and this token stays unexpected in child position,
                            // which already marks the query incomplete.
                            if let Some(previous) = frame.pending_field.take() {
                                diagnostics.push(expected_child_pattern_diagnostic(
                                    &previous,
                                    patterns[frame.node].opening,
                                ));
                            }
                            diagnostics.push(syntax_diagnostic(
                                QueryDiagnosticKind::UnexpectedToken,
                                Some(lexeme.span),
                                Some(patterns[frame.node].opening),
                                None,
                            ));
                            tolerant_complete = false;
                        }
                    }
                } else {
                    let head = head_from_lexeme(lexeme).expect("name lexeme has a head");
                    if head.name.is_empty() {
                        let expected = match head.category {
                            Some(QueryCategory::Component) => ExpectedCategory::Component,
                            Some(QueryCategory::Terminal) => ExpectedCategory::Terminal,
                            None => ExpectedCategory::PatternHead,
                        };
                        diagnostics.push(syntax_diagnostic(
                            QueryDiagnosticKind::MissingKind,
                            Some(head.name_span),
                            head.category_span,
                            Some(expected),
                        ));
                        tolerant_complete = false;
                    }
                    patterns[frame.node].head = Some(head);
                }
            }
            LexemeKind::Capture {
                marker,
                name,
                name_span,
            } => {
                tokens.push(QueryToken {
                    kind: QueryTokenKind::CaptureMarker,
                    span: *marker,
                });
                if let Some(name_span) = name_span {
                    tokens.push(QueryToken {
                        kind: QueryTokenKind::CaptureName,
                        span: *name_span,
                    });
                }
                // A capture arriving before the pending label's child pattern leaves the
                // label unresolved; report it at the label's boundary, then treat the
                // capture through its normal rules.
                if let Some(frame) = stack.last_mut() {
                    if let Some(pending) = frame.pending_field.take() {
                        diagnostics.push(expected_child_pattern_diagnostic(
                            &pending,
                            patterns[frame.node].opening,
                        ));
                        tolerant_complete = false;
                    }
                }
                if let Some(node_id) = last_closed.take() {
                    if patterns[node_id].capture.is_none() {
                        if let (Some(name), Some(name_span)) = (name, name_span) {
                            patterns[node_id].capture = Some(QueryCapture {
                                name: name.clone(),
                                marker: *marker,
                                name_span: *name_span,
                            });
                        } else {
                            diagnostics.push(syntax_diagnostic(
                                QueryDiagnosticKind::MissingCaptureName,
                                Some(*marker),
                                None,
                                Some(ExpectedCategory::CaptureName),
                            ));
                            tolerant_complete = false;
                        }
                    } else {
                        diagnostics.push(syntax_diagnostic(
                            QueryDiagnosticKind::UnexpectedToken,
                            Some(*marker),
                            None,
                            None,
                        ));
                        tolerant_complete = false;
                    }
                } else if name.is_none() {
                    diagnostics.push(syntax_diagnostic(
                        QueryDiagnosticKind::MissingCaptureName,
                        Some(*marker),
                        None,
                        Some(ExpectedCategory::CaptureName),
                    ));
                    tolerant_complete = false;
                } else {
                    let expected = if root_count == 0 && stack.is_empty() {
                        Some(ExpectedCategory::OpeningDelimiter)
                    } else {
                        None
                    };
                    diagnostics.push(syntax_diagnostic(
                        QueryDiagnosticKind::UnexpectedToken,
                        Some(*marker),
                        None,
                        expected,
                    ));
                    tolerant_complete = false;
                }
            }
        }
    }

    if !truncated {
        let eof = byte_span(source.len(), source.len());
        if !stack.is_empty() {
            tolerant_complete = false;
        }
        for frame in &stack {
            let node_id = frame.node;
            // End-of-input leaves a pending label unresolved like any other non-opener token.
            if let Some(pending) = &frame.pending_field {
                diagnostics.push(expected_child_pattern_diagnostic(
                    pending,
                    patterns[node_id].opening,
                ));
            }
            if patterns[node_id].head.is_none() {
                diagnostics.push(syntax_diagnostic(
                    QueryDiagnosticKind::MissingKind,
                    Some(eof),
                    Some(patterns[node_id].opening),
                    Some(ExpectedCategory::PatternHead),
                ));
            }
            diagnostics.push(syntax_diagnostic(
                QueryDiagnosticKind::UnclosedPattern,
                Some(patterns[node_id].opening),
                Some(eof),
                Some(ExpectedCategory::ClosingDelimiter),
            ));
        }
        if root_count == 0 && diagnostics.is_empty() {
            diagnostics.push(syntax_diagnostic(
                QueryDiagnosticKind::MissingPattern,
                Some(eof),
                None,
                Some(ExpectedCategory::OpeningDelimiter),
            ));
            tolerant_complete = false;
        }
    } else {
        diagnostics.push(syntax_diagnostic(
            QueryDiagnosticKind::QueryTooLarge,
            Some(byte_span(scan_end, source.len())),
            None,
            None,
        ));
        tolerant_complete = false;
    }

    // The recovered projection is never handed to the strict compiler, even though it is close in
    // shape to a `QueryPattern`: it supplies heads, closers, and captures the author has not typed
    // yet, so compiling it would report an in-progress buffer as executable syntax and could let a
    // later search run a pattern no one wrote. Strict compilation therefore sees only the caller's
    // exact bytes, and its opaque error text is not parsed for coordinates or categories; the editor
    // projection owns those facts independently.
    // Schema validation is deliberately downstream of strict syntax acceptance: the tolerant tree
    // may contain invented/recovered heads, while `validate_query` must see only a real compiler
    // pattern made from this exact snapshot.
    let strict_pattern = compile_query(source).ok();
    let strict_syntax_valid = strict_pattern.is_some();
    let analysis = QueryEditorAnalysis {
        tokens,
        patterns,
        bracket_facts,
        diagnostics,
        schema_valid: None,
        tolerant_complete,
        strict_syntax_valid,
        truncated,
    };
    (analysis, strict_pattern)
}

/// Tokenize, recover a partial projection, and report exact strict-compiler validity.
pub fn analyze_query_syntax(source: &str) -> QueryEditorAnalysis {
    analyze_syntax(source).0
}

fn schema_has_kind(schema: &StructuralSchema, head: &QueryHead) -> bool {
    match head.category {
        Some(QueryCategory::Component) => {
            schema.components().any(|name| name == head.name.as_str())
        }
        Some(QueryCategory::Terminal) => schema.terminals().any(|name| name == head.name.as_str()),
        None => {
            schema.components().any(|name| name == head.name.as_str())
                || schema.terminals().any(|name| name == head.name.as_str())
        }
    }
}

fn append_schema_diagnostics(
    diagnostics: &mut Vec<QueryDiagnostic>,
    patterns: &[QueryPatternNode],
    schema: &StructuralSchema,
    strict_pattern: &QueryPattern,
) -> bool {
    let start = diagnostics.len();
    // Walk the source-backed editor heads so each unknown occurrence receives its own spelling
    // range. The strict schema validator is still consulted as the semantic acceptance oracle.
    // Its current string-only error is not parsed into a guessed source coordinate.
    for head in patterns.iter().filter_map(|node| node.head.as_ref()) {
        if !schema_has_kind(schema, head) {
            let diagnostic = QueryDiagnostic {
                kind: QueryDiagnosticKind::UnknownKind,
                primary: Some(head.name_span),
                related: head.category_span,
                expected: match head.category {
                    Some(QueryCategory::Component) => Some(ExpectedCategory::Component),
                    Some(QueryCategory::Terminal) => Some(ExpectedCategory::Terminal),
                    None => None,
                },
                spelling: Some(head.name.clone()),
            };
            diagnostics.push(diagnostic);
        }
    }
    let schema_valid = validate_query(schema, strict_pattern).is_ok();
    if !schema_valid && diagnostics.len() == start {
        diagnostics.push(QueryDiagnostic {
            kind: QueryDiagnosticKind::SchemaValidation,
            primary: None,
            related: None,
            expected: None,
            spelling: None,
        });
    }
    schema_valid
}

/// Complete names and category prefixes at a byte cursor without constructing a target document.
///
/// With no schema (`None`), kind-name candidates are suppressed (no grammar to draw names from)
/// while category prefixes and capture-name completions stay available — they are schema-independent.
/// With `Some(schema)`, including a zero-kind schema, kind candidates are drawn from that schema.
pub fn complete_query(
    source: &str,
    cursor: usize,
    schema: Option<&StructuralSchema>,
) -> Result<QueryCompletion, QueryCompletionError> {
    if cursor > source.len() {
        return Err(QueryCompletionError::CursorOutOfBounds);
    }
    if !source.is_char_boundary(cursor) {
        return Err(QueryCompletionError::CursorNotCharBoundary);
    }
    let analysis = analyze_query_syntax(source);
    let scan_end = bounded_scan_end(source);
    if cursor > scan_end {
        return Err(QueryCompletionError::CursorBeyondAnalyzedLimit);
    }

    // Completion context is a local lexical editing aid, not proof that a candidate is valid at this
    // position; strict compilation and schema validation remain separate acceptance checks.
    let token_at = |kind: QueryTokenKind| {
        analysis.tokens.iter().find(|token| {
            token.kind == kind && token.span.start <= cursor && cursor <= token.span.end
        })
    };

    if let Some(token) = token_at(QueryTokenKind::CaptureName) {
        let prefix = source.get(token.span.start..cursor).unwrap_or_default();
        let items = capture_items(&analysis, prefix);
        return Ok(QueryCompletion {
            context: QueryCompletionContext::CaptureName,
            replacement: token.span,
            items,
        });
    }

    // A capture name can only follow its marker. At the offset just before `@` the projection reports
    // no capture completion at all: the strict lexer attaches a name to the `@` that precedes it, so
    // an insertion or replacement ending before the marker would splice the candidate out as `name@`.
    // From the offset just after `@` onward the range covers the whole adjacent name fragment, so a
    // candidate replaces the partially typed letters instead of appending to them.
    if let Some(marker) =
        token_at(QueryTokenKind::CaptureMarker).filter(|marker| cursor > marker.span.start)
    {
        let name = analysis.tokens.iter().find(|token| {
            token.kind == QueryTokenKind::CaptureName && token.span.start == marker.span.end
        });
        let replacement = name
            .map(|token| token.span)
            .unwrap_or(byte_span(cursor, cursor));
        let prefix = source.get(replacement.start..cursor).unwrap_or_default();
        return Ok(QueryCompletion {
            context: QueryCompletionContext::CaptureName,
            replacement,
            items: capture_items(&analysis, prefix),
        });
    }

    let head_prefix = analysis.patterns.iter().find_map(|node| {
        let head = node.head.as_ref()?;
        let span = head.category_span?;
        (span.start <= cursor && cursor < span.end).then_some(span)
    });
    if let Some(prefix_span) = head_prefix {
        let prefix = source.get(prefix_span.start..cursor).unwrap_or_default();
        return Ok(QueryCompletion {
            context: QueryCompletionContext::CategoryPrefix,
            replacement: prefix_span,
            items: category_items(prefix),
        });
    }

    let head = analysis.patterns.iter().find_map(|node| {
        let head = node.head.as_ref()?;
        (head.name_span.start <= cursor && cursor <= head.name_span.end).then_some(head)
    });
    if let Some(head) = head {
        let replacement = head.name_span;
        let prefix = source
            .get(replacement.start..cursor.min(replacement.end))
            .unwrap_or_default();
        return Ok(QueryCompletion {
            context: QueryCompletionContext::KindName(head.category),
            replacement,
            items: kind_items(schema, head.category, prefix),
        });
    }

    // A completed explicit category with no suffix still invites a kind name. Include intervening
    // whitespace in the edit so choosing a candidate cannot preserve an invalid split head.
    if let Some(node) = analysis.patterns.iter().rev().find(|node| {
        node.head
            .as_ref()
            .is_some_and(|head| head.name.is_empty() && head.category_span.is_some())
    }) {
        let head = node.head.as_ref().expect("filtered head exists");
        let category_span = head.category_span.expect("filtered category exists");
        if cursor >= category_span.end && node.closing.is_none_or(|close| cursor <= close.start) {
            let replacement = byte_span(category_span.end, cursor);
            return Ok(QueryCompletion {
                context: QueryCompletionContext::KindName(head.category),
                replacement,
                items: kind_items(schema, head.category, ""),
            });
        }
    }

    if analysis.patterns.iter().rev().any(|node| {
        node.head.is_none()
            && node.opening.end <= cursor
            && node.closing.is_none_or(|close| cursor <= close.start)
    }) {
        return Ok(QueryCompletion {
            context: QueryCompletionContext::PatternHead,
            replacement: byte_span(cursor, cursor),
            items: kind_items(schema, None, ""),
        });
    }

    let after_pattern = analysis.patterns.iter().rev().find(|node| {
        node.closing.is_some_and(|close| {
            close.end <= cursor
                && source
                    .get(close.end..cursor)
                    .is_some_and(|gap| gap.chars().all(char::is_whitespace))
        })
    });
    if after_pattern.is_some() {
        return Ok(QueryCompletion {
            context: QueryCompletionContext::AfterPattern,
            replacement: byte_span(cursor, cursor),
            items: Vec::new(),
        });
    }

    Ok(QueryCompletion {
        context: QueryCompletionContext::Other,
        replacement: byte_span(cursor, cursor),
        items: Vec::new(),
    })
}

fn category_items(prefix: &str) -> Vec<QueryCompletionItem> {
    [
        ("component:", QueryCategory::Component),
        ("terminal:", QueryCategory::Terminal),
    ]
    .into_iter()
    .filter(|(label, _)| label.starts_with(prefix))
    .map(|(label, _)| QueryCompletionItem {
        label: label.to_owned(),
        insert_text: label.to_owned(),
        kind: QueryCompletionKind::CategoryPrefix,
    })
    .collect()
}

fn kind_items(
    schema: Option<&StructuralSchema>,
    category: Option<QueryCategory>,
    prefix: &str,
) -> Vec<QueryCompletionItem> {
    let components: Vec<String> =
        schema.map_or_else(Vec::new, |s| s.components().map(str::to_owned).collect());
    let terminals: Vec<String> =
        schema.map_or_else(Vec::new, |s| s.terminals().map(str::to_owned).collect());
    let mut items = Vec::new();
    if category.is_none()
        && (prefix.is_empty()
            || "component:".starts_with(prefix)
            || "terminal:".starts_with(prefix))
    {
        items.extend(category_items(prefix));
    }
    let component_set = components
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    let terminal_set = terminals
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    let mut names = Vec::new();
    if category != Some(QueryCategory::Terminal) {
        names.extend(
            components
                .iter()
                .cloned()
                .map(|name| (name, QueryCategory::Component)),
        );
    }
    if category != Some(QueryCategory::Component) {
        names.extend(
            terminals
                .iter()
                .cloned()
                .map(|name| (name, QueryCategory::Terminal)),
        );
    }
    for (name, kind) in names
        .into_iter()
        .filter(|(name, _)| name.starts_with(prefix))
    {
        let ambiguous = category.is_none()
            && match kind {
                QueryCategory::Component => terminal_set.contains(&name),
                QueryCategory::Terminal => component_set.contains(&name),
            };
        let insert_text = if ambiguous {
            format!(
                "{}:{name}",
                match kind {
                    QueryCategory::Component => "component",
                    QueryCategory::Terminal => "terminal",
                }
            )
        } else {
            name.clone()
        };
        items.push(QueryCompletionItem {
            label: name,
            insert_text,
            kind: match kind {
                QueryCategory::Component => QueryCompletionKind::ComponentKind,
                QueryCategory::Terminal => QueryCompletionKind::TerminalKind,
            },
        });
    }
    items.sort_by(|left, right| {
        (&left.label, left.kind, &left.insert_text).cmp(&(
            &right.label,
            right.kind,
            &right.insert_text,
        ))
    });
    items.dedup();
    items
}

fn capture_items(analysis: &QueryEditorAnalysis, prefix: &str) -> Vec<QueryCompletionItem> {
    let mut names = analysis
        .patterns
        .iter()
        .filter_map(|node| node.capture.as_ref().map(|capture| capture.name.clone()))
        .filter(|name| name.starts_with(prefix))
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| QueryCompletionItem {
            label: name.clone(),
            insert_text: name,
            kind: QueryCompletionKind::Capture,
        })
        .collect()
}
