use pyglot_lab::recipe::{
    BatchMemberOutcome, CandidateValidationOutcome, CaptureContractOutcome,
    GuardUnavailableCategory, QueryBudgetCategory, RecipeBatchOutcome, RecipeDocumentSnapshot,
    RecipeGuardOutcome, RecipeRuleSource, RecipeRunError, RecipeRunInput, RecipeRunOptions,
    RecipeRunOutcome, RecipeSchemaIdentity, RecipeSet, RecipeWithheldReason, TransformationOutcome,
};

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn schema() -> RecipeSchemaIdentity {
    RecipeSchemaIdentity::new("json-grammar", 7, "json-lexer", 3)
}

fn run_options() -> RecipeRunOptions {
    RecipeRunOptions::default()
}

fn run_with(
    recipes: &RecipeSet,
    source: &str,
    options: RecipeRunOptions,
) -> Result<RecipeRunOutcome, RecipeRunError> {
    let grammar = std::fs::read_to_string("grammars/json.pyglot").unwrap();
    let lexer = std::fs::read_to_string("grammars/json.lex").unwrap();
    let snapshot = RecipeDocumentSnapshot::new("buffer://json", 42, source);
    recipes.run(RecipeRunInput {
        grammar_source: Some(&grammar),
        lexer_source: Some(&lexer),
        snapshot: &snapshot,
        schema_identity: schema(),
        options,
    })
}

