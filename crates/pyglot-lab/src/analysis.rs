//! Shared in-process analysis for authored grammar, lexer, and full target-buffer sources.
//!
//! Byte spans use UTF-8 offsets into the exact supplied strings. The cache owns the generated
//! plans because they are non-cloneable; editors must reconfigure on source changes and must not
//! parse an invalid current definition using a retained last-good plan. Structure output is only
//! a component-collapsed projection of parser events, not a concrete syntax tree.

use std::collections::HashMap;
use std::time::Instant;

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexError};
use pyglot::parser::{
    ParseFailure, ParseFailureKind, ParserBuildError, ParserConflictKind, ParserPlan,
    SourceParseEvent, SourceParseObserver, UnsupportedGrammar,
};
use pyglot::pilot::token::TargetSpan;
use pyglot::pilot::types::{NoTokenCause, TokenSource};
use pyglot::structural::{StructuralPlan, StructuralSchema};
use pyglot::syntax::lexer as lexer_source;
use serde::Serialize;

/// Half-open UTF-8 byte range in the exact source string passed to the analysis API.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, Hash)]
pub struct ByteSpan {
    /// Inclusive start offset, measured in bytes.
    pub start: usize,
    /// Exclusive end offset, measured in bytes.
    pub end: usize,
}

impl From<TargetSpan> for ByteSpan {
    fn from(span: TargetSpan) -> Self {
        Self {
            start: span.start,
            end: span.end,
        }
    }
}

/// Normalized diagnostic from grammar generation, scanner generation, or target parsing.
#[derive(Clone, Debug, Serialize)]
pub struct AnalysisDiagnostic {
    /// Stable category suitable for protocol codes and filtering.
    pub category: String,
    /// Human-readable description; underlying parser debug output is not exposed as the category.
    pub message: String,
    /// Exact source range when Pyglot provides one; `None` is retained for locationless conflicts.
    pub span: Option<ByteSpan>,
}

/// One terminal consumed by the parser observer, including partial parses.
#[derive(Clone, Debug, Serialize)]
pub struct TokenView {
    /// Terminal name emitted by the generated scanner/parser.
    pub terminal: String,
    /// Exact UTF-8 source slice when a span is available.
    pub lexeme: String,
    /// Source byte range; unavailable spans remain absent rather than being inferred.
    pub span: Option<ByteSpan>,
    /// Component ancestry from the parser event projection, root to immediate parent.
    /// Lexical tokens not consumed by the parser have an empty path.
    pub component_path: Vec<String>,
}

/// Event-derived structure projection; components are collapsed and grammar occurrences are not represented.
#[derive(Clone, Debug, Serialize)]
pub struct StructureNode {
    /// Either `terminal` or `component` from the observed reduction stream.
    pub kind: &'static str,
    /// Terminal or component label supplied by Pyglot's parser events.
    pub name: String,
    /// Extent of observed terminal descendants, not an inferred grammar-node range.
    pub span: Option<ByteSpan>,
    /// Nested terminal/component reductions in source-observation order.
    pub children: Vec<StructureNode>,
}

/// Outcome and cache counters for configuring one authored language revision.
#[derive(Clone, Debug, Serialize)]
pub struct ConfigureReport {
    /// Caller-provided language key.
    pub language: String,
    /// Monotonic revision of the current pair of authored source strings.
    pub definition_revision: u64,
    /// Revision of the active generated plan, absent when the current definition is invalid.
    pub plan_revision: Option<u64>,
    /// Revision retained only for exact restoration; it is never used for invalid current input.
    pub last_good_revision: Option<u64>,
    /// Whether this configure call reused an identical cached source pair.
    pub reused_plan: bool,
    /// Whether the current definition has a usable parser and scanner plan.
    pub ready: bool,
    /// Number of definition compilations for this language.
    pub builds: u64,
    /// Number of identical-source or exact-restoration cache hits for this language.
    pub cache_hits: u64,
    /// Most recent generation time in microseconds; excludes target parsing.
    pub build_micros: u128,
    /// Generation diagnostics; spans remain absent where Pyglot provides no coordinates.
    pub diagnostics: Vec<AnalysisDiagnostic>,
}

