use crate::{build_error, parse_failure, read_file, scanner_plan_with_spec, ToolError};
use pyglot::{
    lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec},
    parser::{ParserPlan, SourceParseEvent, SourceParseObserver},
    pilot::token::TargetSpan,
    pilot::types::{NoTokenCause, TokenSource},
    syntax::environment::{
        self as source_environment, CombinedSourceError, CombinedSourceErrorKind,
    },
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

/// Optional per-case scanner evidence added to the JSON report.
///
/// `Tokens` projects the complete token observation sequence of every case
/// input through the description's validated scanner plan, so a consumer can
/// compare two descriptions that author one language — a split pair and a
/// combined source, or two candidate spellings of it — token identity by token
/// identity, not only on accept/reject verdicts. Text output is unchanged:
/// evidence is a machine-consumption surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Evidence {
    /// Accept/reject verdicts only: the original protocol-1 corpus output.
    Verdicts,
    /// Verdicts plus a `scanner` observation record per case.
    Tokens,
}

/// One manifest description entry, compiled to the plans a corpus run drives.
///
/// The split route owns the products of the two dedicated front ends; the
/// combined route owns core's linked-language handle (whose parser plan and
/// lexical specification it borrows) plus the scanner plan built once from its
/// validated specification. Both shapes are driven by the same corpus loop:
/// the authoring form decides only how the plans were produced, never what
/// evidence the run reports.
enum Description {
    Split {
        parser: ParserPlan,
        scanner: GlobalScannerPlan,
        spec: LexicalSpec,
    },
    Combined {
        linked: source_environment::LinkedLanguage,
        scanner: GlobalScannerPlan,
    },
}