#[test]
fn explicit_recipe_metadata_keeps_source_text_and_typed_match_provenance() {
    let recipes =
        RecipeSet::parse_json(&fixture("tests/recipe-fixtures/rename-key.recipe.json")).unwrap();
    let metadata = recipes.metadata();
    assert_eq!(metadata.id, "json.rename-key");
    assert_eq!(metadata.version, 1);
    assert_eq!(metadata.rules[0].id, "rename-name-to-label");
    assert_eq!(metadata.rules[0].query_revision, 1);
    assert_eq!(
        metadata.rules[0].source,
        RecipeRuleSource::StructuralQueryV1 {
            query: "(component:Member (terminal:STRING) @key)".to_owned()
        }
    );

    let snapshot = RecipeDocumentSnapshot::new("buffer://json", 42, r#"{"name":1}"#);
    let identity = schema();
    let outcome = recipes
        .run(RecipeRunInput {
            grammar_source: Some(include_str!("../grammars/json.pyglot")),
            lexer_source: Some(include_str!("../grammars/json.lex")),
            snapshot: &snapshot,
            schema_identity: identity.clone(),
            options: run_options(),
        })
        .unwrap();
    let RecipeRunOutcome::Complete(result) = outcome else {
        panic!("valid inputs must complete");
    };
    assert_eq!(result.total_matches, 1);
    assert_eq!(result.page.total, 1);
    assert_eq!(result.page.returned, 1);
    assert_eq!(result.page.omitted, 0);
    assert_eq!(result.snapshot.name(), "buffer://json");
    assert_eq!(result.snapshot.revision(), 42);
    assert!(result.snapshot.same_instance(&snapshot));
    assert!(result.snapshot.same_instance(&snapshot.clone()));
    assert!(!result.snapshot.same_instance(&RecipeDocumentSnapshot::new(
        "buffer://json",
        42,
        r#"{"name":1}"#,
    )));
    assert!(result.schema_identity.same_instance(&identity));
    assert!(!result.schema_identity.same_instance(&schema()));

    let matched = &result.rules[0].matches[0];
    assert_eq!(matched.ordinal, 0);
    assert_eq!(matched.captures[0].name, "key");
    assert_eq!(matched.captures[0].node.span.unwrap().start, 1);
    assert_eq!(matched.captures[0].node.span.unwrap().end, 7);
    assert_eq!(matched.captures[0].node.text.as_deref(), Some("\"name\""));
    assert_eq!(matched.capture_contract, CaptureContractOutcome::Passed);
    assert_eq!(matched.guard, RecipeGuardOutcome::Passed);
    assert_eq!(
        matched.candidate_validation,
        CandidateValidationOutcome::CandidateValidated
    );
    assert_eq!(
        matched.transformation,
        TransformationOutcome::PreviewValidated
    );
    assert_eq!(matched.batch_member, BatchMemberOutcome::PreviewValidated);
    assert!(matches!(
        result.batch,
        RecipeBatchOutcome::PreviewValidated {
            unique_edits: 1,
            proposals: 1
        }
    ));
}

#[test]
fn explicit_file_load_exposes_bounded_pattern_text() {
    let recipes = RecipeSet::load("tests/recipe-fixtures/pattern-member.recipe.json").unwrap();
    assert_eq!(recipes.metadata().id, "json.pattern-member");
    assert_eq!(recipes.metadata().rules[0].id, "typed-member-hole");
    assert_eq!(
        recipes.metadata().rules[0].source,
        RecipeRuleSource::BoundedJsonPatternV1 {
            pattern: "{ \"${key:terminal:STRING}\": ${value:component:Value} }".to_owned()
        }
    );
}

#[test]
fn page_counts_are_exact_and_limits_do_not_override_recipe_declarations() {
    let recipe =
        RecipeSet::parse_json(&fixture("tests/recipe-fixtures/rename-key.recipe.json")).unwrap();
    let mut options = RecipeRunOptions::default();
    options.page_offset = 1;
    options.page_size = 1;
    let RecipeRunOutcome::Complete(result) =
        run_with(&recipe, r#"{"name":1,"name":2}"#, options).unwrap()
    else {
        panic!("valid inputs must complete");
    };
    assert_eq!(result.total_matches, 2);
    assert_eq!(result.page.total, 2);
    assert_eq!(result.page.returned, 1);
    assert_eq!(result.page.omitted, 1);
    assert_eq!(result.rules[0].total_matches, 2);
    assert_eq!(result.rules[0].page_matches, 1);
    assert_eq!(result.rules[0].omitted_matches, 1);
    assert_eq!(result.rules[0].matches[0].ordinal, 1);

    let mut lower_cap = RecipeRunOptions::default();
    lower_cap.max_results = 1;
    let error = run_with(&recipe, r#"{"name":1,"name":2}"#, lower_cap).unwrap_err();
    assert!(matches!(
        error,
        RecipeRunError::BudgetExceeded {
            category: QueryBudgetCategory::CompletedMatches,
            ..
        }
    ));

    let bounded =
        RecipeSet::parse_json(&fixture("tests/recipe-fixtures/budget.recipe.json")).unwrap();
    let mut higher_cap = RecipeRunOptions::default();
    higher_cap.max_results = 10_000;
    let grammar = std::fs::read_to_string("grammars/json.pyglot").unwrap();
    let lexer = std::fs::read_to_string("grammars/json.lex").unwrap();
    let snapshot = RecipeDocumentSnapshot::new("buffer://two", 9, r#"{"a":1,"b":2}"#);
    let error = bounded
        .run(RecipeRunInput {
            grammar_source: Some(&grammar),
            lexer_source: Some(&lexer),
            snapshot: &snapshot,
            schema_identity: schema(),
            options: higher_cap,
        })
        .unwrap_err();
    assert_eq!(error.code(), "recipe_query_budget");
    assert!(matches!(
        error,
        RecipeRunError::BudgetExceeded {
            category: QueryBudgetCategory::CompletedMatches,
            ..
        }
    ));
}

#[test]
fn missing_sibling_inputs_are_withheld_and_parse_errors_are_typed() {
    let recipes =
        RecipeSet::parse_json(&fixture("tests/recipe-fixtures/rename-key.recipe.json")).unwrap();
    let snapshot = RecipeDocumentSnapshot::new("buffer://pending", 12, "{}");
    let outcome = recipes
        .run(RecipeRunInput {
            grammar_source: Some(include_str!("../grammars/json.pyglot")),
            lexer_source: None,
            snapshot: &snapshot,
            schema_identity: schema(),
            options: run_options(),
        })
        .unwrap();
    assert!(matches!(
        outcome,
        RecipeRunOutcome::Withheld(RecipeWithheldReason::LexerSourceMissing)
    ));

    let error = run_with(&recipes, r#"{"name":"#, run_options()).unwrap_err();
    assert!(matches!(
        error,
        RecipeRunError::DocumentParse {
            category: pyglot_lab::recipe::RecipeParseCategory::EarlyEof,
            span: Some(_),
            ..
        }
    ));
}

#[test]
fn typed_match_outcomes_keep_guard_candidate_and_atomic_batch_states_distinct() {
    let source = std::fs::read_to_string("fixtures/editor-example.json").unwrap();
    let unavailable = RecipeSet::parse_json(&fixture(
        "tests/recipe-fixtures/guard-unavailable.recipe.json",
    ))
    .unwrap();
    let RecipeRunOutcome::Complete(unavailable) =
        run_with(&unavailable, &source, run_options()).unwrap()
    else {
        panic!("valid inputs must complete");
    };
    assert_eq!(unavailable.total_matches, 3);
    assert!(matches!(
        unavailable.rules[0].matches[0].capture_contract,
        CaptureContractOutcome::Violated { .. }
    ));
    assert_eq!(
        unavailable.rules[0].matches[0].guard,
        RecipeGuardOutcome::Unavailable(GuardUnavailableCategory::CaptureContractViolated)
    );
    assert_eq!(
        unavailable.rules[0].matches[0].transformation,
        TransformationOutcome::GuardUnavailable
    );

    let guarded_recipe =
        RecipeSet::parse_json(&fixture("tests/recipe-fixtures/rename-key.recipe.json")).unwrap();
    let RecipeRunOutcome::Complete(guarded) =
        run_with(&guarded_recipe, &source, run_options()).unwrap()
    else {
        panic!("valid inputs must complete");
    };
    assert!(guarded.rules[0]
        .matches
        .iter()
        .any(|matched| matched.transformation == TransformationOutcome::GuardRejected));

    let overlap =
        RecipeSet::parse_json(&fixture("tests/recipe-fixtures/overlap.recipe.json")).unwrap();
    let RecipeRunOutcome::Complete(overlap) = run_with(&overlap, &source, run_options()).unwrap()
    else {
        panic!("valid inputs must complete");
    };
    assert!(matches!(overlap.batch, RecipeBatchOutcome::Rejected { .. }));
    let candidates = overlap
        .rules
        .iter()
        .flat_map(|rule| &rule.matches)
        .filter(|matched| {
            matched.candidate_validation == CandidateValidationOutcome::CandidateValidated
        })
        .collect::<Vec<_>>();
    assert_eq!(candidates.len(), 2);
    assert!(candidates.iter().all(|matched| {
        matched.transformation == TransformationOutcome::BatchRejected
            && matched.batch_member == BatchMemberOutcome::Rejected
    }));

    let original = include_str!("recipe-fixtures/rename-key.recipe.json");
    let invalid_replacement =
        original.replace(r#""replacement": "\"label\"""#, r#""replacement": "label""#);
    let invalid_replacement = RecipeSet::parse_json(invalid_replacement.as_bytes()).unwrap();
    let RecipeRunOutcome::Complete(invalid_replacement) =
        run_with(&invalid_replacement, r#"{"name":1}"#, run_options()).unwrap()
    else {
        panic!("valid recipe inputs must complete");
    };
    assert_eq!(
        invalid_replacement.rules[0].matches[0].transformation,
        TransformationOutcome::EditInvalid
    );

    let many_members = format!("{{{}}}", vec![r#""name":0"#; 65].join(","));
    let RecipeRunOutcome::Complete(capped) =
        run_with(&guarded_recipe, &many_members, run_options()).unwrap()
    else {
        panic!("valid inputs must complete");
    };
    assert_eq!(capped.total_matches, 65);
    assert_eq!(
        capped.rules[0].matches[64].transformation,
        TransformationOutcome::ValidationLimitExceeded
    );
    assert!(capped.rules[0].matches[..64].iter().all(|matched| {
        matched.transformation == TransformationOutcome::BatchRejected
            && matched.candidate_validation == CandidateValidationOutcome::CandidateValidated
    }));
}

#[test]
fn schema_and_lexer_errors_have_typed_categories_and_source_spans() {
    let grammar = include_str!("../grammars/json.pyglot");
    let lexer = include_str!("../grammars/json.lex");
    let snapshot = RecipeDocumentSnapshot::new("buffer://error", 5, "{}");
    let schema_mismatch = RecipeSet::parse_json(&fixture(
        "tests/recipe-fixtures/schema-mismatch.recipe.json",
    ))
    .unwrap();
    let error = schema_mismatch
        .run(RecipeRunInput {
            grammar_source: Some(grammar),
            lexer_source: Some(lexer),
            snapshot: &snapshot,
            schema_identity: schema(),
            options: run_options(),
        })
        .unwrap_err();
    assert!(matches!(error, RecipeRunError::QuerySchema { .. }));

    let recipes =
        RecipeSet::parse_json(&fixture("tests/recipe-fixtures/rename-key.recipe.json")).unwrap();
    let error = recipes
        .run(RecipeRunInput {
            grammar_source: Some(grammar),
            lexer_source: Some("@"),
            snapshot: &snapshot,
            schema_identity: schema(),
            options: run_options(),
        })
        .unwrap_err();
    assert!(matches!(
        error,
        RecipeRunError::LexerSourceInvalid { span: Some(_), .. }
    ));

    let error = recipes
        .run(RecipeRunInput {
            grammar_source: Some(""),
            lexer_source: Some(lexer),
            snapshot: &snapshot,
            schema_identity: schema(),
            options: run_options(),
        })
        .unwrap_err();
    assert!(matches!(
        error,
        RecipeRunError::GrammarBuild { span: Some(_), .. }
    ));

    let mut invalid_query: serde_json::Value =
        serde_json::from_slice(&fixture("tests/recipe-fixtures/rename-key.recipe.json")).unwrap();
    invalid_query["rules"][0]["source"]["query"] = serde_json::json!("(");
    let invalid_query =
        RecipeSet::parse_json(&serde_json::to_vec(&invalid_query).unwrap()).unwrap();
    let error = invalid_query
        .run(RecipeRunInput {
            grammar_source: Some(grammar),
            lexer_source: Some(lexer),
            snapshot: &snapshot,
            schema_identity: schema(),
            options: run_options(),
        })
        .unwrap_err();
    assert!(matches!(error, RecipeRunError::QueryCompile { .. }));
}

#[test]
fn malformed_and_unsupported_recipe_sources_have_stable_error_variants() {
    assert!(matches!(
        RecipeSet::parse_json(b"not json"),
        Err(RecipeRunError::MalformedRecipe { .. })
    ));
    let unsupported = br#"{
        "format":"pyglot-search-recipe","format_version":2,"id":"demo","version":1,
        "language":"json","rules":[{"id":"r","query_revision":1,"message":"m",
        "severity":"info","evidence":"syntactic_pattern_only",
        "source":{"kind":"structural_query_v1","query":"(component:Member)"},
        "captures":[]}]}
    "#;
    assert!(matches!(
        RecipeSet::parse_json(unsupported),
        Err(RecipeRunError::UnsupportedRecipe { .. })
    ));
}