/// Full-buffer parse evidence for one input under the current valid definition revision.
#[derive(Clone, Debug, Serialize)]
pub struct InspectionReport {
    /// Language key whose current definition was used.
    pub language: String,
    /// Current authored-source revision; may differ from the active plan during invalid edits.
    pub definition_revision: u64,
    /// Active plan revision; absent if the current definition is invalid or unknown.
    pub plan_revision: Option<u64>,
    /// Whether the current definition has a usable generated plan.
    pub ready: bool,
    /// Whether the complete input was accepted by the parser.
    pub accepted: bool,
    /// Whether parser events contain partial evidence for a rejected input.
    pub partial: bool,
    /// Full-buffer parser time in microseconds; excludes the separate full lexical pass.
    pub parse_micros: u128,
    /// Full-buffer scanner time in microseconds; zero when no current-source scanner is available.
    pub scan_micros: u128,
    /// Consumed terminals, including partial tokens on parse failure, with component ancestry.
    pub tokens: Vec<TokenView>,
    /// Every scanner token up to end-of-input or the first lexical failure.
    pub lexical_tokens: Vec<TokenView>,
    /// Lexical errors from the full scan, including errors beyond a parser stop point.
    pub lexical_diagnostics: Vec<AnalysisDiagnostic>,
    /// Component-collapsed event projection, not a concrete syntax tree.
    pub structure: Vec<StructureNode>,
    /// Human-readable terminal/reduction event trace.
    pub events: Vec<String>,
    /// Parse or definition-availability diagnostics.
    pub diagnostics: Vec<AnalysisDiagnostic>,
}

struct CompiledLanguage {
    grammar_source: String,
    lexer_source: String,
    plan_revision: u64,
    parser: ParserPlan,
    scanner: GlobalScannerPlan,
    structural_schema: Option<StructuralSchema>,
}

struct CompiledScanner {
    lexer_source: String,
    plan: GlobalScannerPlan,
}

struct CompileFailure {
    diagnostics: Vec<AnalysisDiagnostic>,
    scanner_for_highlighting: Option<Box<GlobalScannerPlan>>,
}

struct LanguageEntry {
    definition_revision: u64,
    grammar_source: String,
    lexer_source: String,
    current: Option<CompiledLanguage>,
    last_good: Option<CompiledLanguage>,
    scanner_only: Option<CompiledScanner>,
    diagnostics: Vec<AnalysisDiagnostic>,
    builds: u64,
    cache_hits: u64,
    build_micros: u128,
}

/// Owns non-cloneable generated plans per language and reuses them across input buffers.
///
/// Call [`configure`](Self::configure) whenever either authored source changes, then call
/// [`inspect`](Self::inspect) with complete target-buffer text. An invalid current definition
/// disables parsing instead of falling back to a last-good plan; exact source restoration may
/// reuse the cached plan associated with that same definition.
#[derive(Default)]
pub struct DefinitionCache {
    next_revision: u64,
    languages: HashMap<String, LanguageEntry>,
}

