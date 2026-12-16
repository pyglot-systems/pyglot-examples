use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::parser::{
    ParseFailure, ParseFailureKind, ParserBuildError, ParserConflictKind, ParserPlan,
    SourceParseEvent, SourceParseObserver,
};
use pyglot::pilot::token::TargetSpan;
use pyglot::pilot::types::{NoTokenCause, TokenSource};
use pyglot::structural::{
    compile_query, query, StructuralDocument, StructuralError, StructuralPlan,
};
use pyglot::syntax::lexer as lexer_source;
use pyglot_lab::query_file::QueryFileSource;
use pyglot_lab::recipe::{self, RecipeRunError};
use serde_json::{json, Value};

mod corpus;
mod grammar_diff;

const USAGE: &str = "Usage:\n  pyglot-lab check GRAMMAR.pyglot [--format text|json]\n  pyglot-lab scan LEXER_SOURCE --input FILE|- [--format text|json]\n  pyglot-lab parse GRAMMAR.pyglot --lexer LEXER_SOURCE --input FILE|- [--format text|json]\n  pyglot-lab search --grammar FILE --lexer FILE (--query EXPR|--query-file FILE|--recipe FILE) --input FILE_OR_DIR [--input FILE_OR_DIR ...] [--captures-only] [--format text|json]\n  pyglot-lab corpus CORPUS.json [--evidence tokens] [--format text|json]\n\nGrammar and lexer descriptions are read from files. A corpus manifest names exactly one\ndescription entry: a split grammar+lexer pair or one combined language source (a single\nsection-marked .pyglot file). Search recursively expands input directories\nin deterministic path order and reuses one language plan and prepared query across the inputs.\nQuery files allow # line comments to end-of-line; inline --query text is used exactly as given.\nText output preserves ordered match/capture groups;\n--captures-only emits capture text for piping. Use --input - for stdin (alone). --evidence tokens\nadds per-case scanner observations (terminal and authored rule identities, spans, stop cause) to\nthe corpus JSON output. Legacy query JSON\nuses protocol version 1; saved recipe execution uses its separate versioned protocol. Search exits\n0 on matches, 1 on no matches, and 2 on query, grammar, lexical, or input errors.\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputFormat {
    Text,
    Json,
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Check {
        grammar: String,
        format: OutputFormat,
    },
    Scan {
        lexer: String,
        input: String,
        format: OutputFormat,
    },
    Parse {
        grammar: String,
        lexer: String,
        input: String,
        format: OutputFormat,
    },
    Corpus {
        manifest: String,
        evidence: corpus::Evidence,
        format: OutputFormat,
    },
    Search {
        grammar: String,
        lexer: String,
        query: Option<String>,
        query_file: Option<String>,
        recipe_file: Option<String>,
        inputs: Vec<String>,
        captures_only: bool,
        format: OutputFormat,
    },
}

impl Command {
    fn mode(&self) -> &'static str {
        match self {
            Self::Check { .. } => "check",
            Self::Scan { .. } => "scan",
            Self::Parse { .. } => "parse",
            Self::Corpus { .. } => "corpus",
            Self::Search {
                recipe_file: Some(_),
                ..
            } => "search_recipe",
            Self::Search { .. } => "search",
        }
    }

    fn format(&self) -> OutputFormat {
        match self {
            Self::Check { format, .. }
            | Self::Scan { format, .. }
            | Self::Parse { format, .. }
            | Self::Corpus { format, .. }
            | Self::Search { format, .. } => *format,
        }
    }
}

fn parse_search_arguments(arguments: &[String], format: OutputFormat) -> Result<Command, String> {
    let mut grammar = None;
    let mut lexer = None;
    let mut query = None;
    let mut query_file = None;
    let mut recipe_file = None;
    let mut inputs = Vec::new();
    let mut captures_only = false;
    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        if option == "--captures-only" {
            if captures_only {
                return Err("--captures-only may be specified once".to_owned());
            }
            captures_only = true;
            index += 1;
            continue;
        }
        let value = arguments
            .get(index + 1)
            .ok_or_else(|| format!("missing value for {option}"))?;
        match option {
            "--grammar" if grammar.replace(value.clone()).is_none() => {}
            "--lexer" if lexer.replace(value.clone()).is_none() => {}
            "--query" if query.replace(value.clone()).is_none() => {}
            "--query-file" if query_file.replace(value.clone()).is_none() => {}
            "--recipe" if recipe_file.replace(value.clone()).is_none() => {}
            "--input" => inputs.push(value.clone()),
            "--grammar" | "--lexer" | "--query" | "--query-file" | "--recipe" => {
                return Err(format!("{option} may be specified once"))
            }
            _ => return Err(format!("unknown search option {option:?}")),
        }
        index += 2;
    }
    let grammar = grammar.ok_or_else(|| "search requires --grammar FILE".to_owned())?;
    let lexer = lexer.ok_or_else(|| "search requires --lexer FILE".to_owned())?;
    if [query.is_some(), query_file.is_some(), recipe_file.is_some()]
        .into_iter()
        .filter(|present| *present)
        .count()
        != 1
    {
        return Err("search requires exactly one of --query, --query-file, or --recipe".to_owned());
    }
    if recipe_file.is_some() && captures_only {
        return Err("--captures-only is not supported with --recipe".to_owned());
    }
    if inputs.is_empty() {
        return Err("search requires at least one --input".to_owned());
    }
    if inputs.iter().filter(|input| input.as_str() == "-").count() > 1
        || (inputs.contains(&"-".to_owned()) && inputs.len() > 1)
    {
        return Err("stdin (-) must be the only search input".to_owned());
    }
    Ok(Command::Search {
        grammar,
        lexer,
        query,
        query_file,
        recipe_file,
        inputs,
        captures_only,
        format,
    })
}

