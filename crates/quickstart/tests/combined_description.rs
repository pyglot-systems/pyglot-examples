//! The quickstart's combined-source section documents construction two ways: the
//! one-call `TextLanguage::build` product entry and the explicit handle route it
//! composes. Each test body below is the corresponding fenced block of
//! `README.md#one-combined-description-one-call` verbatim apart from indentation, so
//! the documented construction, its named refusals and the role-qualified capture
//! cannot drift from the pinned core revision unnoticed.
//!
//! Both routes build from the same two-domain description, so a core change that
//! alters either entry's product or its refusal semantics fails here rather than
//! leaving the quickstart describing an API that no longer exists.

#[test]
fn readme_combined_source_builds_and_captures_through_the_product() {
    use pyglot::source_environment::{BuildOptions, TextLanguage};
    use pyglot::structural::{query, StructuralDocument, StructuralPlan};

    const SOURCE: &str = "lexer\nNUMBER = [0-9]+ -> NUMBER\nWS = [\\x20]+ -> skip\n\
        parser\naxiom Pair\nPair = @left NUMBER @right NUMBER\n";

    // One call: section structure, linkage, grammar lowering, parser generation and the
    // validated scanner plan. Per input, `recognize` allocates only a `GlobalScanner`.
    let text = TextLanguage::build(SOURCE).expect("combined description builds");
    assert!(text.recognize("12 34").is_ok());
    assert!(
        text.recognize("12").is_err(),
        "an unpaired number is not in the language"
    );

    // Optional evidence is opt-in: it changes retained records, never the language.
    let evidence = BuildOptions {
        authored_roles: true,
        diagnostics: true,
        ..BuildOptions::default()
    };
    let text = TextLanguage::build_with(SOURCE, evidence).expect("builds with evidence");
    assert!(text.parser().authored_roles().is_some());
    assert!(!text.diagnostic_entries().is_empty());

    // Structural work pairs with the product's own plans. The authored field schema is
    // carried by the parser plan, so `left:` resolves with nothing else threaded through.
    let structural = StructuralPlan::new(text.parser());
    let prepared = structural
        .compile_query("(Pair left: (NUMBER) @first)")
        .expect("role-qualified query prepares");
    let document =
        StructuralDocument::parse(&structural, text.scanner_plan(), "12 34").expect("parses");
    let matched = query(document.tree(), &prepared)
        .expect("query runs")
        .remove(0);
    assert_eq!(document.text(matched.captures[0].1), Some("12"));
}

#[test]
fn readme_combined_source_handle_route_keeps_the_explicit_controls() {
    use pyglot::source_environment::{self, BuildOptions, TextLanguage, TextLanguageBuildError};
    use pyglot::structural::{StructuralDocument, StructuralPlan};

    const SOURCE: &str = "lexer\nNUMBER = [0-9]+ -> NUMBER\nWS = [\\x20]+ -> skip\n\
        parser\naxiom Pair\nPair = @left NUMBER @right NUMBER\n";

    let evidence = BuildOptions {
        authored_roles: true,
        ..BuildOptions::default()
    };
    let linked = source_environment::compile_with(SOURCE, evidence).expect("compiles");
    assert!(
        linked.lexical_spec().is_some(),
        "the lexer section lowered a LexicalSpec"
    );
    // The handle yields the scanner plan separately from compilation: `None` when the
    // source has no lexer section, `Err` when valid lexical rules violate the scanner
    // boundary. The product names both refusals too — `TextLanguageBuildError` carries
    // `NoLexerSection` and `ScannerGeneration` — but hands out only the already-validated
    // `&GlobalScannerPlan`, and it refuses a parser-only source outright rather than
    // compiling the plan a host `TokenSource` would drive.
    let scanner = linked
        .scanner_plan()
        .expect("has a lexer section")
        .expect("scanner builds");
    let structural = StructuralPlan::new(linked.parser());
    let document = StructuralDocument::parse(&structural, &scanner, "7 89").expect("parses");
    assert_eq!(document.root_node().kind(), "Pair");
    let text = linked
        .into_text_language()
        .expect("the handle still yields the product");
    assert!(text.recognize("7 89").is_ok());

    let refusal = TextLanguage::build("parser\naxiom E\nE = \"a\"\n");
    assert!(matches!(
        refusal,
        Err(TextLanguageBuildError::NoLexerSection)
    ));
}