impl DefinitionCache {
    /// Compile or reuse plans for the supplied complete grammar and lexer source strings.
    ///
    /// Each changed pair advances the definition revision. A failed generation removes the
    /// current plan while retaining one last-good plan solely for an exact-source restoration.
    /// The report distinguishes that state and includes source coordinates only when Pyglot
    /// supplies them. Plan values are retained in this cache because they are not cloneable.
    pub fn configure(
        &mut self,
        language: &str,
        grammar_source: &str,
        lexer_source: &str,
    ) -> ConfigureReport {
        if let Some(entry) = self.languages.get(language) {
            if entry.grammar_source == grammar_source && entry.lexer_source == lexer_source {
                let entry = self.languages.get_mut(language).expect("entry was found");
                entry.cache_hits += 1;
                return configure_report(language, entry, true);
            }
        }

        let can_restore_last_good = self.languages.get(language).is_some_and(|entry| {
            entry.last_good.as_ref().is_some_and(|plan| {
                plan.grammar_source == grammar_source && plan.lexer_source == lexer_source
            })
        });
        if can_restore_last_good {
            self.next_revision += 1;
            let revision = self.next_revision;
            let entry = self.languages.get_mut(language).expect("entry was found");
            entry.definition_revision = revision;
            entry.grammar_source = grammar_source.to_owned();
            entry.lexer_source = lexer_source.to_owned();
            entry.current = entry.last_good.take();
            entry.scanner_only = None;
            entry.cache_hits += 1;
            entry.build_micros = 0;
            entry.diagnostics.clear();
            return configure_report(language, entry, true);
        }

        self.next_revision += 1;
        let definition_revision = self.next_revision;
        let started = Instant::now();
        let compiled = compile_language(grammar_source, lexer_source, definition_revision);
        let build_micros = started.elapsed().as_micros();
        let entry = self
            .languages
            .entry(language.to_owned())
            .or_insert_with(|| LanguageEntry {
                definition_revision,
                grammar_source: String::new(),
                lexer_source: String::new(),
                current: None,
                last_good: None,
                scanner_only: None,
                diagnostics: Vec::new(),
                builds: 0,
                cache_hits: 0,
                build_micros: 0,
            });

        entry.definition_revision = definition_revision;
        entry.grammar_source = grammar_source.to_owned();
        entry.lexer_source = lexer_source.to_owned();
        entry.builds += 1;
        entry.build_micros = build_micros;
        match compiled {
            Ok(plan) => {
                if let Some(previous) = entry.current.replace(plan) {
                    entry.last_good = Some(previous);
                }
                entry.scanner_only = None;
                entry.diagnostics.clear();
            }
            Err(failure) => {
                if let Some(previous) = entry.current.take() {
                    entry.last_good = Some(previous);
                }
                entry.scanner_only = failure
                    .scanner_for_highlighting
                    .map(|plan| CompiledScanner {
                        lexer_source: lexer_source.to_owned(),
                        plan: *plan,
                    });
                entry.diagnostics = failure.diagnostics;
            }
        }
        configure_report(language, entry, false)
    }

    /// Scan and parse complete target-buffer text under the current authored sources.
    ///
    /// The full lexical pass continues past parser syntax failures, while parser observations
    /// retain consumed terminals and component ancestry. A valid current lexer can still provide
    /// lexical highlights during grammar edits, but an invalid current grammar is never parsed
    /// using a last-good parser plan. Source locations are emitted only when Pyglot provides them.
    pub fn inspect(&mut self, language: &str, source: &str) -> InspectionReport {
        let Some(entry) = self.languages.get_mut(language) else {
            return unavailable_report(language, 0, None, "language is not configured");
        };
        let definition_revision = entry.definition_revision;
        let Some(compiled) = entry.current.as_ref() else {
            let mut report = unavailable_report(
                language,
                definition_revision,
                entry.last_good.as_ref().map(|plan| plan.plan_revision),
                "current language description is invalid; the last-good parser was not used",
            );
            if let Some(scanner) = scanner_for_entry(entry) {
                let (tokens, diagnostics, micros) = scan_source(source, scanner);
                report.lexical_tokens = tokens;
                report.lexical_diagnostics = diagnostics;
                report.scan_micros = micros;
            }
            return report;
        };

        let plan_revision = compiled.plan_revision;
        let started = Instant::now();
        let mut recorder = EventRecorder::new(source);
        let mut parser_scanner = GlobalScanner::new(source, &compiled.scanner);
        let result = compiled
            .parser
            .parse_observed(&mut parser_scanner, &mut recorder);
        let parse_micros = started.elapsed().as_micros();
        let failure = result.as_ref().err();
        let accepted = result.is_ok();
        let (mut tokens, structure, events) = recorder.finish();
        let diagnostics = failure.map(parse_diagnostic).into_iter().collect();
        assign_component_paths(&structure, &mut tokens);
        let (mut lexical_tokens, lexical_diagnostics, scan_micros) =
            scan_source(source, &compiled.scanner);
        copy_component_paths(&tokens, &mut lexical_tokens);

        InspectionReport {
            language: language.to_owned(),
            definition_revision,
            plan_revision: Some(plan_revision),
            ready: true,
            accepted,
            partial: !accepted,
            parse_micros,
            scan_micros,
            tokens,
            lexical_tokens,
            lexical_diagnostics,
            structure,
            events,
            diagnostics,
        }
    }

