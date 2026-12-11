use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
};

use csharp_modernize::{
    ByteSpan, CSharpFrontend, CandidateEvidence, ComponentCapture, CoverageIssue, Diagnostic,
    FoldingRange, LexStatus, NavigationTarget, OutlineSymbol, ParseStatus, SyntaxElement,
    SyntaxNode, TokenClass,
};
use serde_json::Value;

pub(crate) const MAX_CSHARP_INPUT_BYTES: usize = 64 * 1024;
pub(crate) const MAX_VISIBLE_TOKENS: usize = 10_000;
pub(crate) const MAX_VISIBLE_ROWS: usize = 5_000;

/// One owned token copied from the package report for asynchronous UI delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DisplayToken {
    pub terminal: String,
    pub class: TokenClass,
    pub span: ByteSpan,
    pub lexeme: String,
    pub navigation: Option<NavigationTarget>,
}

/// One owned modernization candidate; spans retain their distinct finding/edit roles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DisplayCandidate {
    pub rule: &'static str,
    pub code: &'static str,
    pub finding_span: ByteSpan,
    pub captures: Vec<csharp_modernize::NamedCapture>,
    pub edit: csharp_modernize::Edit,
    pub evidence: CandidateEvidence,
    pub rationale: String,
}

/// Source-derived C# data needed by the workbench, detached from borrowed reports.
#[derive(Clone, Debug, Default)]
pub(crate) struct CSharpAnalysis {
    pub source_bytes: usize,
    pub input_limit: Option<String>,
    pub setup_error: Option<String>,
    pub lex_status: Option<LexStatus>,
    pub parse_status: Option<ParseStatus>,
    pub tokens: Vec<DisplayToken>,
    pub root: Option<SyntaxNode>,
    pub diagnostics: Vec<Diagnostic>,
    pub coverage_issues: Vec<CoverageIssue>,
    pub component_captures: Vec<ComponentCapture>,
    pub symbols: Vec<OutlineSymbol>,
    pub folds: Vec<FoldingRange>,
    pub candidates: Vec<DisplayCandidate>,
    pub preview_source: Option<String>,
}

/// Capability-corpus case and its source. Oracle metadata describes the selected
/// checked-in fixture only; it is not recomputed for edited workbench text.
#[derive(Clone, Debug)]
pub(crate) struct CapabilityExample {
    pub id: String,
    pub source: String,
    pub fixture: String,
    pub syntax_baseline: String,
    pub syntax_validity: String,
    pub compiler_status: String,
    pub compiler_diagnostics: Vec<String>,
    pub oracle_summary: Option<String>,
    pub expected_parse_status: String,
    pub semantic_analysis: String,
    pub note: Option<String>,
}

impl CapabilityExample {
    pub fn label(&self) -> String {
        if self.id == "tutorial-sample" {
            "Tutorial sample (sample.cs)".to_owned()
        } else {
            self.id.replace('-', " ")
        }
    }
}

