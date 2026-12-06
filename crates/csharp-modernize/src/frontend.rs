use std::{cell::RefCell, collections::HashMap};

use pyglot::{
    lex::{GlobalScanner, GlobalScannerPlan},
    lexer_source,
    parser::{ParseFailure, ParseFailureKind, ParserPlan, SourceParseEvent, SourceParseObserver},
    pilot::{
        token::{TargetSpan, TerminalSymbol},
        types::{NoTokenCause, TokenSource},
    },
};

const GRAMMAR: &str = include_str!("../grammars/target_typed_new.pyglot");
const LEXER: &str = include_str!("../grammars/csharp.lex");

/// Half-open UTF-8 byte coordinates in one immutable source snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ByteSpan {
    pub start: usize,
    pub end: usize,
}

impl From<TargetSpan> for ByteSpan {
    fn from(value: TargetSpan) -> Self {
        Self {
            start: value.start,
            end: value.end,
        }
    }
}

impl ByteSpan {
    /// Whether this half-open span contains a byte offset.
    pub fn contains(self, offset: usize) -> bool {
        self.start <= offset && offset < self.end
    }
}

/// Completeness of the generated scanner over the supplied source snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LexStatus {
    /// Every source byte was consumed by a scanner token.
    Complete,
    /// Scanning stopped at the first no-match or an explicitly unsupported raw-string boundary.
    Partial,
}

/// Completeness of the bounded syntax grammar over a complete token stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseStatus {
    /// The grammar accepted all significant tokens through EOF and a root was reconstructed.
    AcceptedSubset,
    /// Scanning completed but the authored grammar did not accept the whole input.
    NotAccepted,
    /// Parsing was not attempted because lexing stopped before EOF.
    NotAttempted,
}

/// Lexical role of a source-preserving scanner token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenClass {
    /// A grammar-significant token.
    Significant,
    /// Whitespace or comment trivia retained for exact source reconstruction.
    Trivia,
    /// An opaque feature recognized by the scanner but outside the parser subset.
    Unsupported,
}

/// One generated-scanner observation, including its exact source slice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexToken<'source> {
    /// Authored terminal name from the single package-owned lexer.
    pub terminal: String,
    /// Half-open UTF-8 byte span into [`LexReport::source`].
    pub span: ByteSpan,
    /// Role used by lexical highlighting and the strict parser's trivia filter.
    pub class: TokenClass,
    /// Exact borrowed bytes represented by `span`; no normalized spelling is stored.
    pub lexeme: &'source str,
}

/// Stable phase for a typed analysis diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticPhase {
    Lex,
    Parse,
}

/// Stable machine-readable diagnostic code. Human message text is not an API.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticCode {
    LexicalFailure,
    ParseUnexpectedToken,
    ParseEarlyEof,
    ParseConflict,
    ParseInternal,
}

impl DiagnosticCode {
    /// Stable protocol spelling; callers should match this or the enum, never `message`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LexicalFailure => "csharp.lexical_failure",
            Self::ParseUnexpectedToken => "csharp.parse.unexpected_token",
            Self::ParseEarlyEof => "csharp.parse.early_eof",
            Self::ParseConflict => "csharp.parse.conflict",
            Self::ParseInternal => "csharp.parse.internal",
        }
    }
}

/// Stable machine-readable diagnostic kind, distinct from human message text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    LexicalFailure,
    UnexpectedToken,
    EarlyEof,
    ParserConflict,
    Internal,
}

/// Severity of an analysis outcome, not a C# compiler-validity claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Information,
}

/// Effect of a diagnostic on this subset analysis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticOutcome {
    Partial,
    NotAccepted,
}

/// Typed diagnostic whose optional span is bound to the exact report source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub phase: DiagnosticPhase,
    pub code: DiagnosticCode,
    pub kind: DiagnosticKind,
    pub severity: DiagnosticSeverity,
    pub outcome: DiagnosticOutcome,
    pub span: Option<ByteSpan>,
    /// Expected terminal names, when supplied by the generated parser.
    pub expected_terminals: Vec<String>,
    /// Human-readable presentation only; never parse this field for behavior.
    pub message: String,
}

/// Stable classification for a known or inferred boundary of the documented subset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverageIssueKind {
    /// The scanner recognized a known feature whose nested/semantic structure is not modeled.
    KnownUnsupportedSyntax,
    /// The complete token stream was not accepted by the authored grammar.
    SubsetMismatch,
}

/// Stable codes for non-error subset coverage information.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverageIssueCode {
    UnsupportedConstruct,
    SubsetMismatch,
}

impl CoverageIssueCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedConstruct => "csharp.coverage.unsupported_construct",
            Self::SubsetMismatch => "csharp.coverage.subset_mismatch",
        }
    }
}

/// Explicit coverage boundary, separate from lexical and parser diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverageIssue {
    pub code: CoverageIssueCode,
    pub kind: CoverageIssueKind,
    pub severity: DiagnosticSeverity,
    /// Optional half-open byte span into the report's exact source snapshot.
    pub span: Option<ByteSpan>,
}

/// Complete lexical result. `source` owns the snapshot lifetime for every token/span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexReport<'source> {
    pub source: &'source str,
    pub status: LexStatus,
    pub tokens: Vec<LexToken<'source>>,
    pub diagnostics: Vec<Diagnostic>,
    pub coverage_issues: Vec<CoverageIssue>,
}

/// One component/reduction node or a reference to one observed significant token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyntaxElement {
    Node(Box<SyntaxNode>),
    Token(usize),
}

/// Pyglot-observed component/reduction node; not a CST or complete C# AST.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxNode {
    /// Authored grammar component name.
    pub kind: String,
    /// Hull of observed descendant-token spans, absent when no token extent was observed.
    pub span: Option<ByteSpan>,
    /// Source-order reductions and significant-token references.
    pub children: Vec<SyntaxElement>,
}

/// Strict full-buffer parser report; failed parses expose no partial component tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseReport<'source> {
    pub source: &'source str,
    pub status: ParseStatus,
    pub root: Option<SyntaxNode>,
    /// Independent lexical evidence survives a parser rejection.
    pub lex: LexReport<'source>,
    pub diagnostics: Vec<Diagnostic>,
    pub coverage_issues: Vec<CoverageIssue>,
}

/// One named source occurrence selected by a C#-specific structural traversal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentCapture {
    pub component: String,
    /// Sequential only within this parse snapshot; never stable across edits.
    pub occurrence: usize,
    pub span: Option<ByteSpan>,
}

/// Syntax-only outline entry; name text is not a resolved symbol identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineSymbol {
    pub kind: SymbolKind,
    pub name: String,
    pub name_span: ByteSpan,
    pub span: ByteSpan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Namespace,
    Type,
    Method,
    Property,
    Field,
}

/// Foldable syntax region in UTF-8 byte coordinates; editors derive line ranges from source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldingRange {
    pub kind: String,
    pub span: ByteSpan,
}

/// Smallest observed component containing a syntax-navigation byte offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigationTarget {
    pub component: String,
    pub span: ByteSpan,
}