    /// Inspect a line-oriented Pyglot description while accepting a missing final line ending.
    ///
    /// A virtual LF is supplied only to the meta-language parser; its token is removed, all
    /// exposed source ranges are clipped to the caller's exact UTF-8 bytes, and the event trace is
    /// omitted because it would otherwise include an editor-only token.
    pub fn inspect_description(&mut self, language: &str, source: &str) -> InspectionReport {
        if source.ends_with('\n') || source.ends_with('\r') {
            return self.inspect(language, source);
        }
        let normalized = format!("{source}\n");
        let mut report = self.inspect(language, &normalized);
        clip_inspection_to_source(&mut report, source.len());
        report.events.clear();
        report
    }

    /// Return the schema for the currently valid definition, preparing it on first request.
    ///
    /// Preparation is lazy because it needs a temporary `StructuralPlan` borrowed from the parser:
    /// the schema is cloned out of that plan so the cache stays acyclic, and a consumer that never
    /// asks for query feedback pays nothing for it. The cloned schema travels with the compiled plan
    /// it came from, so rebuilding a definition or restoring a last-good plan can never pair one
    /// plan's names with another plan's schema. Invalid current definitions intentionally expose no
    /// last-good schema. This query-only metadata path does not inspect or parse any target document.
    pub fn structural_schema(&mut self, language: &str) -> Option<&StructuralSchema> {
        let compiled = self.languages.get_mut(language)?.current.as_mut()?;
        if compiled.structural_schema.is_none() {
            let schema = {
                let structural = StructuralPlan::new(&compiled.parser);
                structural.schema().clone()
            };
            compiled.structural_schema = Some(schema);
        }
        compiled.structural_schema.as_ref()
    }

    /// Return the current revision, plan availability, generation counters, and diagnostics.
    /// This is a snapshot only; it does not compile, reuse, or mutate a plan.
    pub fn status(&self, language: &str) -> Option<ConfigureReport> {
        self.languages
            .get(language)
            .map(|entry| configure_report(language, entry, false))
    }
}

fn clip_inspection_to_source(report: &mut InspectionReport, source_len: usize) {
    report.tokens.retain(|token| {
        token
            .span
            .is_none_or(|span| span.start <= source_len && span.end <= source_len)
    });
    report.lexical_tokens.retain(|token| {
        token
            .span
            .is_none_or(|span| span.start <= source_len && span.end <= source_len)
    });
    clip_diagnostics(&mut report.diagnostics, source_len);
    clip_diagnostics(&mut report.lexical_diagnostics, source_len);
    clip_structure(&mut report.structure, source_len);
}

fn clip_diagnostics(diagnostics: &mut [AnalysisDiagnostic], source_len: usize) {
    for diagnostic in diagnostics {
        if let Some(span) = &mut diagnostic.span {
            span.start = span.start.min(source_len);
            span.end = span.end.min(source_len).max(span.start);
        }
    }
}

fn clip_structure(nodes: &mut Vec<StructureNode>, source_len: usize) {
    nodes.retain_mut(|node| {
        if node
            .span
            .is_some_and(|span| span.start >= source_len && span.end > source_len)
        {
            return false;
        }
        if let Some(span) = &mut node.span {
            span.start = span.start.min(source_len);
            span.end = span.end.min(source_len).max(span.start);
        }
        clip_structure(&mut node.children, source_len);
        true
    });
}

fn configure_report(language: &str, entry: &LanguageEntry, reused_plan: bool) -> ConfigureReport {
    ConfigureReport {
        language: language.to_owned(),
        definition_revision: entry.definition_revision,
        plan_revision: entry.current.as_ref().map(|plan| plan.plan_revision),
        last_good_revision: entry.last_good.as_ref().map(|plan| plan.plan_revision),
        reused_plan,
        ready: entry.current.is_some(),
        builds: entry.builds,
        cache_hits: entry.cache_hits,
        build_micros: entry.build_micros,
        diagnostics: entry.diagnostics.clone(),
    }
}

