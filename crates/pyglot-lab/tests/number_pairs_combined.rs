//! Combined-description acceptance example: number pairs.
//!
//! One section-marked source (`grammars/number-pairs-combined.pyglot`, lexer
//! plus parser sections with authored `@left`/`@right` role annotations) is
//! driven through the existing pyglot-lab consumer routes: the corpus runner
//! for recognition boundaries, and the combined-source library route — the same
//! front end the corpus runner compiles through, here with authored roles opted
//! in — for capture reuse and the application fold.
//!
//! The capture is role-qualified: `(Pair left: (NUMBER) @first)` selects the
//! child authored as `@left`, which a positional form cannot express because a
//! bare `(NUMBER)` field matches either child. Preparing it needs the authored
//! role projection, and the combined front end embeds that projection in the
//! compiled plan only for a build that opts in —
//! `source_environment::compile_with` with `BuildOptions { authored_roles:
//! true, .. }`, the intermediate-handle route (the one-call product entry
//! `TextLanguage::build_with` composes the identical opt-in); the corpus runner
//! itself stays on the recognition-only `compile` default.

use pyglot::source_environment::{self, BuildOptions};
use pyglot::structural::{compile_query, query, StructuralDocument, StructuralPlan};
use std::process::Command;

const COMBINED: &str = include_str!("../grammars/number-pairs-combined.pyglot");

/// Recognition plus the authored role projection, without the diagnostic
/// sidecar: this example needs role-qualified capture, not per-edge
/// diagnostic records.
fn authored_roles() -> BuildOptions {
    BuildOptions {
        authored_roles: true,
        ..BuildOptions::default()
    }
}

fn capture_texts(
    document: &StructuralDocument,
    matched: &pyglot::structural::QueryMatch,
) -> Vec<String> {
    matched
        .captures
        .iter()
        .map(|(_, id)| document.text(*id).unwrap_or_default().to_owned())
        .collect()
}

fn capture_spans(
    document: &StructuralDocument,
    matched: &pyglot::structural::QueryMatch,
) -> Vec<(usize, usize)> {
    matched
        .captures
        .iter()
        .map(|(_, id)| {
            document
                .tree()
                .node(*id)
                .and_then(|node| node.span())
                .map(|span| (span.start, span.end))
                .expect("terminal capture carries its source span")
        })
        .collect()
}

/// The example's application step: read each capture as an integer and sum.
fn fold_captures(document: &StructuralDocument, matched: &pyglot::structural::QueryMatch) -> i64 {
    capture_texts(document, matched)
        .iter()
        .map(|text| {
            text.parse::<i64>()
                .expect("captured NUMBER text is an integer")
        })
        .sum()
}

/// Steps 1 and 3 through the runner path: one combined description compiled
/// once by the corpus runner (`--format json` protocol 1) must accept pairs
/// and refuse the single number at the EOF boundary with a located
/// `early_eof` diagnostic.
#[test]
fn corpus_runner_reports_pair_acceptance_and_the_eof_refusal() {
    let output = Command::new(env!("CARGO_BIN_EXE_pyglot-lab"))
        .args(["corpus", "number-pairs-corpus.json", "--format", "json"])
        .output()
        .expect("run pyglot-lab corpus");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("protocol-1 corpus JSON");
    assert_eq!(report["protocol"], 1);
    assert_eq!(report["failed"], 0, "{report}");
    assert_eq!(report["passed"], 4);
    let cases = report["cases"].as_array().expect("case rows");
    let case = |name: &str| {
        cases
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("case {name:?} missing from {cases:?}"))
    };
    assert_eq!(case("pair")["accepted"], true);
    assert_eq!(case("second-pair")["accepted"], true);
    // Accepted boundary: the pair form has no separator token, so `56 78` is
    // one complete pair just like `12 34`.
    assert_eq!(case("accepted-boundary")["accepted"], true);
    // `12` alone is a partial pair: the scanner commits both digits, so the
    // parser learns at the committed end-of-input cursor (byte 2) that one
    // NUMBER is still required.
    let refusal = case("single-number-at-eof");
    assert_eq!(refusal["accepted"], false);
    assert_eq!(refusal["failure_kind"], "early_eof");
    assert_eq!(refusal["span"]["start"], 2);
    assert_eq!(refusal["span"]["end"], 2);
}