/// A named captured source extent, local to one exact parse snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedCapture {
    pub name: &'static str,
    pub span: ByteSpan,
}

/// Evidence strength for a transformation candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateEvidence {
    /// Authored grammar structure and source spelling only; no semantic model was consulted.
    SyntacticPatternOnly,
}

/// Exact replacement candidate derived from a successfully parsed local declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransformationCandidate<'source> {
    /// Stable C#-specific rule name.
    pub rule: &'static str,
    /// Stable machine-readable finding code.
    pub code: &'static str,
    /// Selection/explanation extent; a separate role that currently equals this rule's edit span.
    pub finding_span: ByteSpan,
    /// Named spans for the syntax evidence supporting this finding.
    pub captures: Vec<NamedCapture>,
    /// Exact source replacement range and bytes.
    pub edit: Edit,
    pub evidence: CandidateEvidence,
    /// Human-readable rationale; not a semantic or equivalence proof.
    pub rationale: String,
    source: &'source str,
}

impl TransformationCandidate<'_> {
    /// The exact source snapshot from which all candidate ranges were derived.
    pub fn source(&self) -> &str {
        self.source
    }
}

/// One replacement in UTF-8 byte coordinates of the original source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

impl Edit {
    pub fn span(&self) -> ByteSpan {
        ByteSpan {
            start: self.start,
            end: self.end,
        }
    }
}

/// Result of a conservative, source-preserving target-typed-new preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewriteResult {
    /// Preview source; no file is written.
    pub source: String,
    /// Applied non-overlapping edits in source order.
    pub edits: Vec<Edit>,
}

/// Reusable generated scanner and parser for the package's single authored C# subset.
pub struct CSharpFrontend {
    scanner: GlobalScannerPlan,
    parser: ParserPlan,
}

impl CSharpFrontend {
    /// Build the one package-owned scanner and strict C# subset parser plan.
    pub fn new() -> Result<Self, String> {
        let lexical_spec =
            lexer_source::parse(LEXER).map_err(|error| format!("lexer description: {error:?}"))?;
        let scanner = GlobalScannerPlan::build_default(&lexical_spec)
            .map_err(|error| format!("scanner generation: {error:?}"))?;
        let parser =
            ParserPlan::build(GRAMMAR).map_err(|error| format!("grammar generation: {error:?}"))?;
        Ok(Self { scanner, parser })
    }

    /// Lex the complete source independently of parser acceptance.
    ///
    /// Significant tokens, exposed trivia, and opaque unsupported token regions are retained
    /// with exact source slices. Scanning stops at the first no-match or raw-string boundary;
    /// prior tokens remain available. Byte spans are half-open offsets into `source`.
    pub fn lex<'source>(&self, source: &'source str) -> LexReport<'source> {
        let mut scanner = GlobalScanner::new(source, &self.scanner);
        let mut tokens = Vec::new();
        let mut diagnostics = Vec::new();
        let mut coverage_issues = Vec::new();
        let mut status = LexStatus::Complete;

        loop {
            let Some(terminal) = scanner.peek() else {
                match scanner.no_token_cause() {
                    NoTokenCause::EndOfInput => break,
                    NoTokenCause::LexicalFailure { span } => {
                        status = LexStatus::Partial;
                        let span = span.map(Into::into);
                        diagnostics.push(Diagnostic {
                            phase: DiagnosticPhase::Lex,
                            code: DiagnosticCode::LexicalFailure,
                            kind: DiagnosticKind::LexicalFailure,
                            severity: DiagnosticSeverity::Warning,
                            outcome: DiagnosticOutcome::Partial,
                            span,
                            expected_terminals: Vec::new(),
                            message: "input does not match an authored C# lexical rule".to_owned(),
                        });
                        break;
                    }
                }
            };
            let Some(target_span) = scanner.token_span() else {
                status = LexStatus::Partial;
                diagnostics.push(internal_lex_diagnostic(
                    None,
                    "scanner token had no source span",
                ));
                break;
            };
            let span = ByteSpan::from(target_span);
            let Some(lexeme) = source.get(span.start..span.end) else {
                status = LexStatus::Partial;
                diagnostics.push(internal_lex_diagnostic(
                    Some(span),
                    "scanner returned a non-UTF-8-boundary span",
                ));
                break;
            };
            let terminal_name = terminal.name().to_owned();
            let class = token_class(&terminal_name);
            tokens.push(LexToken {
                terminal: terminal_name.clone(),
                span,
                class,
                lexeme,
            });
            scanner.bump();

            match terminal_name.as_str() {
                "RAW_STRING_UNSUPPORTED" => {
                    status = LexStatus::Partial;
                    coverage_issues.push(CoverageIssue {
                        code: CoverageIssueCode::UnsupportedConstruct,
                        kind: CoverageIssueKind::KnownUnsupportedSyntax,
                        severity: DiagnosticSeverity::Warning,
                        span: Some(span),
                    });
                    break;
                }
                "INTERPOLATED_STRING"
                | "HASH"
                | "UNSUPPORTED_RESERVED_KEYWORD"
                | "UNSUPPORTED_IDENTIFIER_ESCAPE" => {
                    coverage_issues.push(CoverageIssue {
                        code: CoverageIssueCode::UnsupportedConstruct,
                        kind: CoverageIssueKind::KnownUnsupportedSyntax,
                        severity: DiagnosticSeverity::Warning,
                        span: Some(span),
                    });
                }
                _ => {}
            }
        }

        LexReport {
            source,
            status,
            tokens,
            diagnostics,
            coverage_issues,
        }
    }

    /// Parse only after a complete lexical pass and publish a root only on strict full-buffer success.
    ///
    /// Parser-observer events from a failed parse are deliberately discarded as a tree; the
    /// independent lexical token prefix remains available in `ParseReport::lex`.
    pub fn parse<'source>(&self, source: &'source str) -> ParseReport<'source> {
        let lex = self.lex(source);
        if lex.status == LexStatus::Partial {
            return ParseReport {
                source,
                status: ParseStatus::NotAttempted,
                root: None,
                coverage_issues: lex.coverage_issues.clone(),
                lex,
                diagnostics: Vec::new(),
            };
        }

        let mut token_source = TriviaFilteringSource::new(source, &self.scanner);
        let token_spans = lex.tokens.iter().map(|token| token.span).collect();
        let token_lookup = lex
            .tokens
            .iter()
            .enumerate()
            .filter(|(_, token)| token.class != TokenClass::Trivia)
            .map(|(index, token)| ((token.terminal.clone(), token.span), index))
            .collect::<HashMap<_, _>>();
        let mut builder = TreeBuilder::new(token_lookup, token_spans);
        let parse_result = self.parser.parse_observed(&mut token_source, &mut builder);

        if let Err(failure) = parse_result {
            let diagnostic = parse_diagnostic(&failure);
            let mut coverage_issues = lex.coverage_issues.clone();
            if is_subset_mismatch_failure(&failure.kind) {
                coverage_issues.push(CoverageIssue {
                    code: CoverageIssueCode::SubsetMismatch,
                    kind: CoverageIssueKind::SubsetMismatch,
                    severity: DiagnosticSeverity::Information,
                    span: diagnostic.span,
                });
            }
            return ParseReport {
                source,
                status: ParseStatus::NotAccepted,
                root: None,
                lex,
                diagnostics: vec![diagnostic],
                coverage_issues,
            };
        }

        let expected_significant = lex
            .tokens
            .iter()
            .filter(|token| token.class != TokenClass::Trivia)
            .count();
        let tree = builder.finish(expected_significant);
        match tree {
            Some(root) if root.kind == "CompilationUnit" => ParseReport {
                source,
                status: ParseStatus::AcceptedSubset,
                root: Some(root),
                coverage_issues: lex.coverage_issues.clone(),
                lex,
                diagnostics: Vec::new(),
            },
            _ => ParseReport {
                source,
                status: ParseStatus::NotAccepted,
                root: None,
                coverage_issues: lex.coverage_issues.clone(),
                lex,
                diagnostics: vec![internal_parse_diagnostic(
                    None,
                    "accepted parser events did not form one complete CompilationUnit projection",
                )],
            },
        }
    }

    /// Return component-kind captures in source traversal order.
    ///
    /// `occurrence` is a local ordinal for this report and is invalidated by any source edit.
    pub fn component_captures(
        &self,
        report: &ParseReport<'_>,
        component: &str,
    ) -> Vec<ComponentCapture> {
        let Some(root) = report.root.as_ref() else {
            return Vec::new();
        };
        let mut captures = Vec::new();
        collect_component_captures(root, component, &mut captures);
        captures
    }

    /// Collect syntax-only declarations from the observed component/reduction tree.
    pub fn outline_symbols(&self, report: &ParseReport<'_>) -> Vec<OutlineSymbol> {
        let Some(root) = report.root.as_ref() else {
            return Vec::new();
        };
        let mut symbols = Vec::new();
        collect_symbols(root, report.source, &mut symbols);
        symbols.sort_by_key(|symbol| symbol.span.start);
        symbols
    }

    /// Return foldable source spans for namespace/type/property/block components.
    pub fn folding_ranges(&self, report: &ParseReport<'_>) -> Vec<FoldingRange> {
        let Some(root) = report.root.as_ref() else {
            return Vec::new();
        };
        let mut ranges = Vec::new();
        collect_folding_ranges(root, report.source, &mut ranges);
        ranges.sort_by_key(|range| (range.span.start, range.span.end));
        ranges
    }

    /// Find the smallest observed syntax component containing a UTF-8 byte offset.
    ///
    /// This is syntactic navigation only; it does not resolve a declaration target.
    pub fn navigate_syntax(
        &self,
        report: &ParseReport<'_>,
        byte_offset: usize,
    ) -> Option<NavigationTarget> {
        let root = report.root.as_ref()?;
        let mut best = None;
        find_smallest_node(root, byte_offset, &mut best);
        best
    }

    /// Propose the bounded target-typed-`new` rule from parsed local declarations only.
    pub fn modernization_candidates<'source>(
        &self,
        report: &ParseReport<'source>,
    ) -> Vec<TransformationCandidate<'source>> {
        let Some(root) = report.root.as_ref() else {
            return Vec::new();
        };
        let mut candidates = Vec::new();
        collect_target_typed_new(root, report, &mut candidates);
        candidates.sort_by_key(|candidate| candidate.edit.start);
        candidates
    }

    /// Apply syntax-only candidates to their exact source snapshot as a preview.
    pub fn modernize(&self, source: &str) -> RewriteResult {
        let report = self.parse(source);
        let candidates = self.modernization_candidates(&report);
        let edits = candidates
            .into_iter()
            .map(|candidate| candidate.edit)
            .collect::<Vec<_>>();
        let mut rewritten = source.to_owned();
        for edit in edits.iter().rev() {
            rewritten.replace_range(edit.start..edit.end, &edit.replacement);
        }
        RewriteResult {
            source: rewritten,
            edits,
        }
    }
}