// Scanner provenance is independent of parser validity: during grammar-only edits, use a scanner
// only when its authored lexer bytes still match the current definition. Never borrow the
// last-good plan's scanner merely because that parser plan remains cached.
fn scanner_for_entry(entry: &LanguageEntry) -> Option<&GlobalScannerPlan> {
    entry
        .current
        .as_ref()
        .filter(|plan| plan.lexer_source == entry.lexer_source)
        .map(|plan| &plan.scanner)
        .or_else(|| {
            entry
                .last_good
                .as_ref()
                .filter(|plan| plan.lexer_source == entry.lexer_source)
                .map(|plan| &plan.scanner)
        })
        .or_else(|| {
            entry
                .scanner_only
                .as_ref()
                .filter(|scanner| scanner.lexer_source == entry.lexer_source)
                .map(|scanner| &scanner.plan)
        })
}

fn scan_source(
    source: &str,
    plan: &GlobalScannerPlan,
) -> (Vec<TokenView>, Vec<AnalysisDiagnostic>, u128) {
    let started = Instant::now();
    let mut scanner = GlobalScanner::new(source, plan);
    let mut tokens = Vec::new();
    let mut diagnostics = Vec::new();
    loop {
        if let Some(terminal) = scanner.peek() {
            let span = scanner.token_span().map(Into::into);
            let lexeme = scanner.current_lexeme().unwrap_or_default().to_owned();
            tokens.push(TokenView {
                terminal: terminal.name().to_owned(),
                lexeme,
                span,
                component_path: Vec::new(),
            });
            scanner.bump();
            continue;
        }
        match scanner.no_token_cause() {
            NoTokenCause::EndOfInput => break,
            NoTokenCause::LexicalFailure { span } => {
                diagnostics.push(AnalysisDiagnostic {
                    category: "lexical_failure".into(),
                    message: "input does not match any authored lexical rule".into(),
                    span: span.map(Into::into),
                });
                break;
            }
        }
    }
    (tokens, diagnostics, started.elapsed().as_micros())
}

// Parser events and scanner output are separate streams. Join only on terminal identity plus exact
// source span; terminal names alone can repeat, and missing spans provide no safe provenance link.
fn assign_component_paths(structure: &[StructureNode], tokens: &mut [TokenView]) {
    fn visit(
        nodes: &[StructureNode],
        path: &mut Vec<String>,
        contexts: &mut HashMap<(String, ByteSpan), Vec<String>>,
    ) {
        for node in nodes {
            if node.kind == "component" {
                path.push(node.name.clone());
                visit(&node.children, path, contexts);
                path.pop();
            } else if node.kind == "terminal" {
                if let Some(span) = node.span {
                    contexts
                        .entry((node.name.clone(), span))
                        .or_insert_with(|| path.clone());
                }
            }
        }
    }

    let mut contexts = HashMap::new();
    visit(structure, &mut Vec::new(), &mut contexts);
    for token in tokens {
        if let Some(span) = token.span {
            if let Some(path) = contexts.get(&(token.terminal.clone(), span)) {
                token.component_path.clone_from(path);
            }
        }
    }
}

fn copy_component_paths(observed: &[TokenView], lexical: &mut [TokenView]) {
    let contexts = observed
        .iter()
        .filter_map(|token| {
            token.span.map(|span| {
                (
                    (token.terminal.clone(), span),
                    token.component_path.as_slice(),
                )
            })
        })
        .collect::<HashMap<_, _>>();
    for token in lexical {
        if let Some(span) = token.span {
            if let Some(path) = contexts.get(&(token.terminal.clone(), span)) {
                token.component_path = path.to_vec();
            }
        }
    }
}

