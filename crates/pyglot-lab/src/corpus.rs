use crate::{build_error, parse_failure, read_file, scanner_plan, ToolError};
use pyglot::{
    lex::GlobalScanner,
    parser::{ParserPlan, SourceParseEvent, SourceParseObserver},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, path::Path};

#[derive(Deserialize)]
struct Manifest {
    grammar: String,
    lexer: String,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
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
struct Span {
    start: usize,
    end: usize,
}
struct Events;
impl SourceParseObserver for Events {
    fn on_event(&mut self, _: SourceParseEvent<'_>) {}
}

/// Executes a JSON corpus relative to its manifest, building immutable plans once.
pub(crate) fn run(path: &str) -> Result<Value, ToolError> {
    let manifest_path = Path::new(path);
    let base = manifest_path.parent().unwrap_or(Path::new("."));
    let text = fs::read_to_string(path)
        .map_err(|e| ToolError::new("io", format!("could not read corpus {path:?}: {e}")))?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|e| ToolError::new("corpus_format", e.to_string()))?;
    let grammar = read_file(&base.join(&manifest.grammar).to_string_lossy(), "grammar")?;
    let lexer = read_file(
        &base.join(&manifest.lexer).to_string_lossy(),
        "lexer source",
    )?;
    let parser = ParserPlan::build(&grammar).map_err(build_error)?;
    let scanner = scanner_plan(&lexer)?;
    let mut cases = Vec::new();
    let mut failures = 0;
    for case in manifest.cases {
        let input_path = base.join(&case.input);
        let input = fs::read_to_string(&input_path).map_err(|e| {
            ToolError::new(
                "io",
                format!("could not read case input {:?}: {e}", input_path),
            )
        })?;
        let mut source_scanner = GlobalScanner::new(&input, &scanner);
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
            && (case.accepted
                || case
                    .failure_kind
                    .as_deref()
                    .map_or(true, |v| Some(v) == actual_kind.as_deref()))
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