/// Preserve the historic one-call rewrite API while routing it through the shared parser.
pub fn modernize(source: &str) -> Result<RewriteResult, String> {
    Ok(CSharpFrontend::new()?.modernize(source))
}

fn token_class(terminal: &str) -> TokenClass {
    match terminal {
        "WHITESPACE" | "LINE_COMMENT" | "BLOCK_COMMENT" => TokenClass::Trivia,
        "INTERPOLATED_STRING"
        | "RAW_STRING_UNSUPPORTED"
        | "HASH"
        | "UNSUPPORTED_RESERVED_KEYWORD"
        | "UNSUPPORTED_IDENTIFIER_ESCAPE" => TokenClass::Unsupported,
        _ => TokenClass::Significant,
    }
}

fn internal_lex_diagnostic(span: Option<ByteSpan>, message: &str) -> Diagnostic {
    Diagnostic {
        phase: DiagnosticPhase::Lex,
        code: DiagnosticCode::LexicalFailure,
        kind: DiagnosticKind::Internal,
        severity: DiagnosticSeverity::Error,
        outcome: DiagnosticOutcome::Partial,
        span,
        expected_terminals: Vec::new(),
        message: message.to_owned(),
    }
}

// Only ordinary grammar rejection is evidence about subset coverage; internal/parser-source
// failures say nothing about whether the source belongs to the documented syntax subset.
fn is_subset_mismatch_failure(kind: &ParseFailureKind) -> bool {
    matches!(
        kind,
        ParseFailureKind::UnexpectedToken | ParseFailureKind::EarlyEof
    )
}

fn parse_diagnostic(failure: &ParseFailure) -> Diagnostic {
    let (code, kind, severity, message) = match &failure.kind {
        ParseFailureKind::UnexpectedToken => (
            DiagnosticCode::ParseUnexpectedToken,
            DiagnosticKind::UnexpectedToken,
            DiagnosticSeverity::Warning,
            "input token is not accepted by the C# subset",
        ),
        ParseFailureKind::EarlyEof => (
            DiagnosticCode::ParseEarlyEof,
            DiagnosticKind::EarlyEof,
            DiagnosticSeverity::Warning,
            "input ended before the C# subset grammar was complete",
        ),
        ParseFailureKind::LexicalFailure => (
            DiagnosticCode::LexicalFailure,
            DiagnosticKind::LexicalFailure,
            DiagnosticSeverity::Warning,
            "parser token source stopped before end-of-input",
        ),
        ParseFailureKind::Conflict => (
            DiagnosticCode::ParseConflict,
            DiagnosticKind::ParserConflict,
            DiagnosticSeverity::Error,
            "generated parser could not select one action",
        ),
        ParseFailureKind::Internal(_) => (
            DiagnosticCode::ParseInternal,
            DiagnosticKind::Internal,
            DiagnosticSeverity::Error,
            "generated parser encountered an internal failure",
        ),
    };
    Diagnostic {
        phase: DiagnosticPhase::Parse,
        code,
        kind,
        severity,
        outcome: DiagnosticOutcome::NotAccepted,
        span: failure.span.map(Into::into),
        expected_terminals: failure.expected.clone(),
        message: if failure.expected.is_empty() {
            message.to_owned()
        } else {
            format!("{message}; expected {}", failure.expected.join(", "))
        },
    }
}