fn unavailable_report(
    language: &str,
    definition_revision: u64,
    last_good_revision: Option<u64>,
    message: &str,
) -> InspectionReport {
    InspectionReport {
        language: language.to_owned(),
        definition_revision,
        plan_revision: None,
        ready: false,
        accepted: false,
        partial: false,
        parse_micros: 0,
        scan_micros: 0,
        tokens: Vec::new(),
        lexical_tokens: Vec::new(),
        lexical_diagnostics: Vec::new(),
        structure: Vec::new(),
        events: Vec::new(),
        diagnostics: vec![AnalysisDiagnostic {
            category: "language_unavailable".into(),
            message: match last_good_revision {
                Some(revision) => format!("{message}; last good plan revision {revision}"),
                None => message.to_owned(),
            },
            span: None,
        }],
    }
}

fn compile_language(
    grammar_source: &str,
    lexer_source_text: &str,
    plan_revision: u64,
) -> Result<CompiledLanguage, CompileFailure> {
    let parser = ParserPlan::build(grammar_source).map_err(parser_build_diagnostic);
    let scanner = compile_scanner(lexer_source_text);
    let mut diagnostics = Vec::new();
    let parser = match parser {
        Ok(parser) => Some(parser),
        Err(diagnostic) => {
            diagnostics.push(diagnostic);
            None
        }
    };
    let scanner = match scanner {
        Ok(scanner) => Some(scanner),
        Err(diagnostic) => {
            diagnostics.push(diagnostic);
            None
        }
    };

    match (parser, scanner) {
        (Some(parser), Some(scanner)) => Ok(CompiledLanguage {
            grammar_source: grammar_source.to_owned(),
            lexer_source: lexer_source_text.to_owned(),
            plan_revision,
            parser,
            scanner,
            structural_schema: None,
        }),
        (parser, scanner) => Err(CompileFailure {
            diagnostics,
            // Lexing remains useful while the grammar is invalid, but only with the exact current lexer source.
            scanner_for_highlighting: parser.is_none().then_some(scanner).flatten().map(Box::new),
        }),
    }
}

fn compile_scanner(lexer_source_text: &str) -> Result<GlobalScannerPlan, AnalysisDiagnostic> {
    let lexical_spec =
        lexer_source::parse(lexer_source_text).map_err(|error| AnalysisDiagnostic {
            category: "lexer_source".into(),
            message: format!("{:?}", error.kind),
            span: Some(ByteSpan {
                start: error.span.start,
                end: error.span.end,
            }),
        })?;
    GlobalScannerPlan::build_default(&lexical_spec).map_err(lexical_build_diagnostic)
}

fn parser_build_diagnostic(error: ParserBuildError) -> AnalysisDiagnostic {
    match error {
        ParserBuildError::Source(error) => AnalysisDiagnostic {
            category: "grammar_source".into(),
            message: format!("{:?}", error.kind),
            span: Some(ByteSpan {
                start: error.span.start,
                end: error.span.end,
            }),
        },
        ParserBuildError::Unsupported(error) => {
            let (rule, span, reason) = match error {
                UnsupportedGrammar::RequiresDeterminization { rule, span } => {
                    (rule, span, "requires determinization")
                }
                UnsupportedGrammar::StructurallyNullableRepeatedOperand { rule, span } => {
                    (rule, span, "repeats a structurally nullable operand")
                }
            };
            AnalysisDiagnostic {
                category: "unsupported_grammar".into(),
                message: format!("{reason} in rule {rule}"),
                span: Some(ByteSpan {
                    start: span.start,
                    end: span.end,
                }),
            }
        }
        ParserBuildError::Conflict { diagnostics } => AnalysisDiagnostic {
            category: "grammar_conflict".into(),
            message: diagnostics
                .iter()
                .map(|conflict| {
                    let kind = match conflict.kind {
                        ParserConflictKind::ShiftReduce => "shift/reduce",
                        ParserConflictKind::ReduceReduce => "reduce/reduce",
                        ParserConflictKind::Convergence => "convergence",
                    };
                    format!("{kind} on {}", conflict.lookahead)
                })
                .collect::<Vec<_>>()
                .join("; "),
            span: None,
        },
        other => AnalysisDiagnostic {
            category: "grammar_build".into(),
            message: format!("{other:?}"),
            span: None,
        },
    }
}

