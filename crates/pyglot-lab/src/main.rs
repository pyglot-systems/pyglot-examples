use std::env;
use std::fs;
use std::io::{self, Read};
use std::process::ExitCode;

use pyglot::lex::{GlobalScanner, GlobalScannerPlan};
use pyglot::lexer_source;
use pyglot::parser::{
    ParseFailure, ParseFailureKind, ParserBuildError, ParserConflictKind, ParserPlan,
    SourceParseEvent, SourceParseObserver,
};
use pyglot::pilot::token::TargetSpan;
use pyglot::pilot::types::{NoTokenCause, TokenSource};
use pyglot::structural::{
    compile_query, query, StructuralDocument, StructuralError, StructuralPlan,
};
use serde_json::{json, Value};

mod corpus;

const USAGE: &str = "Usage:\n  pyglot-lab check GRAMMAR.pyglot [--format text|json]\n  pyglot-lab scan LEXER_SOURCE --input FILE|- [--format text|json]\n  pyglot-lab parse GRAMMAR.pyglot --lexer LEXER_SOURCE --input FILE|- [--format text|json]\n  pyglot-lab search --grammar FILE --lexer FILE (--query EXPR|--query-file FILE) --input FILE [--input FILE ...] [--format text|json]\n  pyglot-lab corpus CORPUS.json [--format text|json]\n\nGrammar and lexer descriptions are read from files. Search processes each input with the same\nuser-supplied language descriptions and emits grouped captures with checked byte spans. Use\n--input - for stdin. JSON output uses protocol version 1. Search exits 0 on matches, 1 on no\nmatches, and 2 on query, grammar, lexical, or input errors.\n";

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
        format: OutputFormat,
    },
    Search {
        grammar: String,
        lexer: String,
        query: Option<String>,
        query_file: Option<String>,
        inputs: Vec<String>,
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
    let mut inputs = Vec::new();
    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        let value = arguments
            .get(index + 1)
            .ok_or_else(|| format!("missing value for {option}"))?;
        match option {
            "--grammar" if grammar.replace(value.clone()).is_none() => {}
            "--lexer" if lexer.replace(value.clone()).is_none() => {}
            "--query" if query.replace(value.clone()).is_none() => {}
            "--query-file" if query_file.replace(value.clone()).is_none() => {}
            "--input" => inputs.push(value.clone()),
            "--grammar" | "--lexer" | "--query" | "--query-file" => {
                return Err(format!("{option} may be specified once"))
            }
            _ => return Err(format!("unknown search option {option:?}")),
        }
        index += 2;
    }
    let grammar = grammar.ok_or_else(|| "search requires --grammar FILE".to_owned())?;
    let lexer = lexer.ok_or_else(|| "search requires --lexer FILE".to_owned())?;
    if query.is_some() == query_file.is_some() {
        return Err("search requires exactly one of --query or --query-file".to_owned());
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
        inputs,
        format,
    })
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
        Some("corpus") if arguments.len() == 2 => Ok(Some(Command::Corpus {
            manifest: arguments[1].clone(),
            format,
        })),
        Some("search") => parse_search_arguments(&arguments[1..], format).map(Some),
        Some("check" | "scan" | "parse" | "corpus") => Err(USAGE.trim_end().to_owned()),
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
            "protocol": 1,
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

fn scanner_plan(source: &str) -> Result<GlobalScannerPlan, ToolError> {
    let spec = lexer_source::parse(source)
        .map_err(|error| ToolError::new("lexer_source", format!("{error:?}")))?;
    GlobalScannerPlan::build_default(&spec)
        .map_err(|error| ToolError::new("scanner_build", format!("{error:?}")))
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
                        "participants": conflict.participant_count,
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
    Search(Vec<Value>),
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
            Self::Search(matches) => json!({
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
            Self::Search(matches) => {
                if matches.is_empty() {
                    return "no matches\n".to_owned();
                }
                matches
                    .iter()
                    .map(|value| {
                        let path = value["source"].as_str().unwrap_or("<input>");
                        let start = value["root"]["span"]["start"].as_u64();
                        let end = value["root"]["span"]["end"].as_u64();
                        let location = match (start, end) {
                            (Some(start), Some(end)) => format!("{path}:{start}..{end}"),
                            _ => format!("{path}:(span unavailable)"),
                        };
                        let root = value["root"]["kind"].as_str().unwrap_or("?");
                        let captures = value["captures"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|capture| {
                                format!(
                                    "@{}={:?}",
                                    capture["name"].as_str().unwrap_or("?"),
                                    capture["node"]["text"]
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        format!("{location} {root} {captures}\n")
                    })
                    .collect()
            }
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

fn search_inputs(
    grammar_path: &str,
    lexer_path: &str,
    query_text: &str,
    inputs: &[String],
) -> Result<Vec<Value>, ToolError> {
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
    for path in inputs {
        let source = read_input(path)?;
        let document = StructuralDocument::parse(&structural, &scanner, source).map_err(
            |error| match error {
                StructuralError::Parse(failure) => parse_failure(failure),
                other => ToolError::new("structural_view", other.to_string()),
            },
        )?;
        for matched in query(document.tree(), &pattern)
            .map_err(|error| ToolError::new("query_match", error.to_string()))?
        {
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

fn execute(command: &Command) -> Result<Report, ToolError> {
    match command {
        Command::Corpus { manifest, .. } => corpus::run(manifest).map(Report::Corpus),
        Command::Search {
            grammar,
            lexer,
            query,
            query_file,
            inputs,
            ..
        } => {
            let query_text = match (query, query_file) {
                (Some(text), None) => text.clone(),
                (None, Some(path)) => read_file(path, "query")?,
                _ => return Err(ToolError::new("internal", "invalid search query source")),
            };
            search_inputs(grammar, lexer, &query_text, inputs).map(Report::Search)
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
                    || matches!(&report, Report::Search(matches) if matches.is_empty())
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
    use super::{parse_arguments, Command, OutputFormat};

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
                inputs: vec!["a.json".into(), "b.json".into()],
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
}