fn internal_parse_diagnostic(span: Option<ByteSpan>, message: &str) -> Diagnostic {
    Diagnostic {
        phase: DiagnosticPhase::Parse,
        code: DiagnosticCode::ParseInternal,
        kind: DiagnosticKind::Internal,
        severity: DiagnosticSeverity::Error,
        outcome: DiagnosticOutcome::NotAccepted,
        span,
        expected_terminals: Vec::new(),
        message: message.to_owned(),
    }
}

/// A parser-facing scanner which consumes trivia internally but leaves it in `LexReport`.
struct TriviaFilteringSource<'scanner> {
    scanner: RefCell<GlobalScanner<'scanner>>,
}

impl<'scanner> TriviaFilteringSource<'scanner> {
    fn new(source: &'scanner str, plan: &'scanner GlobalScannerPlan) -> Self {
        Self {
            scanner: RefCell::new(GlobalScanner::new(source, plan)),
        }
    }

    fn peek_significant(&self) -> Option<TerminalSymbol> {
        let mut scanner = self.scanner.borrow_mut();
        loop {
            let terminal = scanner.peek()?;
            if matches!(
                terminal.name(),
                "WHITESPACE" | "LINE_COMMENT" | "BLOCK_COMMENT"
            ) {
                scanner.bump();
            } else {
                return Some(terminal);
            }
        }
    }
}

impl TokenSource for TriviaFilteringSource<'_> {
    fn peek(&self) -> Option<TerminalSymbol> {
        self.peek_significant()
    }

    fn bump(&mut self) {
        let _ = self.peek_significant();
        self.scanner.get_mut().bump();
    }

    fn token_span(&self) -> Option<TargetSpan> {
        let _ = self.peek_significant();
        self.scanner.borrow().token_span()
    }

    fn eof_location(&self) -> Option<TargetSpan> {
        let _ = self.peek_significant();
        self.scanner.borrow().eof_location()
    }

    fn no_token_cause(&self) -> NoTokenCause {
        let _ = self.peek_significant();
        self.scanner.borrow().no_token_cause()
    }
}

struct TreeBuilder {
    token_lookup: HashMap<(String, ByteSpan), usize>,
    token_spans: Vec<ByteSpan>,
    observed_terminals: usize,
    malformed: bool,
    accepted: bool,
    stack: Vec<SyntaxElement>,
}

impl TreeBuilder {
    fn new(token_lookup: HashMap<(String, ByteSpan), usize>, token_spans: Vec<ByteSpan>) -> Self {
        Self {
            token_lookup,
            token_spans,
            observed_terminals: 0,
            malformed: false,
            accepted: false,
            stack: Vec::new(),
        }
    }

    fn finish(self, expected_significant: usize) -> Option<SyntaxNode> {
        if self.malformed
            || !self.accepted
            || self.stack.len() != 1
            || self.observed_terminals != expected_significant
        {
            return None;
        }
        match self.stack.into_iter().next()? {
            SyntaxElement::Node(node) => Some(*node),
            SyntaxElement::Token(_) => None,
        }
    }
}

impl SourceParseObserver for TreeBuilder {
    fn on_event(&mut self, event: SourceParseEvent<'_>) {
        match event {
            SourceParseEvent::TerminalRead {
                terminal,
                span: Some(span),
            } => {
                let span = ByteSpan::from(span);
                let Some(index) = self.token_lookup.get(&(terminal.to_owned(), span)).copied()
                else {
                    self.malformed = true;
                    return;
                };
                self.observed_terminals += 1;
                self.stack.push(SyntaxElement::Token(index));
            }
            SourceParseEvent::TerminalRead { span: None, .. } => self.malformed = true,
            SourceParseEvent::ComponentReduced { component, arity } => {
                if arity > self.stack.len() {
                    self.malformed = true;
                    return;
                }
                let children = self.stack.split_off(self.stack.len() - arity);
                let span = child_extent(&children, &self.token_spans);
                self.stack.push(SyntaxElement::Node(Box::new(SyntaxNode {
                    kind: component.to_owned(),
                    span,
                    children,
                })));
            }
            SourceParseEvent::Accepted => self.accepted = true,
            SourceParseEvent::Failed { .. } => self.malformed = true,
        }
    }
}

fn child_extent(children: &[SyntaxElement], token_spans: &[ByteSpan]) -> Option<ByteSpan> {
    children
        .iter()
        .filter_map(|element| match element {
            SyntaxElement::Node(node) => node.span,
            SyntaxElement::Token(index) => token_spans.get(*index).copied(),
        })
        .reduce(|hull, span| ByteSpan {
            start: hull.start.min(span.start),
            end: hull.end.max(span.end),
        })
}

fn collect_component_captures(
    node: &SyntaxNode,
    component: &str,
    output: &mut Vec<ComponentCapture>,
) {
    if node.kind == component {
        output.push(ComponentCapture {
            component: component.to_owned(),
            occurrence: output.len(),
            span: node.span,
        });
    }
    for child in &node.children {
        if let SyntaxElement::Node(child) = child {
            collect_component_captures(child, component, output);
        }
    }
}

fn direct_node<'node>(node: &'node SyntaxNode, kind: &str) -> Option<&'node SyntaxNode> {
    node.children.iter().find_map(|child| match child {
        SyntaxElement::Node(child) if child.kind == kind => Some(child.as_ref()),
        _ => None,
    })
}

fn node_text<'source>(node: &SyntaxNode, source: &'source str) -> Option<&'source str> {
    let span = node.span?;
    source.get(span.start..span.end)
}

fn collect_symbols(node: &SyntaxNode, source: &str, output: &mut Vec<OutlineSymbol>) {
    match node.kind.as_str() {
        "NamespaceDeclaration" | "FileScopedNamespace" => {
            if let Some(name) = direct_node(node, "QualifiedName") {
                push_symbol(SymbolKind::Namespace, name, node, source, output);
            }
        }
        "TypeDeclaration" => {
            if let Some(name) = direct_node(node, "IdentifierName") {
                push_symbol(SymbolKind::Type, name, node, source, output);
            }
        }
        "TypedMember" => {
            let kind = direct_node(node, "TypedMemberTail").and_then(|tail| {
                tail.children.iter().find_map(|child| match child {
                    SyntaxElement::Node(child) => match child.kind.as_str() {
                        "FieldDeclaration" => Some(SymbolKind::Field),
                        "PropertyDeclaration" => Some(SymbolKind::Property),
                        "MethodDeclaration" => Some(SymbolKind::Method),
                        _ => None,
                    },
                    _ => None,
                })
            });
            if let (Some(kind), Some(name)) = (kind, direct_node(node, "IdentifierName")) {
                push_symbol(kind, name, node, source, output);
            }
        }
        "VoidMethodDeclaration" => {
            if let Some(name) = direct_node(node, "IdentifierName") {
                push_symbol(SymbolKind::Method, name, node, source, output);
            }
        }
        _ => {}
    }
    for child in &node.children {
        if let SyntaxElement::Node(child) = child {
            collect_symbols(child, source, output);
        }
    }
}