fn lexical_build_diagnostic(error: LexError) -> AnalysisDiagnostic {
    match error {
        LexError::Conflict(conflict) => {
            let named_rules = conflict
                .rules
                .iter()
                .filter_map(|rule| rule.provenance.as_deref())
                .collect::<Vec<_>>();
            AnalysisDiagnostic {
                category: "scanner_conflict".into(),
                message: format!(
                    "lexical competition on {:?} among {} rule(s){}",
                    conflict.witness,
                    conflict.rules.len(),
                    if named_rules.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", named_rules.join(", "))
                    }
                ),
                span: None,
            }
        }
        other => AnalysisDiagnostic {
            category: "scanner_build".into(),
            message: format!("{other:?}"),
            span: None,
        },
    }
}

fn parse_diagnostic(failure: &ParseFailure) -> AnalysisDiagnostic {
    let (category, message) = match &failure.kind {
        ParseFailureKind::UnexpectedToken => ("unexpected_token", "unexpected input token"),
        ParseFailureKind::EarlyEof => ("early_eof", "input ended before the grammar was complete"),
        ParseFailureKind::LexicalFailure => (
            "lexical_failure",
            "scanner could not produce the next token",
        ),
        ParseFailureKind::Conflict => ("parse_conflict", "parser could not select one action"),
        ParseFailureKind::Internal(message) => ("internal", message.as_str()),
    };
    let message = if failure.expected.is_empty() {
        message.to_owned()
    } else {
        format!("{message}; expected {}", failure.expected.join(", "))
    };
    AnalysisDiagnostic {
        category: category.to_owned(),
        message,
        span: failure.span.map(Into::into),
    }
}

struct EventRecorder<'source> {
    source: &'source str,
    tokens: Vec<TokenView>,
    stack: Vec<StructureNode>,
    events: Vec<String>,
    malformed_projection: bool,
}

impl<'source> EventRecorder<'source> {
    fn new(source: &'source str) -> Self {
        Self {
            source,
            tokens: Vec::new(),
            stack: Vec::new(),
            events: Vec::new(),
            malformed_projection: false,
        }
    }
}

impl SourceParseObserver for EventRecorder<'_> {
    fn on_event(&mut self, event: SourceParseEvent<'_>) {
        match event {
            SourceParseEvent::TerminalRead { terminal, span } => {
                self.events.push(format!("terminal:{terminal}"));
                let span: Option<ByteSpan> = span.map(Into::into);
                let lexeme = span
                    .and_then(|range| self.source.get(range.start..range.end))
                    .unwrap_or_default()
                    .to_owned();
                self.tokens.push(TokenView {
                    terminal: terminal.to_owned(),
                    lexeme,
                    span,
                    component_path: Vec::new(),
                });
                self.stack.push(StructureNode {
                    kind: "terminal",
                    name: terminal.to_owned(),
                    span,
                    children: Vec::new(),
                });
            }
            SourceParseEvent::ComponentReduced { component, arity } => {
                // The observer omits grammar-occurrence identities, so this stack is a component-collapsed projection.
                self.events.push(format!("reduce:{component}:{arity}"));
                if arity > self.stack.len() {
                    self.malformed_projection = true;
                    return;
                }
                let children = self.stack.split_off(self.stack.len() - arity);
                let span = extent(children.iter().filter_map(|node| node.span));
                self.stack.push(StructureNode {
                    kind: "component",
                    name: component.to_owned(),
                    span,
                    children,
                });
            }
            SourceParseEvent::Accepted => {
                self.events.push("accepted".into());
            }
            SourceParseEvent::Failed { kind } => {
                self.events.push(format!("failed:{kind:?}"));
            }
        }
    }
}

impl EventRecorder<'_> {
    fn finish(self) -> (Vec<TokenView>, Vec<StructureNode>, Vec<String>) {
        if self.malformed_projection {
            return (self.tokens, Vec::new(), self.events);
        }
        (self.tokens, self.stack, self.events)
    }
}

fn extent(spans: impl Iterator<Item = ByteSpan>) -> Option<ByteSpan> {
    let mut spans = spans;
    let first = spans.next()?;
    Some(spans.fold(first, |range, span| ByteSpan {
        start: range.start.min(span.start),
        end: range.end.max(span.end),
    }))
}