/// Parses `corpus MANIFEST [--evidence tokens]`.
///
/// The argument shape stays closed: an unknown evidence selector is a usage
/// error, never an ignored flag, so a consumer asking for evidence can never
/// silently receive verdicts-only output.
fn parse_corpus_arguments(
    arguments: &[String],
    format: OutputFormat,
) -> Result<Option<Command>, String> {
    let (manifest, evidence) = match arguments {
        [manifest] => (manifest.clone(), corpus::Evidence::Verdicts),
        [manifest, selector, value] if selector == "--evidence" => match value.as_str() {
            "tokens" => (manifest.clone(), corpus::Evidence::Tokens),
            other => return Err(format!("unsupported corpus evidence selector {other:?}")),
        },
        _ => return Err(USAGE.trim_end().to_owned()),
    };
    Ok(Some(Command::Corpus {
        manifest,
        evidence,
        format,
    }))
}

fn parse_arguments(arguments: &[String]) -> Result<Option<Command>, String> {
    if arguments.is_empty() || arguments == ["--help"] || arguments == ["-h"] {
        return Ok(None);
    }
    let (arguments, format) =
        if arguments.len() >= 2 && arguments[arguments.len() - 2] == "--format" {
            let format = match arguments.last().map(String::as_str) {
                Some("text") => OutputFormat::Text,
                Some("json") => OutputFormat::Json,
                _ => return Err("--format must be text or json".to_owned()),
            };
            (&arguments[..arguments.len() - 2], format)
        } else {
            (arguments, OutputFormat::Text)
        };

    match arguments.first().map(String::as_str) {
        Some("check") if arguments.len() == 2 => Ok(Some(Command::Check {
            grammar: arguments[1].clone(),
            format,
        })),
        Some("scan") if arguments.len() == 4 && arguments[2] == "--input" => {
            Ok(Some(Command::Scan {
                lexer: arguments[1].clone(),
                input: arguments[3].clone(),
                format,
            }))
        }
        Some("parse")
            if arguments.len() == 6 && arguments[2] == "--lexer" && arguments[4] == "--input" =>
        {
            Ok(Some(Command::Parse {
                grammar: arguments[1].clone(),
                lexer: arguments[3].clone(),
                input: arguments[5].clone(),
                format,
            }))
        }
        Some("corpus") => parse_corpus_arguments(&arguments[1..], format),
        Some("search") => parse_search_arguments(&arguments[1..], format).map(Some),
        Some("check" | "scan" | "parse") => Err(USAGE.trim_end().to_owned()),
        Some(command) => Err(format!("unknown command {command:?}\n\n{USAGE}")),
        None => Ok(None),
    }
}

// Stable protocol categories are chosen explicitly rather than exposing Debug enum names.
#[derive(Debug)]
struct ToolError {
    kind: &'static str,
    message: String,
    span: Option<TargetSpan>,
    details: Option<Value>,
}

impl ToolError {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            span: None,
            details: None,
        }
    }

    fn at(kind: &'static str, message: impl Into<String>, span: TargetSpan) -> Self {
        Self {
            kind,
            message: message.into(),
            span: Some(span),
            details: None,
        }
    }

    fn to_json(&self, mode: &str) -> Value {
        let mut result = json!({
            "protocol": if mode == "search_recipe" { 2 } else { 1 },
            "mode": mode,
            "ok": false,
            "kind": self.kind,
            "message": self.message,
        });
        if let Some(span) = self.span {
            result["span"] = json!({"start": span.start, "end": span.end});
        }
        if let Some(details) = &self.details {
            result["details"] = details.clone();
        }
        result
    }

    fn to_text(&self) -> String {
        let location = self
            .span
            .map(|span| format!(" at bytes {}..{}", span.start, span.end))
            .unwrap_or_default();
        format!("{}: {}{}", self.kind, self.message, location)
    }
}