fn push_symbol(
    kind: SymbolKind,
    name_node: &SyntaxNode,
    owner: &SyntaxNode,
    source: &str,
    output: &mut Vec<OutlineSymbol>,
) {
    let (Some(name), Some(name_span), Some(span)) =
        (node_text(name_node, source), name_node.span, owner.span)
    else {
        return;
    };
    output.push(OutlineSymbol {
        kind,
        name: name.to_owned(),
        name_span,
        span,
    });
}

fn contains_csharp_line_terminator(text: &str) -> bool {
    text.chars().any(|character| {
        matches!(
            character,
            '\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}'
        )
    })
}

fn collect_folding_ranges(node: &SyntaxNode, source: &str, output: &mut Vec<FoldingRange>) {
    let foldable = matches!(
        node.kind.as_str(),
        "NamespaceDeclaration"
            | "FileScopedNamespace"
            | "TypeDeclaration"
            | "PropertyDeclaration"
            | "Block"
    );
    if foldable {
        if let Some(span) = node.span {
            if source
                .get(span.start..span.end)
                .is_some_and(contains_csharp_line_terminator)
            {
                output.push(FoldingRange {
                    kind: node.kind.clone(),
                    span,
                });
            }
        }
    }
    for child in &node.children {
        if let SyntaxElement::Node(child) = child {
            collect_folding_ranges(child, source, output);
        }
    }
}

fn find_smallest_node(node: &SyntaxNode, offset: usize, best: &mut Option<NavigationTarget>) {
    if let Some(span) = node.span.filter(|span| span.contains(offset)) {
        if best
            .as_ref()
            .is_none_or(|current| span.end - span.start <= current.span.end - current.span.start)
        {
            *best = Some(NavigationTarget {
                component: node.kind.clone(),
                span,
            });
        }
        for child in &node.children {
            if let SyntaxElement::Node(child) = child {
                find_smallest_node(child, offset, best);
            }
        }
    }
}

fn collect_target_typed_new<'source>(
    node: &SyntaxNode,
    report: &ParseReport<'source>,
    output: &mut Vec<TransformationCandidate<'source>>,
) {
    if node.kind == "LocalVariableDeclaration" {
        if let Some(type_node) = direct_node(node, "TypeName") {
            if let Some(declared_type) = node_text(type_node, report.source) {
                for child in &node.children {
                    let SyntaxElement::Node(declarator) = child else {
                        continue;
                    };
                    if declarator.kind != "VariableDeclarator" {
                        continue;
                    }
                    let Some(name_node) = direct_node(declarator, "IdentifierName") else {
                        continue;
                    };
                    let Some(initializer) = direct_node(declarator, "Expression") else {
                        continue;
                    };
                    let Some(object_creation) = unwrap_object_creation(initializer) else {
                        continue;
                    };
                    if object_creation.children.iter().any(|child| {
                        matches!(child, SyntaxElement::Node(node) if node.kind == "ObjectInitializer")
                    }) {
                        continue;
                    }
                    let Some(constructed_type_node) = direct_node(object_creation, "TypeName")
                    else {
                        continue;
                    };
                    let Some(constructed_type) = node_text(constructed_type_node, report.source)
                    else {
                        continue;
                    };
                    let Some(finding_span) = object_creation.span else {
                        continue;
                    };
                    if !is_simple_ascii_identifier(declared_type)
                        || declared_type == "var"
                        || declared_type != constructed_type
                        || !is_simple_ascii_identifier(constructed_type)
                        || has_comment_in(report, finding_span)
                        || has_arguments(object_creation)
                    {
                        continue;
                    }
                    let Some(name_span) = name_node.span else {
                        continue;
                    };
                    output.push(TransformationCandidate {
                        rule: "target_typed_new",
                        code: "csharp.modernize.target_typed_new",
                        finding_span,
                        captures: vec![
                            NamedCapture {
                                name: "declared_type",
                                span: type_node.span.expect("captured type node has span"),
                            },
                            NamedCapture {
                                name: "variable_name",
                                span: name_span,
                            },
                            NamedCapture {
                                name: "constructed_type",
                                span: constructed_type_node.span.expect("constructed type has span"),
                            },
                            NamedCapture {
                                name: "constructor_expression",
                                span: finding_span,
                            },
                        ],
                        edit: Edit {
                            start: finding_span.start,
                            end: finding_span.end,
                            replacement: "new()".to_owned(),
                        },
                        evidence: CandidateEvidence::SyntacticPatternOnly,
                        rationale: "A parsed local declaration and object-creation expression use the same simple type spelling and an empty argument list; semantic type identity was not resolved.".to_owned(),
                        source: report.source,
                    });
                }
            }
        }
    }
    for child in &node.children {
        if let SyntaxElement::Node(child) = child {
            collect_target_typed_new(child, report, output);
        }
    }
}

fn unwrap_object_creation<'node>(mut node: &'node SyntaxNode) -> Option<&'node SyntaxNode> {
    loop {
        if node.kind == "ObjectCreationExpression" {
            return Some(node);
        }
        if node.children.len() != 1 {
            return None;
        }
        match &node.children[0] {
            SyntaxElement::Node(child) => node = child,
            SyntaxElement::Token(_) => return None,
        }
    }
}

fn is_simple_ascii_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(chars.next(), Some('A'..='Z' | 'a'..='z' | '_'))
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn has_comment_in(report: &ParseReport<'_>, span: ByteSpan) -> bool {
    report.lex.tokens.iter().any(|token| {
        matches!(token.terminal.as_str(), "LINE_COMMENT" | "BLOCK_COMMENT")
            && token.span.start >= span.start
            && token.span.end <= span.end
    })
}

