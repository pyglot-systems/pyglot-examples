use crate::{build_error, parse_failure, read_file, scanner_plan, ToolError};
use pyglot::{
    lex::GlobalScanner,
    parser::{ParserPlan, SourceParseEvent, SourceParseObserver},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    grammar: String,
    lexer: String,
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

/// Executes a strict JSON corpus within its manifest directory, building plans once.
pub(crate) fn run(path: &str) -> Result<Value, ToolError> {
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
    let grammar_path = contained_file(manifest_root, &manifest.grammar, "grammar")?;
    let lexer_path = contained_file(manifest_root, &manifest.lexer, "lexer")?;
    let grammar = read_file(&grammar_path.to_string_lossy(), "grammar")?;
    let lexer = read_file(&lexer_path.to_string_lossy(), "lexer source")?;
    let parser = ParserPlan::build(&grammar).map_err(build_error)?;
    let scanner = scanner_plan(&lexer)?;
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