/// Reads the package-owned tutorial sample and the one shared capability manifest.
/// Manifest paths are trusted repository data, but are still constrained beneath the
/// capability directory so an edited example cannot turn the UI into a file reader.
pub(crate) fn load_capability_examples() -> Result<Vec<CapabilityExample>, String> {
    let package_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../csharp-modernize");
    let sample_path = package_root.join("fixtures/sample.cs");
    let sample = fs::read_to_string(&sample_path)
        .map_err(|error| format!("could not read shared tutorial sample: {error}"))?;
    let manifest_path = package_root.join("fixtures/capabilities/corpus.json");
    let manifest_text = fs::read_to_string(&manifest_path)
        .map_err(|error| format!("could not read shared capability corpus: {error}"))?;
    let manifest: Value = serde_json::from_str(&manifest_text)
        .map_err(|error| format!("invalid shared capability corpus: {error}"))?;
    let syntax_baseline = manifest["csharp_syntax_baseline"]
        .as_str()
        .ok_or_else(|| "capability corpus omits csharp_syntax_baseline".to_owned())?
        .to_owned();
    let capability_dir = package_root.join("fixtures/capabilities");
    let canonical_root = capability_dir
        .canonicalize()
        .map_err(|error| format!("could not resolve capability fixture directory: {error}"))?;
    let mut examples = vec![CapabilityExample {
        id: "tutorial-sample".to_owned(),
        source: sample,
        fixture: "fixtures/sample.cs".to_owned(),
        syntax_baseline: syntax_baseline.clone(),
        syntax_validity: "not independently checked".to_owned(),
        compiler_status: "not_run".to_owned(),
        compiler_diagnostics: Vec::new(),
        oracle_summary: None,
        expected_parse_status: "not_in_corpus".to_owned(),
        semantic_analysis: "not_performed".to_owned(),
        note: Some(
            "Shared evolving tutorial source; compiler validity is not asserted.".to_owned(),
        ),
    }];

    let cases = manifest["cases"]
        .as_array()
        .ok_or_else(|| "capability corpus omits cases array".to_owned())?;
    for case in cases {
        let id = case["id"]
            .as_str()
            .ok_or_else(|| "capability case omits id".to_owned())?;
        let relative_fixture = case["fixture"]
            .as_str()
            .ok_or_else(|| format!("capability case {id:?} omits fixture"))?;
        let relative_path = Path::new(relative_fixture);
        if relative_path.is_absolute()
            || relative_path
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(format!(
                "capability fixture path is not a plain relative path: {relative_fixture:?}"
            ));
        }
        let fixture_path = capability_dir.join(relative_path);
        let canonical_fixture = fixture_path
            .canonicalize()
            .map_err(|error| format!("could not resolve capability fixture {id:?}: {error}"))?;
        if !canonical_fixture.starts_with(&canonical_root) {
            return Err(format!(
                "capability fixture escapes its package directory: {relative_fixture:?}"
            ));
        }
        let source = fs::read_to_string(&canonical_fixture)
            .map_err(|error| format!("could not read capability fixture {id:?}: {error}"))?;
        let compiler = &case["compiler"];
        let diagnostics = compiler["diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|diagnostic| {
                let code = diagnostic["id"].as_str().unwrap_or("unknown code");
                let severity = diagnostic["severity"]
                    .as_str()
                    .unwrap_or("unknown severity");
                let message = diagnostic["message"].as_str().unwrap_or("no message");
                let span = &diagnostic["span"];
                match (
                    span["coordinate"].as_str(),
                    span["start"].as_u64(),
                    span["end"].as_u64(),
                ) {
                    (Some(coordinate), Some(start), Some(end)) => {
                        format!("{code} {severity} ({coordinate} {start}..{end}): {message}")
                    }
                    _ => format!("{code} {severity}: {message}"),
                }
            })
            .collect();
        let oracle_summary = case["compiler"]["oracle"].as_object().map(|oracle| {
            let product = oracle
                .get("product")
                .and_then(Value::as_str)
                .unwrap_or("oracle");
            let package = oracle
                .get("package_version")
                .and_then(Value::as_str)
                .unwrap_or("unknown package");
            let assembly = oracle
                .get("assembly_version")
                .and_then(Value::as_str)
                .unwrap_or("unknown assembly");
            let language = oracle
                .get("language_version")
                .and_then(Value::as_str)
                .unwrap_or("unknown language version");
            format!("{product} {package} (assembly {assembly}), {language}")
        });
        examples.push(CapabilityExample {
            id: id.to_owned(),
            source,
            fixture: relative_fixture.to_owned(),
            syntax_baseline: syntax_baseline.clone(),
            syntax_validity: case["csharp_syntax"]
                .as_str()
                .unwrap_or("unspecified")
                .to_owned(),
            compiler_status: compiler["status"]
                .as_str()
                .unwrap_or("unspecified")
                .to_owned(),
            compiler_diagnostics: diagnostics,
            oracle_summary,
            expected_parse_status: case["frontend"]["parse_status"]
                .as_str()
                .unwrap_or("unspecified")
                .to_owned(),
            semantic_analysis: case["frontend"]["semantic_analysis"]
                .as_str()
                .unwrap_or("unspecified")
                .to_owned(),
            note: case["note"].as_str().map(str::to_owned),
        });
    }
    Ok(examples)
}

/// Runs the shared package API and detaches only presentation data. Parsing and
/// modernization stay in `csharp-modernize`; this adapter does not recognize C#.
pub(crate) fn analyze_csharp(frontend: &CSharpFrontend, source: &str) -> CSharpAnalysis {
    if source.len() > MAX_CSHARP_INPUT_BYTES {
        return CSharpAnalysis {
            source_bytes: source.len(),
            input_limit: Some(format!(
                "C# input exceeds the {MAX_CSHARP_INPUT_BYTES}-byte workbench limit"
            )),
            ..CSharpAnalysis::default()
        };
    }

    let report = frontend.parse(source);
    let candidates = frontend.modernization_candidates(&report);
    let preview = frontend.modernize(source);
    let mut tokens = Vec::with_capacity(report.lex.tokens.len());
    for token in &report.lex.tokens {
        let navigation = (tokens.len() < MAX_VISIBLE_TOKENS)
            .then(|| frontend.navigate_syntax(&report, token.span.start))
            .flatten();
        tokens.push(DisplayToken {
            terminal: token.terminal.clone(),
            class: token.class,
            span: token.span,
            lexeme: token.lexeme.to_owned(),
            navigation,
        });
    }

    let mut component_names = BTreeSet::new();
    if let Some(root) = report.root.as_ref() {
        collect_component_names(root, &mut component_names);
    }
    let mut component_captures = component_names
        .iter()
        .flat_map(|component| frontend.component_captures(&report, component))
        .collect::<Vec<_>>();
    component_captures.sort_by_key(|capture| {
        (
            capture.span.map_or(usize::MAX, |span| span.start),
            capture.component.clone(),
            capture.occurrence,
        )
    });
    let display_candidates = candidates
        .into_iter()
        .map(|candidate| DisplayCandidate {
            rule: candidate.rule,
            code: candidate.code,
            finding_span: candidate.finding_span,
            captures: candidate.captures,
            edit: candidate.edit,
            evidence: candidate.evidence,
            rationale: candidate.rationale,
        })
        .collect();

    CSharpAnalysis {
        source_bytes: source.len(),
        input_limit: None,
        setup_error: None,
        lex_status: Some(report.lex.status),
        parse_status: Some(report.status),
        tokens,
        root: report.root.clone(),
        diagnostics: report.diagnostics.clone(),
        coverage_issues: report.coverage_issues.clone(),
        component_captures,
        symbols: frontend.outline_symbols(&report),
        folds: frontend.folding_ranges(&report),
        candidates: display_candidates,
        preview_source: Some(preview.source),
    }
}