impl Description {
    /// The parser plan, scanner plan and authored lexical specification to
    /// drive. The specification is the identity source for rule evidence:
    /// `LexicalRule::provenance` carries the authored rule name on both routes
    /// (the combined route reuses the lexer-source front end), while snapshot
    /// -local rule ids are comparable only within one build.
    fn plans(&self) -> (&ParserPlan, &GlobalScannerPlan, &LexicalSpec) {
        match self {
            Self::Split {
                parser,
                scanner,
                spec,
            } => (parser, scanner, spec),
            Self::Combined { linked, scanner } => (
                linked.parser(),
                scanner,
                linked
                    .lexical_spec()
                    .expect("a combined description with a scanner plan has a lexer section"),
            ),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    /// Split description: grammar source, relative to the manifest directory.
    /// Mutually exclusive with `language`; one entry is required.
    #[serde(default)]
    grammar: Option<String>,
    /// Split description: lexer source, relative to the manifest directory.
    #[serde(default)]
    lexer: Option<String>,
    /// Combined description: one section-marked `.pyglot` source carrying both
    /// the lexer and parser sections, relative to the manifest directory.
    /// Mutually exclusive with the `grammar`/`lexer` pair.
    #[serde(default)]
    language: Option<String>,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    input: String,
    accepted: bool,
    #[serde(default)]
    failure_kind: Option<String>,
    #[serde(default)]
    span: Option<Span>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Span {
    start: usize,
    end: usize,
}
struct Events;
impl SourceParseObserver for Events {
    fn on_event(&mut self, _: SourceParseEvent<'_>) {}
}

const FAILURE_KINDS: &[&str] = &[
    "unexpected_token",
    "early_eof",
    "lexical_failure",
    "parse_conflict",
    "internal",
];

/// Resolves a manifest reference beneath its canonical directory; symlinks cannot escape it.
fn contained_file(root: &Path, relative: &str, role: &str) -> Result<PathBuf, ToolError> {
    let candidate = Path::new(relative);
    if candidate.is_absolute()
        || candidate.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(ToolError::new(
            "corpus_format",
            format!(
                "{role} path {relative:?} must be relative and cannot contain parent traversal"
            ),
        ));
    }
    let path = root.join(candidate);
    let canonical = fs::canonicalize(&path).map_err(|e| {
        ToolError::new(
            "corpus_path",
            format!("cannot resolve {role} path {relative:?}: {e}"),
        )
    })?;
    if !canonical.starts_with(root) {
        return Err(ToolError::new(
            "corpus_path",
            format!("{role} path {relative:?} resolves outside the corpus directory"),
        ));
    }
    if !canonical.is_file() {
        return Err(ToolError::new(
            "corpus_path",
            format!("{role} path {relative:?} is not a regular file"),
        ));
    }
    Ok(canonical)
}

/// Validates the manifest's description entry and compiles it into runnable plans.
///
/// Exactly one entry shape is accepted: the split `grammar`/`lexer` pair (the
/// form the not-yet-migrated descriptions still ship) or one combined
/// `language` source. Mixed or empty entries are refused as manifest format
/// errors rather than silently prioritised, because silently choosing one side
/// would let a half-migrated manifest run a different language than it names.
fn load_description(root: &Path, manifest: &Manifest) -> Result<Description, ToolError> {
    match (&manifest.grammar, &manifest.lexer, &manifest.language) {
        (Some(grammar), Some(lexer), None) => {
            let grammar_path = contained_file(root, grammar, "grammar")?;
            let lexer_path = contained_file(root, lexer, "lexer")?;
            let grammar = read_file(&grammar_path.to_string_lossy(), "grammar")?;
            let lexer = read_file(&lexer_path.to_string_lossy(), "lexer source")?;
            let parser = ParserPlan::build(&grammar).map_err(build_error)?;
            let (spec, scanner) = scanner_plan_with_spec(&lexer)?;
            Ok(Description::Split { parser, scanner, spec })
        }
        (None, None, Some(language)) => {
            let path = contained_file(root, language, "language")?;
            let source = read_file(&path.to_string_lossy(), "combined description")?;
            let linked = source_environment::compile(&source).map_err(combined_error)?;
            // A corpus drives raw inputs, so tokenisation is not optional: a
            // parser-only combined source (no lexer section) is a scanner-only
            // or host-token unit and cannot run a corpus.
            let scanner = linked.scanner_plan().ok_or_else(|| {
                ToolError::new(
                    "corpus_format",
                    "combined description has no lexer section; corpus cases are scanned from raw input",
                )
            })?.map_err(|error| ToolError::new("scanner_build", format!("{error:?}")))?;
            Ok(Description::Combined { linked, scanner })
        }
        (Some(_), None, None) | (None, Some(_), None) => Err(ToolError::new(
            "corpus_format",
            "a split description requires both `grammar` and `lexer`",
        )),
        (None, None, None) => Err(ToolError::new(
            "corpus_format",
            "manifest requires a `language` combined description or a `grammar`/`lexer` pair",
        )),
        _ => Err(ToolError::new(
            "corpus_format",
            "manifest declares a combined `language` description together with split description fields; choose one",
        )),
    }
}

/// Projects a combined-source compile failure into the corpus error protocol.
///
/// Plan-construction failures route through `build_error`, the same projector
/// the split grammar path uses, so authored conflict diagnostics keep one
/// shape across authoring forms. Section-structure and front-end failures carry
/// spans that already address the original combined-source bytes (each section
/// front end reports original coordinates), so they map onto the shared span
/// field directly.
fn combined_error(error: CombinedSourceError) -> ToolError {
    let span = match &error.kind {
        CombinedSourceErrorKind::DeclarationBeforeSectionMarker(span)
        | CombinedSourceErrorKind::DuplicateSection(_, span)
        | CombinedSourceErrorKind::MissingParserSection(span) => Some(TargetSpan {
            start: span.start,
            end: span.end,
        }),
        CombinedSourceErrorKind::Lexical(front) => Some(TargetSpan {
            start: front.span.start,
            end: front.span.end,
        }),
        CombinedSourceErrorKind::Parser(front) => Some(TargetSpan {
            start: front.span.start,
            end: front.span.end,
        }),
        CombinedSourceErrorKind::MissingSectionMarker => None,
        CombinedSourceErrorKind::Build(_) => None,
    };
    match error.kind {
        CombinedSourceErrorKind::Build(build) => build_error(build),
        kind => ToolError {
            kind: "combined_source",
            message: format!("{kind:?}"),
            span,
            details: None,
        },
    }
}

/// Projects one input's full token-level observation sequence through the
/// description's validated scanner plan.
///
/// Each token records the emitted terminal identity, the authored rule
/// provenance that produced it, its exact byte span and lexeme; the run stops
/// with the scanner's own EOF-versus-failure distinction. Skipped trivia is
/// evidenced by the spans rather than reported separately: the gap between one
/// token's end and the next token's start (or the stop offset) is exactly the
/// consumed skip run, so two descriptions agree on skip behaviour when their
/// token spans agree.
///
/// The rule identity is the single winning rule of each position, which on a
/// validated plan is the complete arbitration outcome: global determinism
/// validation refuses any observable competition the dominance block does not
/// resolve, so a differing accepting-rule set that a scanner could act on is
/// always visible in a reported winner. Rule-set language equivalence beyond
/// what any scan can observe — equal-endpoint rules that dominance hides from
/// every input — is the question core's lexical equivalence oracle answers, not
/// this runner's.
fn scanner_evidence(input: &str, scanner: &GlobalScannerPlan, spec: &LexicalSpec) -> Value {
    let mut source_scanner = GlobalScanner::new(input, scanner);
    let mut tokens = Vec::new();
    let stop = loop {
        if let Some(terminal) = source_scanner.peek() {
            let span = source_scanner
                .token_span()
                .expect("scanner returned a token without a source span");
            let lexeme = source_scanner
                .current_lexeme()
                .expect("scanner returned a token without a lexeme");
            // Authored provenance is the cross-description comparable identity.
            // An id fallback would silently compare one build's numbering; an
            // authored rule always carries its name through the lexer front end.
            let rule = source_scanner
                .current_rule()
                .and_then(|id| spec.rule(id))
                .and_then(|rule| rule.provenance.clone())
                .expect("an authored lexical rule carries provenance");
            tokens.push(json!({
                "terminal": terminal.name(),
                "rule": rule,
                "span": {"start": span.start, "end": span.end},
                "lexeme": lexeme,
            }));
            source_scanner.bump();
            continue;
        }
        break match source_scanner.no_token_cause() {
            NoTokenCause::EndOfInput => {
                json!({"cause": "end_of_input", "offset": source_scanner.offset()})
            }
            NoTokenCause::LexicalFailure { span } => json!({
                "cause": "lexical_failure",
                "span": span.map(|span| json!({"start": span.start, "end": span.end})),
            }),
        };
    };
    json!({"tokens": tokens, "stop": stop})
}

/// Executes a strict JSON corpus within its manifest directory, building plans once.
pub(crate) fn run(path: &str, evidence: Evidence) -> Result<Value, ToolError> {
    let manifest_abs = fs::canonicalize(path)
        .map_err(|e| ToolError::new("io", format!("could not resolve corpus {path:?}: {e}")))?;
    let manifest_root = manifest_abs
        .parent()
        .ok_or_else(|| ToolError::new("corpus_path", "corpus manifest has no parent directory"))?;
    let text = fs::read_to_string(&manifest_abs)
        .map_err(|e| ToolError::new("io", format!("could not read corpus {path:?}: {e}")))?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|e| ToolError::new("corpus_format", e.to_string()))?;

    let mut names = std::collections::HashSet::new();
    let mut input_paths = Vec::with_capacity(manifest.cases.len());
    for (index, case) in manifest.cases.iter().enumerate() {
        if case.name.trim().is_empty() {
            return Err(ToolError::new(
                "corpus_format",
                format!("case {index} name must not be empty"),
            ));
        }
        if !names.insert(&case.name) {
            return Err(ToolError::new(
                "corpus_format",
                format!("case {index} has duplicate name {:?}", case.name),
            ));
        }
        if case.accepted && (case.failure_kind.is_some() || case.span.is_some()) {
            return Err(ToolError::new(
                "corpus_format",
                format!(
                    "case {:?} expects acceptance and cannot specify failure_kind or span",
                    case.name
                ),
            ));
        }
        if !case.accepted {
            let kind = case.failure_kind.as_deref().ok_or_else(|| {
                ToolError::new(
                    "corpus_format",
                    format!(
                        "case {:?} expects failure and requires failure_kind",
                        case.name
                    ),
                )
            })?;
            if !FAILURE_KINDS.contains(&kind) {
                return Err(ToolError::new(
                    "corpus_format",
                    format!("case {:?} has unsupported failure_kind {kind:?}", case.name),
                ));
            }
        }
        if let Some(span) = &case.span {
            if span.start > span.end {
                return Err(ToolError::new(
                    "corpus_format",
                    format!("case {:?} span start exceeds end", case.name),
                ));
            }
        }
        input_paths.push(contained_file(
            manifest_root,
            &case.input,
            &format!("case {:?} input", case.name),
        )?);
    }
    // Resolve every manifest path before reading any referenced payload. Canonicalization follows
    // symlinks, so containment is checked against the actual target rather than its spelling.
    let description = load_description(manifest_root, &manifest)?;
    let (parser, scanner, spec) = description.plans();
    let mut cases = Vec::new();
    let mut failures = 0;
    for (case, input_path) in manifest.cases.into_iter().zip(input_paths) {
        let input = fs::read_to_string(&input_path).map_err(|e| {
            ToolError::new(
                "io",
                format!("could not read case {:?} input: {e}", case.name),
            )
        })?;
        if let Some(span) = &case.span {
            if span.end > input.len()
                || !input.is_char_boundary(span.start)
                || !input.is_char_boundary(span.end)
            {
                return Err(ToolError::new("corpus_format", format!("case {:?} span must be ordered UTF-8 byte boundaries within input length {}", case.name, input.len())));
            }
        }
        let mut source_scanner = GlobalScanner::new(&input, scanner);
        let result = parser
            .parse_observed(&mut source_scanner, &mut Events)
            .map_err(parse_failure);
        let (actual_accepted, actual_kind, actual_span) = match result {
            Ok(()) => (true, None, None),
            Err(error) => (
                false,
                Some(error.kind.to_owned()),
                error.span.map(|s| (s.start, s.end)),
            ),
        };
        let matched = actual_accepted == case.accepted
            && (case.accepted || case.failure_kind.as_deref() == actual_kind.as_deref())
            && (case.accepted
                || case
                    .span
                    .as_ref()
                    .map_or(true, |v| actual_span == Some((v.start, v.end))));
        if !matched {
            failures += 1;
        }
        let mut row = json!({"name": case.name, "expected_accepted": case.accepted, "accepted": actual_accepted, "matched": matched});
        if let Some(kind) = actual_kind {
            row["failure_kind"] = json!(kind);
        }
        if let Some((start, end)) = actual_span {
            row["span"] = json!({"start": start, "end": end});
        }
        if evidence == Evidence::Tokens {
            row["scanner"] = scanner_evidence(&input, scanner, spec);
        }
        cases.push(row);
    }
    Ok(
        json!({"protocol": 1, "mode": "corpus", "passed": cases.len()-failures, "failed": failures, "cases": cases}),
    )
}

pub(crate) fn text(value: &Value) -> String {
    let cases = value["cases"].as_array().expect("corpus result cases");
    let mut out = format!(
        "corpus: {} passed, {} failed\n",
        value["passed"], value["failed"]
    );
    for case in cases {
        out.push_str(&format!(
            "{}: {}\n",
            case["name"].as_str().unwrap_or("?"),
            if case["matched"] == true {
                "ok"
            } else {
                "FAIL"
            }
        ));
    }
    out
}