fn read_file(path: &str, role: &str) -> Result<String, ToolError> {
    fs::read_to_string(path)
        .map_err(|error| ToolError::new("io", format!("could not read {role} {path:?}: {error}")))
}

fn read_input(path: &str) -> Result<String, ToolError> {
    if path == "-" {
        let mut input = String::new();
        io::stdin().read_to_string(&mut input).map_err(|error| {
            ToolError::new(
                "io",
                format!("could not read target input from stdin: {error}"),
            )
        })?;
        Ok(input)
    } else {
        read_file(path, "target input")
    }
}

/// Builds a scanner plan together with the authored specification it validates.
///
/// Evidence producers that project snapshot-local rule ids to authored rule
/// names (the corpus runner's scanner evidence) need the specification; the
/// plan-only route below stays for callers that never project identities.
/// Both share one parse-and-build route so plan and spec can never disagree.
fn scanner_plan_with_spec(source: &str) -> Result<(LexicalSpec, GlobalScannerPlan), ToolError> {
    let spec = lexer_source::parse(source)
        .map_err(|error| ToolError::new("lexer_source", format!("{error:?}")))?;
    let plan = GlobalScannerPlan::build_default(&spec)
        .map_err(|error| ToolError::new("scanner_build", format!("{error:?}")))?;
    Ok((spec, plan))
}

fn scanner_plan(source: &str) -> Result<GlobalScannerPlan, ToolError> {
    scanner_plan_with_spec(source).map(|(_, plan)| plan)
}

// Rule IDs are snapshot-local; retain their debug form for human output only.
#[derive(Clone, Debug)]
struct TokenRecord {
    terminal: String,
    span: TargetSpan,
    lexeme: String,
    rule: String,
}