fn collect_component_names(node: &SyntaxNode, output: &mut BTreeSet<String>) {
    output.insert(node.kind.clone());
    let mut pending = node
        .children
        .iter()
        .filter_map(|element| match element {
            SyntaxElement::Node(child) => Some(child.as_ref()),
            SyntaxElement::Token(_) => None,
        })
        .collect::<Vec<_>>();
    while let Some(node) = pending.pop() {
        output.insert(node.kind.clone());
        pending.extend(node.children.iter().filter_map(|element| match element {
            SyntaxElement::Node(child) => Some(child.as_ref()),
            SyntaxElement::Token(_) => None,
        }));
    }
}

/// Shared immutable preparation for visualizer tests in this test binary.
/// Each analysis still owns its scanner, observer, tree, and report state.
#[cfg(test)]
pub(crate) fn test_frontend() -> &'static CSharpFrontend {
    static FRONTEND: std::sync::OnceLock<CSharpFrontend> = std::sync::OnceLock::new();
    FRONTEND.get_or_init(|| CSharpFrontend::new().expect("shared C# plans build"))
}

#[cfg(test)]
mod tests {
    use super::test_frontend as frontend;
    use super::*;

    #[test]
    fn visualizer_cases_match_shared_capability_manifest() {
        let examples = load_capability_examples().expect("shared fixtures load");
        // The count is derived from the shared manifest, not hardcoded: one
        // evolving sample plus one example per manifest case.
        let manifest_text = std::fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../csharp-modernize/fixtures/capabilities/corpus.json"),
        )
        .expect("capability manifest reads");
        let manifest: serde_json::Value =
            serde_json::from_str(&manifest_text).expect("capability manifest parses");
        let case_count = manifest["cases"]
            .as_array()
            .expect("capability manifest has a cases array")
            .len();
        let case_examples = examples
            .iter()
            .filter(|example| example.id != "tutorial-sample")
            .count();
        assert_eq!(case_examples, case_count, "one example per manifest case");
        assert_eq!(examples.len(), 1 + case_count);
        let frontend = frontend();
        for example in examples
            .iter()
            .filter(|example| example.id != "tutorial-sample")
        {
            let analysis = analyze_csharp(frontend, &example.source);
            assert_eq!(
                format!("{:?}", analysis.parse_status.expect("parsed")),
                example.expected_parse_status,
                "{}: {:?}",
                example.id,
                analysis.diagnostics
            );
            // The frontend invariant: parsing is attempted only after a complete
            // lexical pass, so a pre-parse rejection carries a partial lex.
            let expected_lex = if example.expected_parse_status == "NotAttempted" {
                LexStatus::Partial
            } else {
                LexStatus::Complete
            };
            assert_eq!(analysis.lex_status, Some(expected_lex), "{}", example.id);
            // The workbench never publishes a partial tree: a root exists only
            // on strict full-buffer acceptance.
            if analysis.parse_status == Some(ParseStatus::AcceptedSubset) {
                assert!(
                    analysis.root.is_some(),
                    "{}: an accepted source publishes a root",
                    example.id
                );
            } else {
                assert!(
                    analysis.root.is_none(),
                    "{}: a rejected source publishes no root",
                    example.id
                );
            }
            if example.id == "return-without-expression" {
                assert_eq!(example.syntax_validity, "valid");
                assert_eq!(example.compiler_status, "invalid");
                assert_eq!(example.compiler_diagnostics.len(), 1);
                assert!(example.compiler_diagnostics[0].starts_with("CS0126 error (UTF-16 36..42)"));
                assert_eq!(
                    example.oracle_summary.as_deref(),
                    Some("Microsoft.CodeAnalysis.CSharp 2.3.0 (assembly 2.3.0.0), CSharp1")
                );
                assert!(analysis.diagnostics.is_empty());
            }
            if example.id == "expression-bodied-property" || example.id == "generic-type" {
                assert_eq!(analysis.parse_status, Some(ParseStatus::NotAccepted));
                assert!(
                    !analysis.tokens.is_empty(),
                    "rejected source still has lexical evidence"
                );
            }
        }
    }

    #[test]
    fn rejected_subset_retains_generated_tokens_and_typed_coverage() {
        let frontend = frontend();
        let source = "class C { void M() { goto(1); } }";
        let analysis = analyze_csharp(frontend, source);
        assert_eq!(analysis.lex_status, Some(LexStatus::Complete));
        assert_eq!(analysis.parse_status, Some(ParseStatus::NotAccepted));
        assert!(analysis.root.is_none());
        assert!(!analysis.tokens.is_empty());
        assert!(analysis
            .diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.code.as_str() == "csharp.parse.unexpected_token" }));
        assert!(analysis
            .coverage_issues
            .iter()
            .any(|issue| { issue.code.as_str() == "csharp.coverage.unsupported_construct" }));
    }

    #[test]
    fn byte_selections_and_tree_extents_refer_only_to_the_exact_snapshot() {
        let frontend = frontend();
        let source = "// λ\nclass C { int x; }";
        let analysis = analyze_csharp(frontend, source);
        assert_eq!(analysis.parse_status, Some(ParseStatus::AcceptedSubset));
        let unicode = analysis
            .tokens
            .iter()
            .find(|token| token.lexeme == "// λ")
            .unwrap();
        assert_eq!(
            &source[unicode.span.start..unicode.span.end],
            unicode.lexeme
        );
        assert_eq!(unicode.span.end, "// λ".len());
        fn check(node: &SyntaxNode, source: &str) {
            if let Some(span) = node.span {
                assert!(span.start <= span.end);
                assert!(source.get(span.start..span.end).is_some());
            }
            for child in &node.children {
                match child {
                    SyntaxElement::Node(child) => check(child, source),
                    SyntaxElement::Token(_) => {}
                }
            }
        }
        check(analysis.root.as_ref().unwrap(), source);
    }

    #[test]
    fn preview_keeps_candidate_finding_capture_and_edit_roles_distinct_and_writes_nothing() {
        let frontend = frontend();
        let source = include_str!("../../csharp-modernize/fixtures/sample.cs");
        let original = source.to_owned();
        let analysis = analyze_csharp(frontend, source);
        assert_eq!(source, original);
        assert!(!analysis.candidates.is_empty());
        assert!(analysis.candidates.iter().all(|candidate| {
            candidate.finding_span.start <= candidate.finding_span.end
                && candidate.edit.start <= candidate.edit.end
                && candidate.edit.end <= source.len()
                && !candidate.captures.is_empty()
                && candidate.evidence == CandidateEvidence::SyntacticPatternOnly
        }));
        let preview = analysis.preview_source.as_ref().unwrap();
        assert_eq!(preview.as_str(), frontend.modernize(source).source.as_str());
        assert_ne!(preview, source);
        assert!(preview.contains("Widget item = new();"));
        assert!(preview.contains("Widget configured = new Widget(1);"));
    }

    #[test]
    fn oversized_source_is_rejected_before_frontend_artifacts_are_retained() {
        let frontend = frontend();
        let source = "a".repeat(MAX_CSHARP_INPUT_BYTES + 1);
        let analysis = analyze_csharp(frontend, &source);
        assert!(analysis.input_limit.is_some());
        assert_eq!(analysis.source_bytes, source.len());
        assert!(analysis.tokens.is_empty());
        assert!(analysis.root.is_none());
        assert!(analysis.preview_source.is_none());
    }

    #[test]
    fn shared_tutorial_sample_supplies_outline_captures_folds_and_navigation() {
        let examples = load_capability_examples().expect("shared fixtures load");
        let example = examples
            .iter()
            .find(|example| example.id == "tutorial-sample")
            .unwrap();
        let analysis = analyze_csharp(frontend(), &example.source);
        assert_eq!(analysis.parse_status, Some(ParseStatus::AcceptedSubset));
        assert!(analysis
            .symbols
            .iter()
            .any(|symbol| symbol.name == "Program"));
        assert!(analysis
            .symbols
            .iter()
            .any(|symbol| symbol.name == "Create"));
        assert!(analysis
            .folds
            .iter()
            .any(|fold| fold.kind == "TypeDeclaration"));
        assert!(analysis
            .component_captures
            .iter()
            .any(|capture| capture.component == "MethodDeclaration"));
        assert!(analysis
            .tokens
            .iter()
            .any(|token| token.navigation.is_some()));
    }
}