/// Steps 2 and 4 over one compiled language: the opt-in role build, the
/// scanner plan, the structural plan and both schema-prepared queries are
/// constructed exactly once, and both inputs are captured through that same
/// preparation — the first number of `12 34` is `12`, the first number of
/// `7 89` is `7`.
///
/// What proves "without regeneration" here is threefold: every constructor
/// (`compile_with`, `scanner_plan`, `StructuralPlan::new`, `prepare_query`)
/// runs once above the per-input section; each capture comes from a
/// `StructuralQuery` that is a single value never rebuilt between inputs; and
/// the `ptr::eq` checks below pin that each parsed document's schema *is* the
/// one interned schema (the same allocation), so neither document silently
/// regenerated the grammar-side preparation its queries were resolved against.
#[test]
fn role_qualified_captures_reuse_prepared_artifacts_and_fold_arithmetically() {
    let language = source_environment::compile_with(COMBINED, authored_roles())
        .expect("combined description compiles with authored roles");
    assert!(
        language.parser().authored_roles().is_some(),
        "the opt-in build embeds the authored role projection inside the plan"
    );
    let scanner = language
        .scanner_plan()
        .expect("the description has a lexer section")
        .expect("scanner plan builds");
    let structural = StructuralPlan::new(language.parser());
    // `left:` is what the authored role annotations exist for: it binds the
    // capture to the child authored `@left`. A positional `(NUMBER)` field
    // would match either child, so it cannot express "the first number".
    let first_number =
        compile_query("(Pair left: (NUMBER) @first)").expect("role-field query syntax");
    let first_number = structural
        .prepare_query(&first_number)
        .expect("role query prepares");
    // One query per pair carries the fold's operands: each role field binds
    // its authored child, so one match holds left then right in capture order.
    let pair = compile_query("(Pair left: (NUMBER) @first right: (NUMBER) @second)")
        .expect("two role-field query syntax");
    let pair = structural
        .prepare_query(&pair)
        .expect("role pair query prepares");

    // Per-input work only: parse one document, run the prepared queries.
    let first =
        StructuralDocument::parse(&structural, &scanner, "12 34".to_owned()).expect("12 34 parses");
    let captures = query(first.tree(), &first_number).expect("matching runs");
    assert_eq!(
        captures.len(),
        1,
        "the role field selects exactly one child"
    );
    assert_eq!(capture_texts(&first, &captures[0]), ["12"]);
    assert_eq!(
        capture_spans(&first, &captures[0]),
        vec![(0, 2)],
        "the capture keeps its input span, not the second input's"
    );
    let pairs = query(first.tree(), &pair).expect("matching runs");
    assert_eq!(pairs.len(), 1, "one pair yields one ordered role match");
    assert_eq!(capture_texts(&first, &pairs[0]), ["12", "34"]);
    assert_eq!(fold_captures(&first, &pairs[0]), 46);

    // Second input through the same prepared artifacts.
    let second =
        StructuralDocument::parse(&structural, &scanner, "7 89".to_owned()).expect("7 89 parses");
    let captures = query(second.tree(), &first_number).expect("matching runs");
    assert_eq!(captures.len(), 1);
    assert_eq!(capture_texts(&second, &captures[0]), ["7"]);
    assert_eq!(capture_spans(&second, &captures[0]), vec![(0, 1)]);
    let pairs = query(second.tree(), &pair).expect("matching runs");
    assert_eq!(capture_texts(&second, &pairs[0]), ["7", "89"]);
    assert_eq!(fold_captures(&second, &pairs[0]), 96);

    // Reuse property: both documents' schema views are the one schema this
    // plan interned at construction; the second parse attached to the same
    // prepared state rather than regenerating it.
    assert!(std::ptr::eq(structural.schema(), first.schema()));
    assert!(std::ptr::eq(structural.schema(), second.schema()));
}

/// The role projection is opt-in. The ordinary entry for a combined description
/// is the one-call `TextLanguage::build_with(source, BuildOptions { authored_roles:
/// true, .. })`; this test deliberately stays on the intermediate handle
/// `compile_with`, because it pins the handle's own fallible `scanner_plan()`
/// channel — the text product hands out an already-validated plan and carries no
/// such refusal to exercise. The recognition-only default build of this same
/// description compiles and parses, but its plan carries no projection, so the
/// identical role-qualified query refuses preparation with `unknown authored
/// role` — the contract of the default build, not a missing capability.
/// `StructuralPlan::new` picks the projection up from the plan, so no separate
/// paired type has to be threaded through for role capture to resolve.
///
/// `ParserPlan::build_with_roles` stays the standalone-grammar constructor and
/// still refuses a combined source: the grammar frontend rejects the bare
/// `lexer`/`parser` headers as a grammar-source syntax error, before roles are
/// consulted at all (observed at the pinned revision as
/// `Source(GrammarSourceError { kind: ExpectedEquals, .. })`). Role authoring
/// over one combined description therefore travels through the combined front
/// end, not the standalone builder.
#[test]
fn authored_role_projection_is_opt_in_for_combined_sources() {
    let recognition_only =
        source_environment::compile(COMBINED).expect("combined description compiles");
    assert!(
        recognition_only.parser().authored_roles().is_none(),
        "the default build stays recognition-only"
    );
    let structural = StructuralPlan::new(recognition_only.parser());
    let pattern = compile_query("(Pair left: (NUMBER) @first)").expect("role-field query syntax");
    let refusal = structural
        .prepare_query(&pattern)
        .expect_err("a plan without the authored projection cannot resolve a role field");
    assert_eq!(
        refusal.to_string(),
        "unknown authored role \"left\" for component \"Pair\""
    );

    // The role-carrying standalone builder is not an alternative combined route.
    assert!(pyglot::parser::ParserPlan::build_with_roles(COMBINED).is_err());
}