fn scan_input(source: &str, plan: &GlobalScannerPlan) -> Result<Vec<TokenRecord>, ToolError> {
    let mut scanner = GlobalScanner::new(source, plan);
    let mut tokens = Vec::new();
    loop {
        if let Some(terminal) = scanner.peek() {
            let span = scanner.token_span().ok_or_else(|| {
                ToolError::new("internal", "scanner returned a token without a source span")
            })?;
            let lexeme = scanner.current_lexeme().ok_or_else(|| {
                ToolError::new("internal", "scanner returned a token without a lexeme")
            })?;
            let rule = scanner.current_rule().ok_or_else(|| {
                ToolError::new(
                    "internal",
                    "scanner returned a token without a rule identity",
                )
            })?;
            tokens.push(TokenRecord {
                terminal: terminal.name().to_owned(),
                span,
                lexeme: lexeme.to_owned(),
                rule: format!("{rule:?}"),
            });
            scanner.bump();
            continue;
        }
        match scanner.no_token_cause() {
            NoTokenCause::EndOfInput => return Ok(tokens),
            NoTokenCause::LexicalFailure { span: Some(span) } => {
                return Err(ToolError::at(
                    "lexical_failure",
                    "input does not match any participating lexical rule",
                    span,
                ));
            }
            NoTokenCause::LexicalFailure { span: None } => {
                return Err(ToolError::new(
                    "lexical_failure",
                    "input has no matching token",
                ));
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Observation {
    Terminal {
        terminal: String,
        span: Option<TargetSpan>,
    },
    Reduction {
        component: String,
        arity: usize,
    },
    Accepted,
}

struct EventLog(Vec<Observation>);

impl SourceParseObserver for EventLog {
    fn on_event(&mut self, event: SourceParseEvent<'_>) {
        let observation = match event {
            SourceParseEvent::TerminalRead { terminal, span } => Some(Observation::Terminal {
                terminal: terminal.to_owned(),
                span,
            }),
            SourceParseEvent::ComponentReduced { component, arity } => {
                Some(Observation::Reduction {
                    component: component.to_owned(),
                    arity,
                })
            }
            SourceParseEvent::Accepted => Some(Observation::Accepted),
            // Failure details travel through ParseFailure, not the success event list.
            SourceParseEvent::Failed { .. } => None,
        };
        if let Some(observation) = observation {
            self.0.push(observation);
        }
    }
}

fn parse_failure(failure: ParseFailure) -> ToolError {
    let (kind, message) = match failure.kind {
        ParseFailureKind::UnexpectedToken => {
            ("unexpected_token", "unexpected input token".to_owned())
        }
        ParseFailureKind::EarlyEof => (
            "early_eof",
            "input ended before the grammar was complete".to_owned(),
        ),
        ParseFailureKind::LexicalFailure => (
            "lexical_failure",
            "scanner could not produce the next token".to_owned(),
        ),
        ParseFailureKind::Conflict => (
            "parse_conflict",
            "parser could not select one action".to_owned(),
        ),
        ParseFailureKind::Internal(message) => ("internal", message),
    };
    let message = if failure.expected.is_empty() {
        message
    } else {
        format!("{message}; expected {}", failure.expected.join(", "))
    };
    match failure.span {
        Some(span) => ToolError::at(kind, message, span),
        None => ToolError::new(kind, message),
    }
}

fn build_error(error: ParserBuildError) -> ToolError {
    match error {
        ParserBuildError::Conflict { diagnostics } => {
            let details = diagnostics
                .iter()
                .map(|conflict| {
                    let kind = match conflict.kind {
                        ParserConflictKind::ShiftReduce => "shift_reduce",
                        ParserConflictKind::ReduceReduce => "reduce_reduce",
                        ParserConflictKind::Convergence => "convergence",
                    };
                    json!({
                        "kind": kind,
                        "lookahead": &conflict.lookahead,
                        "symbol": &conflict.symbol,
                        "participants": conflict.participants.len(),
                    })
                })
                .collect::<Vec<_>>();
            ToolError {
                kind: "grammar_conflict",
                message: format!(
                    "parser generation found {} conflict(s): {diagnostics:?}",
                    details.len()
                ),
                span: None,
                details: Some(json!({"conflicts": details})),
            }
        }
        other => ToolError::new(
            "grammar",
            format!("parser plan could not be built: {other:?}"),
        ),
    }
}

#[derive(Clone, Debug)]
enum Report {
    Check,
    Scan(Vec<TokenRecord>),
    Parse(Vec<Observation>),
    Corpus(Value),
    RecipeSearch(Value),
    Search {
        matches: Vec<Value>,
        captures_only: bool,
    },
}

/// Keep source text and paths on one output line without hiding characters a
/// reader cannot see.
///
/// Text in which every character survives unchanged is emitted verbatim, so the
/// ordinary case stays copy-pasteable and carries no quoting noise. Any character
/// that could move a cursor, end the line, or be invisible on screen is escaped with
/// the standard Rust escape, which covers the C0 and C1 controls, the line and
/// paragraph separators, and the format characters, so a zero width space, a soft
/// hyphen, a word joiner or a byte order mark stays visible rather than silently
/// joining the text. The previous rule escaped only the control categories, which
/// kept the one-line guarantee but let an invisible character pass through raw, and
/// a hand-written escape table was the reason the two properties drifted apart.
///
/// Quoting is triggered by line-breaking and invisible characters only. A quotation
/// mark and a backslash do not trigger it, because captured source text legitimately
/// contains them: a string literal token captures its own delimiters, so forcing
/// quoting there would double-escape every string in the output and make the common
/// line harder to read. The consequence is stated rather than hidden: this form keeps
/// one fragment on one line and keeps invisible characters visible, it is not a
/// lossless encoding, and a bare output may itself contain quotation marks. Machine
/// consumers read the JSON report, which carries text verbatim; the error channel and
/// scan mode use Rust debug formatting, which quotes unconditionally.
fn display_line_safe_text(source_text: &str) -> String {
    let needs_escaping = source_text
        .chars()
        .any(|character| character.escape_debug().count() != 1 && !matches!(character, '"' | '\\'));
    if !needs_escaping {
        return source_text.to_owned();
    }

    let mut output = String::with_capacity(source_text.len() + 2);
    output.push('"');
    for character in source_text.chars() {
        output.extend(character.escape_debug());
    }
    output.push('"');
    output
}

fn capture_span_text(node: &Value) -> String {
    match (node["span"]["start"].as_u64(), node["span"]["end"].as_u64()) {
        (Some(start), Some(end)) => format!("bytes {start}..{end}"),
        _ => "span unavailable".to_owned(),
    }
}

fn search_text(matches: &[Value], captures_only: bool) -> String {
    if matches.is_empty() {
        return "no matches\n".to_owned();
    }
    let mut output = String::new();
    for value in matches {
        if !captures_only {
            let path = value["source"].as_str().unwrap_or("<input>");
            let display_path = display_line_safe_text(path);
            let root = &value["root"];
            let location = match (root["span"]["start"].as_u64(), root["span"]["end"].as_u64()) {
                (Some(start), Some(end)) => format!("{display_path}:{start}..{end}"),
                _ => format!("{display_path}:(span unavailable)"),
            };
            output.push_str(&format!(
                "{location} {}\n",
                root["kind"].as_str().unwrap_or("?")
            ));
        }
        for capture in value["captures"].as_array().into_iter().flatten() {
            let node = &capture["node"];
            let text = node["text"].as_str().unwrap_or("");
            if captures_only {
                output.push_str(&display_line_safe_text(text));
                output.push('\n');
            } else {
                output.push_str(&format!(
                    "  @{} {} = {}\n",
                    capture["name"].as_str().unwrap_or("?"),
                    capture_span_text(node),
                    display_line_safe_text(text),
                ));
            }
        }
    }
    output
}

impl Report {
    // Serialize only source-facing identities and spans, never backend coordinates.
    fn to_json(&self) -> Value {
        match self {
            Self::Check => json!({"protocol": 1, "ok": true, "mode": "check", "parser": "ELR(1)"}),
            Self::Scan(tokens) => json!({
                "protocol": 1,
                "ok": true,
                "mode": "scan",
                "tokens": tokens.iter().map(|token| json!({
                    "terminal": &token.terminal,
                    "span": {"start": token.span.start, "end": token.span.end},
                    "lexeme": &token.lexeme,
                })).collect::<Vec<_>>(),
            }),
            Self::Parse(events) => json!({
                "protocol": 1,
                "ok": true,
                "mode": "parse",
                "events": events.iter().map(observation_json).collect::<Vec<_>>(),
            }),
            Self::Corpus(value) => value.clone(),
            Self::RecipeSearch(value) => value.clone(),
            Self::Search { matches, .. } => json!({
                "protocol": 1,
                "ok": true,
                "mode": "search",
                "match_count": matches.len(),
                "matches": matches,
            }),
        }
    }

    fn to_text(&self) -> String {
        match self {
            Self::Check => "ELR(1) parser generation: ready\n".to_owned(),
            Self::Scan(tokens) => tokens
                .iter()
                .map(|token| {
                    format!(
                        "token {} rule {} bytes {}..{} lexeme {:?}\n",
                        token.terminal, token.rule, token.span.start, token.span.end, token.lexeme
                    )
                })
                .collect(),
            Self::Corpus(value) => corpus::text(value),
            Self::RecipeSearch(value) => recipe::cli::text_report(value),
            Self::Search {
                matches,
                captures_only,
            } => search_text(matches, *captures_only),
            Self::Parse(events) => events
                .iter()
                .map(|event| match event {
                    Observation::Terminal {
                        terminal,
                        span: Some(span),
                    } => format!("terminal {terminal} bytes {}..{}\n", span.start, span.end),
                    Observation::Terminal {
                        terminal,
                        span: None,
                    } => {
                        format!("terminal {terminal} (span unavailable)\n")
                    }
                    Observation::Reduction { component, arity } => {
                        format!("reduce {component} arity {arity}\n")
                    }
                    Observation::Accepted => "accepted\n".to_owned(),
                })
                .collect(),
        }
    }
}

fn observation_json(event: &Observation) -> Value {
    match event {
        Observation::Terminal { terminal, span } => {
            let mut result = json!({"type": "terminal", "terminal": terminal});
            if let Some(span) = span {
                result["span"] = json!({"start": span.start, "end": span.end});
            }
            result
        }
        Observation::Reduction { component, arity } => {
            json!({"type": "reduction", "component": component, "arity": arity})
        }
        Observation::Accepted => json!({"type": "accepted"}),
    }
}

fn structural_node_json(document: &StructuralDocument, id: usize) -> Value {
    let tree = document.tree();
    let node = tree.node(id).expect("query node belongs to this tree");
    let span = node
        .span()
        .map(|span| json!({"start": span.start, "end": span.end}));
    json!({
        "id": id,
        "kind": tree.kind(id),
        "category": if tree.is_terminal(id) == Some(true) { "terminal" } else { "component" },
        "span": span,
        "text": document.text(id),
    })
}

fn path_to_input(path: PathBuf) -> Result<String, ToolError> {
    path.into_os_string().into_string().map_err(|_| {
        ToolError::new(
            "io",
            "search input path contains non-UTF-8 text and cannot be reported safely",
        )
    })
}

/// Expand each argument in place: explicit files retain argument order, while
/// files beneath a directory are sorted by complete path before any source is read.
fn expand_search_inputs(inputs: &[String]) -> Result<Vec<String>, ToolError> {
    let mut expanded = Vec::new();
    for input in inputs {
        if input == "-" {
            expanded.push(input.clone());
            continue;
        }
        let path = Path::new(input);
        let metadata = fs::metadata(path).map_err(|error| {
            ToolError::new(
                "io",
                format!("could not inspect search input {input:?}: {error}"),
            )
        })?;
        if metadata.is_file() {
            expanded.push(input.clone());
        } else if metadata.is_dir() {
            let mut files = Vec::new();
            collect_directory_files(path, &mut files)?;
            files.sort_by(|left, right| left.as_os_str().cmp(right.as_os_str()));
            expanded.extend(
                files
                    .into_iter()
                    .map(path_to_input)
                    .collect::<Result<Vec<_>, _>>()?,
            );
        } else {
            return Err(ToolError::new(
                "io",
                format!("search input {input:?} is neither a regular file nor a directory"),
            ));
        }
    }
    Ok(expanded)
}

/// Walk only ordinary files and directories. Ignoring symlink entries prevents
/// recursive cycles and keeps directory expansion within the requested tree.
fn collect_directory_files(directory: &Path, output: &mut Vec<PathBuf>) -> Result<(), ToolError> {
    let entries = fs::read_dir(directory).map_err(|error| {
        ToolError::new(
            "io",
            format!("could not read input directory {directory:?}: {error}"),
        )
    })?;
    let mut entries = entries
        .map(|entry| {
            entry.map_err(|error| {
                ToolError::new(
                    "io",
                    format!("could not read an entry in {directory:?}: {error}"),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let entry_type = entry.file_type().map_err(|error| {
            ToolError::new(
                "io",
                format!("could not inspect search entry {:?}: {error}", entry.path()),
            )
        })?;
        if entry_type.is_dir() {
            collect_directory_files(&entry.path(), output)?;
        } else if entry_type.is_file() {
            output.push(entry.path());
        }
    }
    Ok(())
}

/// Resolve one search query source in its explicit mode: inline `--query` text is exact, while
/// `--query-file` goes through the shared file-dialect adapter (`#` line comments stripped to
/// their line endings). The query language has no string literals, so `#` cannot ambiguously
/// begin data in either mode; preserving line breaks keeps compiler error context readable.
fn query_source(query: &Option<String>, query_file: &Option<String>) -> Result<String, ToolError> {
    match (query, query_file) {
        (Some(text), None) => Ok(text.clone()),
        (None, Some(path)) => read_file(path, "query file")
            .map(|text| QueryFileSource::from_file_text(&text).into_text()),
        _ => Err(ToolError::new("internal", "invalid search query source")),
    }
}

fn search_inputs(
    grammar_path: &str,
    lexer_path: &str,
    query_text: &str,
    inputs: &[String],
) -> Result<Vec<Value>, ToolError> {
    let expanded_inputs = expand_search_inputs(inputs)?;
    let grammar_source = read_file(grammar_path, "grammar")?;
    let lexer_source_text = read_file(lexer_path, "lexer source")?;
    let parser = ParserPlan::build(&grammar_source).map_err(build_error)?;
    let structural = StructuralPlan::new(&parser);
    let syntax = compile_query(query_text)
        .map_err(|error| ToolError::new("query_syntax", error.to_string()))?;
    let pattern = structural
        .prepare_query(&syntax)
        .map_err(|error| ToolError::new("query_schema", error.to_string()))?;
    let scanner = scanner_plan(&lexer_source_text)?;
    let mut records = Vec::new();
    for path in &expanded_inputs {
        let source = read_input(path)?;
        let document = StructuralDocument::parse(&structural, &scanner, source).map_err(
            |error| match error {
                StructuralError::Parse(failure) => parse_failure(failure),
                other => ToolError::new("structural_view", other.to_string()),
            },
        )?;
        let mut input_matches = query(document.tree(), &pattern)
            .map_err(|error| ToolError::new("query_match", error.to_string()))?;
        // Core query order is deterministic tree traversal, useful to API callers.
        // The CLI instead presents roots by source byte, then shorter span, then
        // kind; stable ties retain the core order for equal-span embeddings.
        input_matches.sort_by(|left, right| {
            let tree = document.tree();
            let left_node = tree.node(left.root);
            let right_node = tree.node(right.root);
            let left_span = left_node.and_then(|node| node.span());
            let right_span = right_node.and_then(|node| node.span());
            let left_key = left_span.map_or((1, 0, 0), |span| (0, span.start, span.end));
            let right_key = right_span.map_or((1, 0, 0), |span| (0, span.start, span.end));
            left_key
                .cmp(&right_key)
                .then_with(|| tree.kind(left.root).cmp(&tree.kind(right.root)))
        });
        for matched in input_matches {
            let captures = matched
                .captures
                .iter()
                .map(|(name, id)| {
                    json!({
                        "name": name,
                        "node": structural_node_json(&document, *id),
                    })
                })
                .collect::<Vec<_>>();
            let matched_nodes = matched
                .matched_nodes
                .iter()
                .map(|id| structural_node_json(&document, *id))
                .collect::<Vec<_>>();
            records.push(json!({
                "source": path,
                "root": structural_node_json(&document, matched.root),
                "matched_nodes": matched_nodes,
                "captures": captures,
            }));
        }
    }
    Ok(records)
}

fn recipe_run_error_to_tool(error: RecipeRunError) -> ToolError {
    // Grammar-source diagnostics gain a typed span in the library API, but the
    // established CLI protocol did not emit one for parser-build failures.
    let span = match &error {
        RecipeRunError::GrammarBuild { .. } | RecipeRunError::LexerSourceInvalid { .. } => None,
        _ => error.span().map(|span| TargetSpan {
            start: span.start,
            end: span.end,
        }),
    };
    ToolError {
        kind: error.code(),
        message: error.message().to_owned(),
        span,
        details: error.details().cloned(),
    }
}

fn execute(command: &Command) -> Result<Report, ToolError> {
    match command {
        Command::Corpus {
            manifest, evidence, ..
        } => corpus::run(manifest, *evidence).map(Report::Corpus),
        Command::Search {
            grammar,
            lexer,
            query,
            query_file,
            recipe_file,
            inputs,
            captures_only,
            ..
        } => {
            if let Some(recipe_file) = recipe_file {
                recipe::cli::search_inputs(grammar, lexer, recipe_file, inputs)
                    .map_err(recipe_run_error_to_tool)
                    .map(Report::RecipeSearch)
            } else {
                let query_text = query_source(query, query_file)?;
                let matches = search_inputs(grammar, lexer, &query_text, inputs)?;
                Ok(Report::Search {
                    matches,
                    captures_only: *captures_only,
                })
            }
        }
        Command::Check { grammar, .. } => {
            let source = read_file(grammar, "grammar")?;
            ParserPlan::build(&source).map_err(build_error)?;
            Ok(Report::Check)
        }
        Command::Scan { lexer, input, .. } => {
            let lexer = read_file(lexer, "lexer source")?;
            let input = read_input(input)?;
            scan_input(&input, &scanner_plan(&lexer)?).map(Report::Scan)
        }
        Command::Parse {
            grammar,
            lexer,
            input,
            ..
        } => {
            let grammar_source = read_file(grammar, "grammar")?;
            let lexer_source_text = read_file(lexer, "lexer source")?;
            let input = read_input(input)?;
            let parser = ParserPlan::build(&grammar_source).map_err(build_error)?;
            let plan = scanner_plan(&lexer_source_text)?;
            let mut scanner = GlobalScanner::new(&input, &plan);
            let mut events = EventLog(Vec::new());
            parser
                .parse_observed(&mut scanner, &mut events)
                .map_err(parse_failure)?;
            Ok(Report::Parse(events.0))
        }
    }
}

fn main() -> ExitCode {
    let arguments = env::args().skip(1).collect::<Vec<_>>();
    if arguments
        .first()
        .is_some_and(|argument| argument == "grammar-self")
    {
        return pyglot_lab::grammar_self::cli::run(&arguments[1..]);
    }
    match parse_arguments(&arguments) {
        Ok(None) => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Some(command)) => match execute(&command) {
            Ok(report) => {
                if command.format() == OutputFormat::Json {
                    println!("{}", report.to_json());
                } else {
                    print!("{}", report.to_text());
                }
                if matches!(&report, Report::Corpus(value) if value["failed"].as_u64().unwrap_or(1) > 0)
                    || matches!(&report, Report::Search { matches, .. } if matches.is_empty())
                    || matches!(&report, Report::RecipeSearch(value) if value["match_count"].as_u64().unwrap_or(1) == 0)
                {
                    ExitCode::FAILURE
                } else {
                    ExitCode::SUCCESS
                }
            }
            Err(error) => {
                if command.format() == OutputFormat::Json {
                    println!("{}", error.to_json(command.mode()));
                } else {
                    eprintln!("pyglot-lab: {}", error.to_text());
                }
                if matches!(command, Command::Search { .. }) {
                    ExitCode::from(2)
                } else {
                    ExitCode::FAILURE
                }
            }
        },
        Err(error) => {
            eprintln!("pyglot-lab: {error}");
            if arguments
                .first()
                .is_some_and(|argument| argument == "search")
            {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// Captured source text that already looks quoted stays raw. Triggering quoting
    /// on quotation marks would escape every string literal token in the output, and
    /// the cost of the resulting rawness is that the form cannot be decoded from its
    /// own delimiters; the JSON report is the machine readable channel.
    #[test]
    fn captured_text_that_already_looks_quoted_stays_raw() {
        assert_eq!(display_line_safe_text("\"one\""), "\"one\"");
        let literal = "\"\\n\"";
        assert_eq!(display_line_safe_text(literal), literal);
        let real_break = "\"\n\"";
        assert_eq!(display_line_safe_text(real_break), "\"\\\"\\n\\\"\"");
        assert_eq!(display_line_safe_text(real_break).lines().count(), 1);
    }

    /// Anti-spoofing is part of the contract: characters that occupy no visible cell
    /// are reported visibly, while an ordinary character outside the basic multilingual
    /// plane stays raw because it cannot spoof anything.
    #[test]
    fn invisible_format_characters_stay_visible() {
        for character in ['\u{200b}', '\u{00ad}', '\u{2060}', '\u{feff}'] {
            let rendered = display_line_safe_text(&format!("a{character}b"));
            assert!(rendered.starts_with('"'), "{rendered}");
            assert!(!rendered.contains(character), "{rendered}");
            assert_eq!(rendered.lines().count(), 1);
        }
        assert_eq!(display_line_safe_text("a\u{1f600}b"), "a\u{1f600}b");
    }

    use super::{display_line_safe_text, parse_arguments, Command, OutputFormat};

    #[test]
    fn search_requires_one_query_source_and_supports_multiple_files() {
        let parsed = parse_arguments(&[
            "search".into(),
            "--grammar".into(),
            "g.pyglot".into(),
            "--lexer".into(),
            "l.pyglot".into(),
            "--query".into(),
            "(Member) @m".into(),
            "--input".into(),
            "a.json".into(),
            "--input".into(),
            "b.json".into(),
            "--format".into(),
            "json".into(),
        ])
        .unwrap();
        assert_eq!(
            parsed,
            Some(Command::Search {
                grammar: "g.pyglot".into(),
                lexer: "l.pyglot".into(),
                query: Some("(Member) @m".into()),
                query_file: None,
                recipe_file: None,
                inputs: vec!["a.json".into(), "b.json".into()],
                captures_only: false,
                format: OutputFormat::Json,
            })
        );
        assert!(parse_arguments(&[
            "search".into(),
            "--grammar".into(),
            "g".into(),
            "--lexer".into(),
            "l".into(),
            "--query".into(),
            "(X)".into(),
            "--query-file".into(),
            "q".into(),
            "--input".into(),
            "x".into(),
        ])
        .is_err());
    }

    #[test]
    fn recipe_search_has_a_distinct_mode_and_exactly_one_query_source() {
        let parsed = parse_arguments(&[
            "search".into(),
            "--grammar".into(),
            "g.pyglot".into(),
            "--lexer".into(),
            "l.pyglot".into(),
            "--recipe".into(),
            "recipe.json".into(),
            "--input".into(),
            "a.json".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(parsed.mode(), "search_recipe");
        assert!(matches!(
            parsed,
            Command::Search {
                query: None,
                query_file: None,
                recipe_file: Some(_),
                ..
            }
        ));
        assert!(parse_arguments(&[
            "search".into(),
            "--grammar".into(),
            "g".into(),
            "--lexer".into(),
            "l".into(),
            "--recipe".into(),
            "recipe.json".into(),
            "--query".into(),
            "(X)".into(),
            "--input".into(),
            "x".into(),
        ])
        .is_err());
        assert!(parse_arguments(&[
            "search".into(),
            "--grammar".into(),
            "g".into(),
            "--lexer".into(),
            "l".into(),
            "--recipe".into(),
            "recipe.json".into(),
            "--input".into(),
            "x".into(),
            "--captures-only".into(),
        ])
        .is_err());
    }

    #[test]
    fn file_and_stdin_channels_and_output_format_are_explicit() {
        assert_eq!(
            parse_arguments(&[
                "scan".into(),
                "lexer.pyglot".into(),
                "--input".into(),
                "-".into(),
                "--format".into(),
                "json".into(),
            ]),
            Ok(Some(Command::Scan {
                lexer: "lexer.pyglot".into(),
                input: "-".into(),
                format: OutputFormat::Json,
            }))
        );
        assert!(parse_arguments(&["scan".into(), "-".into()]).is_err());
        assert!(parse_arguments(&[
            "parse".into(),
            "grammar".into(),
            "--lexer".into(),
            "--input".into(),
            "-".into(),
            "extra".into(),
        ])
        .is_err());
    }

    // File-dialect comment stripping lives in `pyglot_lab::query_file` with its own coordinate
    // and divergence tests; this module keeps only the CLI display-safety behavior.
    #[test]
    fn display_line_safe_text_escapes_control_characters_and_line_terminators() {
        assert_eq!(display_line_safe_text("plain λ"), "plain λ");
        let multiline = display_line_safe_text(&format!("line 1{}line 2", char::from(10)));
        assert!(multiline.starts_with('"') && multiline.ends_with('"'));
        let escaped_newline = format!("{}n", char::from(92));
        assert!(multiline.contains(&escaped_newline));
        assert!(!multiline.contains(char::from(10)));
        let control = display_line_safe_text(&format!("a{}b", char::from(0x1b)));
        assert!(!control.contains(char::from(0x1b)));
        assert!(control.contains("1b"));

        let separators = [10, 0x1b, 0x85, 0x2028, 0x2029];
        let unsafe_path: String = separators
            .iter()
            .map(|codepoint| char::from_u32(*codepoint).unwrap())
            .collect();
        let safe_path = display_line_safe_text(&unsafe_path);
        assert!(safe_path.starts_with('"') && safe_path.ends_with('"'));
        for codepoint in separators {
            assert!(!safe_path.contains(char::from_u32(codepoint).unwrap()));
        }
        for escaped in [r"\u{1b}", r"\u{85}", r"\u{2028}", r"\u{2029}"] {
            assert!(safe_path.contains(escaped));
        }
    }
}
