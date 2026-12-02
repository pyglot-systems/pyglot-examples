use csharp_modernize::{CSharpFrontend, LexStatus, ParseStatus};
use serde_json::Value;
use std::{collections::HashSet, fs, path::Path};

fn parse_status(name: &str) -> ParseStatus {
    match name {
        "AcceptedSubset" => ParseStatus::AcceptedSubset,
        "NotAccepted" => ParseStatus::NotAccepted,
        "NotAttempted" => ParseStatus::NotAttempted,
        other => panic!("unknown frontend parse status {other:?}"),
    }
}

#[test]
fn shared_capability_corpus_separates_syntax_compilation_and_frontend_results() {
    let corpus: Value = serde_json::from_str(include_str!("../fixtures/capabilities/corpus.json"))
        .expect("capability manifest is valid JSON");
    assert_eq!(corpus["schema_version"], 1);
    assert_eq!(corpus["csharp_syntax_baseline"], "C# 12.0");

    let cases = corpus["cases"].as_array().expect("cases array");
    assert_eq!(cases.len(), 9);
    let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/capabilities");
    let frontend = CSharpFrontend::new().expect("shared scanner and grammar compile");
    let mut ids = HashSet::new();

    for case in cases {
        let id = case["id"].as_str().expect("case id");
        assert!(ids.insert(id), "duplicate capability id {id}");
        let fixture = case["fixture"].as_str().expect("fixture path");
        let source = fs::read_to_string(fixture_root.join(fixture))
            .unwrap_or_else(|error| panic!("read fixture {fixture}: {error}"));
        let expected = parse_status(
            case["frontend"]["parse_status"]
                .as_str()
                .expect("frontend parse status"),
        );
        let compiler_status = case["compiler"]["status"]
            .as_str()
            .expect("compiler status");
        assert!(matches!(compiler_status, "not_run" | "invalid"));
        let report = frontend.parse(&source);
        assert_eq!(report.lex.status, LexStatus::Complete, "{id}");
        assert_eq!(report.status, expected, "{id}: {:#?}", report.diagnostics);
        assert_eq!(
            case["frontend"]["semantic_analysis"], "not_performed",
            "the syntax frontend must not claim semantic analysis for {id}"
        );
        if expected == ParseStatus::AcceptedSubset {
            assert!(report.root.is_some(), "accepted case {id} publishes a root");
        } else {
            assert!(
                report.root.is_none(),
                "rejected case {id} publishes no root"
            );
        }

        match id {
            "expression-bodied-property" | "generic-type" => {
                assert_eq!(case["csharp_syntax"], "valid");
                assert_eq!(case["compiler"]["status"], "not_run");
                assert_eq!(expected, ParseStatus::NotAccepted);
                assert!(case["note"].as_str().unwrap().contains("coverage advances"));
            }
            "goto-invocation-invalid" => {
                assert_eq!(case["csharp_syntax"], "invalid");
                assert!(report.lex.tokens.iter().any(|token| {
                    token.terminal == "UNSUPPORTED_RESERVED_KEYWORD" && token.lexeme == "goto"
                }));
                assert!(report.coverage_issues.iter().any(|issue| {
                    issue.kind == csharp_modernize::CoverageIssueKind::KnownUnsupportedSyntax
                }));
            }
            "goto-label-valid-unsupported" => {
                assert_eq!(case["csharp_syntax"], "valid");
                assert!(report.lex.tokens.iter().any(|token| {
                    token.terminal == "UNSUPPORTED_RESERVED_KEYWORD" && token.lexeme == "goto"
                }));
            }
            "return-without-expression" => {
                assert_eq!(case["inline_example"], "class C { int M() { return; } }");
                let inline_report = frontend.parse(case["inline_example"].as_str().unwrap());
                assert_eq!(inline_report.status, ParseStatus::AcceptedSubset);
                assert_eq!(case["csharp_syntax"], "valid");
                assert_eq!(case["compiler"]["status"], "invalid");
                assert_eq!(case["compiler"]["diagnostics"][0]["id"], "CS0126");
                assert_eq!(case["compiler"]["diagnostics"][0]["severity"], "error");
                assert_eq!(
                    case["compiler"]["diagnostics"][0]["span"]["coordinate"],
                    "UTF-16"
                );
                assert_eq!(case["compiler"]["diagnostics"][0]["span"]["start"], 36);
                assert_eq!(case["compiler"]["diagnostics"][0]["span"]["end"], 42);
                assert_eq!(
                    case["compiler"]["oracle"]["product"],
                    "Microsoft.CodeAnalysis.CSharp"
                );
                assert_eq!(case["compiler"]["oracle"]["package_version"], "2.3.0");
                assert_eq!(case["compiler"]["oracle"]["assembly_version"], "2.3.0.0");
                assert_eq!(case["compiler"]["oracle"]["language_version"], "CSharp1");
                assert_eq!(
                    case["compiler"]["oracle"]["syntax_tree_diagnostics"]
                        .as_array()
                        .unwrap()
                        .len(),
                    0
                );
                assert_eq!(case["compiler"]["oracle"]["hasSyntaxErrors"], false);
                assert_eq!(
                    case["compiler"]["oracle"]["hasLanguageVersionErrors"],
                    false
                );
                assert_eq!(case["compiler"]["oracle"]["hasOtherCompilerErrors"], true);
                assert_eq!(expected, ParseStatus::AcceptedSubset);
                assert_eq!(
                    report.diagnostics.len(),
                    0,
                    "frontend syntax acceptance is separate from Roslyn compilation diagnostics"
                );
            }
            "incomplete-class" => assert_eq!(case["csharp_syntax"], "incomplete"),
            "add-precedence" | "auto-property" | "var-local" => {
                assert_eq!(case["csharp_syntax"], "valid");
                assert_eq!(case["compiler"]["status"], "not_run");
                assert_eq!(expected, ParseStatus::AcceptedSubset);
            }
            other => panic!("unrecognized capability case {other:?}"),
        }
    }

    assert_eq!(ids.len(), 9);
}
