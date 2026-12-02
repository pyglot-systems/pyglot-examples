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
    assert_eq!(cases.len(), 23);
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
        assert_eq!(report.status, expected, "{id}: {:#?}", report.diagnostics);
        match expected {
            // Parse is attempted only after a complete lexical pass.
            ParseStatus::NotAttempted => assert_eq!(
                report.lex.status,
                LexStatus::Partial,
                "{id}: a pre-parse rejection requires a stopped lexical pass"
            ),
            _ => assert_eq!(report.lex.status, LexStatus::Complete, "{id}"),
        }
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
            "string-terminator-cr-invalid"
            | "string-terminator-lf-invalid"
            | "string-terminator-nel-invalid"
            | "string-terminator-ls-invalid"
            | "string-terminator-ps-invalid"
            | "char-terminator-cr-invalid"
            | "char-terminator-lf-invalid"
            | "char-terminator-nel-invalid"
            | "char-terminator-ls-invalid"
            | "char-terminator-ps-invalid"
            | "char-supplementary-scalar-invalid"
            | "char-escape-supplementary-invalid" => {
                assert_eq!(case["csharp_syntax"], "invalid");
                assert_eq!(expected, ParseStatus::NotAttempted);
            }
            "object-initializer-colon-invalid" => {
                assert_eq!(case["csharp_syntax"], "invalid");
                assert_eq!(expected, ParseStatus::NotAccepted);
            }
            "object-initializer-parenless-valid-uncovered" => {
                assert_eq!(case["csharp_syntax"], "valid");
                assert_eq!(expected, ParseStatus::NotAccepted);
                assert!(case["note"].as_str().unwrap().contains("coverage advances"));
            }
            other => panic!("unrecognized capability case {other:?}"),
        }
    }

    assert_eq!(ids.len(), 23);
}

#[test]
fn capability_oracle_provenance_files_exist_and_match() {
    let corpus: Value = serde_json::from_str(include_str!("../fixtures/capabilities/corpus.json"))
        .expect("capability manifest is valid JSON");
    let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/capabilities");

    for case in corpus["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let Some(oracle) = case["compiler"]["oracle"].as_object() else {
            continue;
        };
        let oracle_fixture = oracle["oracle_fixture"]
            .as_str()
            .unwrap_or_else(|| panic!("{id}: oracle block omits oracle_fixture"));
        let path = Path::new(oracle_fixture);
        assert!(
            !path.is_absolute(),
            "{id}: oracle_fixture must be manifest-relative"
        );
        assert!(
            path.components()
                .all(|component| matches!(component, std::path::Component::Normal(_))),
            "{id}: oracle_fixture must be a plain relative path"
        );
        // The referenced provenance file must exist and hold exactly the source
        // the case's oracle ran, which is byte-identical to the case fixture.
        // This checks provenance without rerunning the oracle as a hidden
        // test dependency.
        let content = fs::read_to_string(fixture_root.join(path))
            .unwrap_or_else(|error| panic!("{id}: read oracle_fixture {oracle_fixture}: {error}"));
        let case_fixture = case["fixture"].as_str().unwrap();
        let case_content = fs::read_to_string(fixture_root.join(case_fixture))
            .unwrap_or_else(|error| panic!("{id}: read fixture {case_fixture}: {error}"));
        assert_eq!(
            content, case_content,
            "{id}: oracle provenance diverges from the case fixture"
        );
    }
}