fn has_arguments(object_creation: &SyntaxNode) -> bool {
    direct_node(object_creation, "ArgumentList").is_some_and(|arguments| {
        arguments.children.iter().any(
            |child| matches!(child, SyntaxElement::Node(node) if node.kind == "ArgumentSequence"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{
        modernize, CSharpFrontend, LexStatus, ParseStatus, TokenClass, TriviaFilteringSource,
    };
    use pyglot::parser::{ParserBuildError, ParserConflictKind, ParserPlan, UnsupportedGrammar};

    /// Shared immutable preparation: the C# subset plan build dominates this
    /// crate's test cost, and every query below is read-only against it.
    fn frontend() -> &'static CSharpFrontend {
        static FRONTEND: std::sync::OnceLock<CSharpFrontend> = std::sync::OnceLock::new();
        FRONTEND
            .get_or_init(|| CSharpFrontend::new().expect("authored scanner and grammar compile"))
    }

    #[test]
    fn scanner_emits_source_slices_and_trivia_with_utf8_byte_spans() {
        let source = "// λ\nWidget x = new Widget();";
        let report = frontend().lex(source);
        assert_eq!(report.status, LexStatus::Complete);
        assert!(report
            .tokens
            .iter()
            .any(|token| token.class == TokenClass::Trivia));
        for token in &report.tokens {
            assert_eq!(
                source.get(token.span.start..token.span.end),
                Some(token.lexeme),
                "{} span must select its exact source slice",
                token.terminal
            );
        }
        let new_token = report
            .tokens
            .iter()
            .find(|token| token.terminal == "NEW")
            .unwrap();
        assert_eq!(new_token.span.start, source.find("new").unwrap());
    }

    #[test]
    fn line_comments_stop_at_all_csharp_line_terminators() {
        let frontend = frontend();
        for terminator in ["\r", "\n", "\r\n", "\u{0085}", "\u{2028}", "\u{2029}"] {
            let source = format!("// comment{terminator}int value = 1;");
            let report = frontend.parse(&source);
            assert_eq!(
                report.status,
                ParseStatus::AcceptedSubset,
                "line separator {terminator:?} must leave following code visible: {:#?}",
                report.diagnostics
            );
            assert_eq!(
                report
                    .lex
                    .tokens
                    .iter()
                    .find(|token| token.terminal == "LINE_COMMENT")
                    .unwrap()
                    .lexeme,
                "// comment"
            );
            let int_token = report
                .lex
                .tokens
                .iter()
                .find(|token| token.terminal == "INT")
                .unwrap();
            assert_eq!(int_token.span.start, source.find("int").unwrap());
        }
    }

    #[test]
    fn folding_ranges_recognize_all_csharp_line_terminators() {
        let frontend = frontend();
        for terminator in ["\r", "\n", "\r\n", "\u{0085}", "\u{2028}", "\u{2029}"] {
            let source = format!("class C {{{terminator} int value;{terminator}}}");
            let report = frontend.parse(&source);
            assert_eq!(report.status, ParseStatus::AcceptedSubset, "{terminator:?}");
            assert!(frontend
                .folding_ranges(&report)
                .iter()
                .any(|range| range.kind == "TypeDeclaration"));
        }
    }

    #[test]
    fn unsupported_reserved_keywords_are_not_reclassified_as_identifiers() {
        let frontend = frontend();
        let omitted_reserved = [
            "as",
            "base",
            "break",
            "case",
            "catch",
            "checked",
            "continue",
            "default",
            "delegate",
            "do",
            "enum",
            "event",
            "explicit",
            "extern",
            "finally",
            "fixed",
            "for",
            "foreach",
            "goto",
            "implicit",
            "in",
            "is",
            "lock",
            "operator",
            "out",
            "params",
            "ref",
            "sizeof",
            "stackalloc",
            "switch",
            "this",
            "throw",
            "try",
            "typeof",
            "unchecked",
            "unsafe",
            "volatile",
        ];
        let source = omitted_reserved.join(" ");
        let lex = frontend.lex(&source);
        assert_eq!(lex.status, LexStatus::Complete);
        let found = lex
            .tokens
            .iter()
            .filter(|token| token.terminal == "UNSUPPORTED_RESERVED_KEYWORD")
            .map(|token| token.lexeme)
            .collect::<Vec<_>>();
        assert_eq!(found, omitted_reserved.to_vec());

        for source in [
            "class C { void M() { goto(1); } }",
            "class C { void M() { goto label; label: return; } }",
        ] {
            let report = frontend.parse(source);
            assert_eq!(report.lex.status, LexStatus::Complete);
            assert_eq!(report.status, ParseStatus::NotAccepted);
            assert!(report.root.is_none());
            assert!(report.lex.tokens.iter().any(|token| {
                token.terminal == "UNSUPPORTED_RESERVED_KEYWORD" && token.lexeme == "goto"
            }));
            assert!(report
                .coverage_issues
                .iter()
                .any(|issue| { issue.kind == super::CoverageIssueKind::KnownUnsupportedSyntax }));
        }

        let escaped = frontend.parse("class C { int @goto; }");
        assert_eq!(escaped.status, ParseStatus::AcceptedSubset);
        assert!(escaped
            .lex
            .tokens
            .iter()
            .any(|token| token.terminal == "IDENTIFIER" && token.lexeme == "@goto"));
    }

    #[test]
    fn every_csharp_reserved_keyword_has_a_non_identifier_terminal() {
        let reserved = [
            ("abstract", "ABSTRACT"),
            ("as", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("base", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("bool", "BOOL"),
            ("break", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("byte", "BYTE"),
            ("case", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("catch", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("char", "CHAR"),
            ("checked", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("class", "CLASS"),
            ("const", "CONST"),
            ("continue", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("decimal", "DECIMAL"),
            ("default", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("delegate", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("do", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("double", "DOUBLE"),
            ("else", "ELSE"),
            ("enum", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("event", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("explicit", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("extern", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("false", "FALSE"),
            ("finally", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("fixed", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("float", "FLOAT"),
            ("for", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("foreach", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("goto", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("if", "IF"),
            ("implicit", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("in", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("int", "INT"),
            ("interface", "INTERFACE"),
            ("internal", "INTERNAL"),
            ("is", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("lock", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("long", "LONG"),
            ("namespace", "NAMESPACE"),
            ("new", "NEW"),
            ("null", "NULL"),
            ("object", "OBJECT"),
            ("operator", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("out", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("override", "OVERRIDE"),
            ("params", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("private", "PRIVATE"),
            ("protected", "PROTECTED"),
            ("public", "PUBLIC"),
            ("readonly", "READONLY"),
            ("ref", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("return", "RETURN"),
            ("sbyte", "SBYTE"),
            ("sealed", "SEALED"),
            ("short", "SHORT"),
            ("sizeof", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("stackalloc", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("static", "STATIC"),
            ("string", "STRING"),
            ("struct", "STRUCT"),
            ("switch", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("this", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("throw", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("true", "TRUE"),
            ("try", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("typeof", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("uint", "UINT"),
            ("ulong", "ULONG"),
            ("unchecked", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("unsafe", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("ushort", "USHORT"),
            ("using", "USING"),
            ("virtual", "VIRTUAL"),
            ("void", "VOID"),
            ("volatile", "UNSUPPORTED_RESERVED_KEYWORD"),
            ("while", "WHILE"),
        ];
        let source = reserved
            .iter()
            .map(|(keyword, _)| *keyword)
            .collect::<Vec<_>>()
            .join(" ");
        let report = frontend().lex(&source);
        assert_eq!(report.status, LexStatus::Complete);
        let found = report
            .tokens
            .iter()
            .filter(|token| token.class != TokenClass::Trivia)
            .map(|token| (token.lexeme, token.terminal.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(found, reserved.to_vec());
    }

    #[test]
    fn quoted_literals_reject_non_csharp_escapes_but_accept_legal_forms() {
        let frontend = frontend();
        for source in [
            r#"class C { string M() { return "\q"; } }"#,
            r#"class C { char M() { return '\q'; } }"#,
        ] {
            let report = frontend.parse(source);
            assert_eq!(report.lex.status, LexStatus::Partial, "{source:?}");
            assert_eq!(report.status, ParseStatus::NotAttempted, "{source:?}");
            assert!(report.root.is_none());
        }

        let legal = frontend
            .parse(r#"class C { string S() { return "\n"; } char C1() { return '\u0061'; } }"#);
        assert_eq!(
            legal.status,
            ParseStatus::AcceptedSubset,
            "{:#?}",
            legal.diagnostics
        );
    }

    #[test]
    fn numeric_suffix_forms_are_bounded_and_invalid_suffixes_are_rejected() {
        let frontend = frontend();
        for (return_type, literal) in [("ulong", "1UL"), ("float", "1.2f"), ("decimal", "1.2m")] {
            let source = format!("class C {{ {return_type} M() {{ return {literal}; }} }}");
            let report = frontend.parse(&source);
            assert_eq!(
                report.status,
                ParseStatus::AcceptedSubset,
                "valid numeric form {literal}: {:#?}",
                report.diagnostics
            );
            assert!(report
                .lex
                .tokens
                .iter()
                .any(|token| token.terminal == "NUMBER" && token.lexeme == literal));
        }

        for literal in ["1uu", "1.2U"] {
            let source = format!("class C {{ decimal M() {{ return {literal}; }} }}");
            let report = frontend.parse(&source);
            assert_eq!(report.lex.status, LexStatus::Complete, "{literal}");
            assert_eq!(report.status, ParseStatus::NotAccepted, "{literal}");
            assert!(report.root.is_none());
            assert!(!report
                .lex
                .tokens
                .iter()
                .any(|token| token.terminal == "NUMBER" && token.lexeme == literal));
        }
    }

    #[test]
    fn unicode_escape_identifiers_are_covered_not_misclassified() {
        let frontend = frontend();
        for source in [r"class C { int \u0061; }", r"class C { int \u0031; }"] {
            let report = frontend.parse(source);
            assert_eq!(report.lex.status, LexStatus::Complete, "{source:?}");
            assert_eq!(report.status, ParseStatus::NotAccepted, "{source:?}");
            assert!(report.root.is_none());
            assert!(report.lex.tokens.iter().any(|token| {
                token.terminal == "UNSUPPORTED_IDENTIFIER_ESCAPE"
                    && (token.lexeme == r"\u0061" || token.lexeme == r"\u0031")
            }));
            assert!(report
                .coverage_issues
                .iter()
                .any(|issue| { issue.kind == super::CoverageIssueKind::KnownUnsupportedSyntax }));
        }
    }

    #[test]
    fn subset_mismatch_coverage_excludes_internal_parser_failures() {
        use super::{is_subset_mismatch_failure, ParseFailureKind};

        assert!(is_subset_mismatch_failure(
            &ParseFailureKind::UnexpectedToken
        ));
        assert!(is_subset_mismatch_failure(&ParseFailureKind::EarlyEof));
        assert!(!is_subset_mismatch_failure(
            &ParseFailureKind::LexicalFailure
        ));
        assert!(!is_subset_mismatch_failure(&ParseFailureKind::Conflict));
        assert!(!is_subset_mismatch_failure(&ParseFailureKind::Internal(
            "projection invariant".to_owned()
        )));
    }

    #[test]
    fn parser_accepts_complete_source_and_exposes_a_component_root() {
        let source = "namespace Demo; class Widget { public int Value { get; set; } public int Twice(int n) { return n * 2; } }";
        let report = frontend().parse(source);
        assert_eq!(
            report.status,
            ParseStatus::AcceptedSubset,
            "{:#?}",
            report.diagnostics
        );
        assert_eq!(
            report.root.as_ref().map(|root| root.kind.as_str()),
            Some("CompilationUnit")
        );
    }

    #[test]
    fn lexical_failure_keeps_prefix_and_never_publishes_a_tree() {
        let source = "class C { int Value; } §";
        let report = frontend().parse(source);
        assert_eq!(report.lex.status, LexStatus::Partial);
        assert_eq!(report.status, ParseStatus::NotAttempted);
        assert!(report.root.is_none());
        assert!(!report.lex.tokens.is_empty());
        assert_eq!(
            report.lex.diagnostics[0].code.as_str(),
            "csharp.lexical_failure"
        );
    }

    #[test]
    fn malformed_subset_parse_has_no_partial_tree_but_keeps_tokens() {
        let source = "namespace Demo; class Widget { public int Value { get; set; }";
        let report = frontend().parse(source);
        assert_eq!(report.lex.status, LexStatus::Complete);
        assert_eq!(report.status, ParseStatus::NotAccepted);
        assert!(report.root.is_none());
        assert!(!report.lex.tokens.is_empty());
        assert_eq!(
            report.coverage_issues.last().unwrap().code.as_str(),
            "csharp.coverage.subset_mismatch"
        );
    }

    #[test]
    fn current_rewrite_is_derived_from_the_parsed_local_declaration() {
        let source = "Widget item = new Widget();";
        assert_eq!(modernize(source).unwrap().source, "Widget item = new();");
    }

    #[test]
    fn shared_realistic_sample_accepts_and_exposes_l3_structure() {
        let source = include_str!("../fixtures/sample.cs");
        let frontend = frontend();
        let report = frontend.parse(source);
        assert_eq!(
            report.status,
            ParseStatus::AcceptedSubset,
            "{:#?}",
            report.diagnostics
        );
        let names = frontend
            .outline_symbols(&report)
            .into_iter()
            .map(|symbol| symbol.name)
            .collect::<Vec<_>>();
        assert!(names.iter().any(|name| name == "Program"));
        assert!(names.iter().any(|name| name == "Create"));
        assert!(names.iter().any(|name| name == "Add"));
        assert!(names.iter().any(|name| name == "Name"));
        assert!(names.iter().any(|name| name == "P"));
        assert!(names.iter().any(|name| name == "Pair"));
        assert!(report
            .lex
            .tokens
            .iter()
            .any(|token| token.terminal == "IDENTIFIER" && token.lexeme == "var"));
        assert!(report
            .lex
            .tokens
            .iter()
            .any(|token| token.terminal == "NUMBER" && token.lexeme == "42"));
        assert!(!frontend.folding_ranges(&report).is_empty());
        let focus = source.find("new Widget()").unwrap();
        assert_eq!(
            frontend.navigate_syntax(&report, focus).unwrap().component,
            "ObjectCreationExpression"
        );
    }

    #[test]
    fn modernization_candidate_has_named_captures_and_preserves_every_other_byte() {
        let source =
            "// λ\r\nnamespace Demo; class Box { void Make() { Widget item = new Widget(); } }\r\n";
        let frontend = frontend();
        let report = frontend.parse(source);
        assert_eq!(
            report.status,
            ParseStatus::AcceptedSubset,
            "{:#?}",
            report.diagnostics
        );
        let candidates = frontend.modernization_candidates(&report);
        assert_eq!(candidates.len(), 1);
        let candidate = &candidates[0];
        assert_eq!(candidate.code, "csharp.modernize.target_typed_new");
        assert_eq!(
            candidate.evidence,
            super::CandidateEvidence::SyntacticPatternOnly
        );
        assert_eq!(
            &source[candidate.finding_span.start..candidate.finding_span.end],
            "new Widget()"
        );
        assert_eq!(
            candidate
                .captures
                .iter()
                .map(|capture| capture.name)
                .collect::<Vec<_>>(),
            [
                "declared_type",
                "variable_name",
                "constructed_type",
                "constructor_expression"
            ]
        );
        let result = frontend.modernize(source);
        assert_eq!(result.source, source.replace("new Widget()", "new()"));
        assert_eq!(result.edits.len(), 1);
        assert_eq!(result.edits[0].span(), candidate.edit.span());
    }

    #[test]
    fn comments_arguments_var_mismatch_and_initializers_are_not_candidates() {
        let source = "class C { void M() { Widget a = new /*keep*/ Widget(); Widget b = new Widget(1); var c = new Widget(); Other d = new Widget(); Widget e = new Widget() { }; } }";
        let frontend = frontend();
        let report = frontend.parse(source);
        assert_eq!(
            report.status,
            ParseStatus::AcceptedSubset,
            "{:#?}",
            report.diagnostics
        );
        assert!(frontend.modernization_candidates(&report).is_empty());
        assert_eq!(frontend.modernize(source).source, source);
    }

    #[test]
    fn nested_expressions_and_control_flow_are_structured() {
        let source = "class C { int M(int x) { int y = (x + 1) * (x - 2); if (y > 0) { return y; } else { return 0; } } }";
        let frontend = frontend();
        let report = frontend.parse(source);
        assert_eq!(
            report.status,
            ParseStatus::AcceptedSubset,
            "{:#?}",
            report.diagnostics
        );
        assert!(!frontend
            .component_captures(&report, "IfStatement")
            .is_empty());
        assert!(!frontend
            .component_captures(&report, "MultiplicativeExpression")
            .is_empty());
        assert!(!frontend
            .component_captures(&report, "AdditiveExpression")
            .is_empty());
    }

    #[test]
    fn known_unsupported_regions_and_subset_mismatches_are_not_invalidity_claims() {
        let interpolation = frontend().parse("class C { string M() { return $\"{Build()}\"; } }");
        assert_eq!(interpolation.lex.status, LexStatus::Complete);
        assert_eq!(interpolation.status, ParseStatus::NotAccepted);
        assert!(interpolation.root.is_none());
        assert!(interpolation
            .coverage_issues
            .iter()
            .any(|issue| { issue.kind == super::CoverageIssueKind::KnownUnsupportedSyntax }));

        let raw = frontend().parse("class C { string M() { return \"\"\"raw\"\"\"; } }");
        assert_eq!(raw.lex.status, LexStatus::Partial);
        assert_eq!(raw.status, ParseStatus::NotAttempted);
        assert!(raw.root.is_none());
        assert!(raw
            .coverage_issues
            .iter()
            .any(|issue| { issue.kind == super::CoverageIssueKind::KnownUnsupportedSyntax }));

        let generic = frontend().parse("class C { List<int> values; }");
        assert_eq!(generic.status, ParseStatus::NotAccepted);
        assert!(generic.root.is_none());
        assert!(generic
            .coverage_issues
            .iter()
            .any(|issue| { issue.kind == super::CoverageIssueKind::SubsetMismatch }));

        // `get` is contextual in C#: this subset currently treats its explicit
        // terminal as reserved in identifier positions, so report coverage only.
        let contextual_name = frontend().parse("class C { int get; }");
        assert_eq!(contextual_name.status, ParseStatus::NotAccepted);
        assert!(contextual_name.root.is_none());
        assert!(contextual_name
            .coverage_issues
            .iter()
            .any(|issue| { issue.kind == super::CoverageIssueKind::SubsetMismatch }));
    }

    #[test]
    fn unicode_and_escaped_identifiers_remain_exact_scanner_tokens() {
        let source = "class Δ { int café; int @class; }";
        let report = frontend().parse(source);
        assert_eq!(
            report.status,
            ParseStatus::AcceptedSubset,
            "{:#?}",
            report.diagnostics
        );
        let cafe = report
            .lex
            .tokens
            .iter()
            .find(|token| token.lexeme == "café")
            .unwrap();
        assert_eq!(&source[cafe.span.start..cafe.span.end], "café");
        assert_eq!(cafe.span.end - cafe.span.start, "café".len());
        assert!(report
            .lex
            .tokens
            .iter()
            .any(|token| token.lexeme == "@class"));
    }

    #[test]
    fn member_prefix_conflict_is_a_generator_result_not_an_ambiguity_classification() {
        let error = match ParserPlan::build(include_str!(
            "../tests/fixtures/generator/unfactored-member.pyglot"
        )) {
            Err(error) => error,
            Ok(_) => panic!("unfactored member grammar unexpectedly built"),
        };
        match error {
            ParserBuildError::Conflict { diagnostics } => {
                assert!(diagnostics.iter().any(|diagnostic| {
                    diagnostic.kind == ParserConflictKind::ShiftReduce
                        && diagnostic.lookahead == "IDENTIFIER"
                        && diagnostic.symbol.as_deref() == Some("IDENTIFIER")
                }));
            }
            other => panic!("expected the captured parser conflict, got {other:?}"),
        }

        let parser = ParserPlan::build(include_str!(
            "../tests/fixtures/generator/factored-member.pyglot"
        ))
        .expect("left-factored equivalent member grammar is executable");
        let frontend = frontend();
        let source = "class C { int value; int M(int p) { } int P { get; set; } }";
        let mut tokens = TriviaFilteringSource::new(source, &frontend.scanner);
        assert!(parser.parse(&mut tokens).is_ok());
    }

    #[test]
    fn optional_trailing_separator_failure_has_a_working_equivalent_formulation() {
        let error = match ParserPlan::build(include_str!(
            "../tests/fixtures/generator/trailing-optional.pyglot"
        )) {
            Err(error) => error,
            Ok(_) => panic!("optional trailing-separator grammar unexpectedly built"),
        };
        assert!(matches!(
            error,
            ParserBuildError::Unsupported(UnsupportedGrammar::RequiresDeterminization { ref rule, .. })
                if rule == "InitializerSequence"
        ));

        let parser = ParserPlan::build(include_str!(
            "../tests/fixtures/generator/trailing-right-recursive.pyglot"
        ))
        .expect("right-recursive optional-comma formulation builds");
        let frontend = frontend();
        for source in ["a", "a,b", "a,b,"] {
            let mut tokens = super::GlobalScanner::new(source, &frontend.scanner);
            assert!(
                parser.parse(&mut tokens).is_ok(),
                "should accept {source:?}"
            );
        }
        let mut invalid = super::GlobalScanner::new("a,,", &frontend.scanner);
        assert!(parser.parse(&mut invalid).is_err());
    }
}
