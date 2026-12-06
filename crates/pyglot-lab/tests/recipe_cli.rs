use std::process::{Command, Output};

use pyglot_lab::recipe::{
    RecipeDocumentSnapshot, RecipeRunInput, RecipeRunOptions, RecipeRunOutcome,
    RecipeSchemaIdentity, RecipeSet,
};

const GRAMMAR: &str = "grammars/json.pyglot";
const LEXER: &str = "grammars/json.lex";
const DUPLICATES: &str = "tests/recipe-fixtures/duplicates.json";

fn run(recipe: &str, input: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pyglot-lab"))
        .args([
            "search",
            "--grammar",
            GRAMMAR,
            "--lexer",
            LEXER,
            "--recipe",
            recipe,
            "--input",
            input,
            "--format",
            "json",
        ])
        .output()
        .expect("run recipe search")
}

fn run_query(query: &str, input: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pyglot-lab"))
        .args([
            "search",
            "--grammar",
            GRAMMAR,
            "--lexer",
            LEXER,
            "--query",
            query,
            "--input",
            input,
            "--format",
            "json",
        ])
        .output()
        .expect("run direct structural query")
}

fn run_many(recipe: &str, inputs: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pyglot-lab"));
    command.args([
        "search",
        "--grammar",
        GRAMMAR,
        "--lexer",
        LEXER,
        "--recipe",
        recipe,
    ]);
    for input in inputs {
        command.args(["--input", input]);
    }
    command
        .args(["--format", "json"])
        .output()
        .expect("run recipe search across inputs")
}

fn report(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "recipe command did not emit JSON ({error}): stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn recipe_error(output: &Output, expected_kind: &str) -> serde_json::Value {
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let error = report(output);
    assert_eq!(error["protocol"], 2);
    assert_eq!(error["mode"], "search_recipe");
    assert_eq!(error["ok"], false);
    assert_eq!(error["kind"], expected_kind);
    error
}

#[test]
fn protocol_two_document_projection_matches_the_public_facade_byte_for_byte() {
    let recipe_path = "tests/recipe-fixtures/rename-key.recipe.json";
    let source = std::fs::read_to_string(DUPLICATES).unwrap();
    let grammar = std::fs::read_to_string(GRAMMAR).unwrap();
    let lexer = std::fs::read_to_string(LEXER).unwrap();
    let recipes = RecipeSet::load(recipe_path).unwrap();
    let snapshot = RecipeDocumentSnapshot::new(DUPLICATES, 0, source);
    let RecipeRunOutcome::Complete(facade) = recipes
        .run(RecipeRunInput {
            grammar_source: Some(&grammar),
            lexer_source: Some(&lexer),
            snapshot: &snapshot,
            schema_identity: RecipeSchemaIdentity::new(GRAMMAR, 0, LEXER, 0),
            options: RecipeRunOptions::default(),
        })
        .unwrap()
    else {
        panic!("the CLI fixture has all required inputs");
    };

    let output = run(recipe_path, DUPLICATES);
    assert!(output.status.success());
    let cli = report(&output);
    assert_eq!(cli["protocol"], 2);
    assert_eq!(
        cli["documents"][0].to_string(),
        facade.protocol_value().to_string()
    );
}

#[test]
fn recipe_results_keep_capture_pairs_and_repeated_labels_within_each_embedding() {
    let output = run(
        "tests/recipe-fixtures/grouped-members.recipe.json",
        DUPLICATES,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result = report(&output);
    assert_eq!(result["protocol"], 2);
    assert_eq!(result["mode"], "search_recipe");
    assert_eq!(result["recipe"]["id"], "json.members");
    assert_eq!(result["document_count"], 1);
    assert_eq!(result["documents"][0]["document_revision"]["ordinal"], 0);
    assert_eq!(
        result["documents"][0]["document_revision"]["target_node_id_scope"],
        "structural_tree_local_to_this_document_revision"
    );
    assert_eq!(result["match_count"], 5);

    let rules = result["documents"][0]["rules"].as_array().unwrap();
    let numeric = &rules[0];
    assert_eq!(numeric["rule_id"], "numeric-member-pairs");
    assert_eq!(numeric["match_count"], 2);
    let numeric_matches = numeric["matches"].as_array().unwrap();
    assert_eq!(numeric_matches[0]["capture_contract"]["status"], "passed");
    assert_eq!(numeric_matches[0]["captures"].as_array().unwrap().len(), 2);
    assert_eq!(numeric_matches[0]["captures"][0]["name"], "key");
    assert_eq!(numeric_matches[0]["captures"][0]["node"]["text"], "\"x\"");
    assert_eq!(numeric_matches[0]["captures"][1]["name"], "value");
    assert_eq!(numeric_matches[0]["captures"][1]["node"]["text"], "1");
    assert_eq!(numeric_matches[1]["captures"][1]["node"]["text"], "2");

    let pairs = &rules[1];
    assert_eq!(pairs["rule_id"], "ordered-member-pairs");
    assert_eq!(pairs["query_revision"], 2);
    assert_eq!(pairs["match_count"], 3);
    for (ordinal, matched) in pairs["matches"].as_array().unwrap().iter().enumerate() {
        assert_eq!(matched["embedding_id"]["rule_id"], "ordered-member-pairs");
        assert_eq!(matched["embedding_id"]["query_revision"], 2);
        assert_eq!(matched["embedding_id"]["ordinal"], ordinal);
        let captures = matched["captures"].as_array().unwrap();
        assert_eq!(captures.len(), 2, "one correlated pair per embedding");
        assert_eq!(captures[0]["name"], "item");
        assert_eq!(captures[1]["name"], "item");
        assert_ne!(captures[0]["node"]["id"], captures[1]["node"]["id"]);
    }
    assert_eq!(
        result["documents"][0]["transformation_batch"]["status"],
        "not_requested"
    );
}

#[test]
fn repeated_inputs_keep_document_revisions_and_embeddings_separate() {
    let output = run_many(
        "tests/recipe-fixtures/grouped-members.recipe.json",
        &[DUPLICATES, DUPLICATES],
    );
    assert!(output.status.success());
    let result = report(&output);
    assert_eq!(result["document_count"], 2);
    assert_eq!(result["match_count"], 10);
    for (document_ordinal, document) in result["documents"].as_array().unwrap().iter().enumerate() {
        assert_eq!(document["document_revision"]["ordinal"], document_ordinal);
        assert_eq!(document["rules"][0]["match_count"], 2);
        assert_eq!(document["rules"][1]["match_count"], 3);
        for (embedding_ordinal, matched) in document["rules"][1]["matches"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            assert_eq!(
                matched["embedding_id"]["document_revision"],
                document_ordinal
            );
            assert_eq!(matched["embedding_id"]["ordinal"], embedding_ordinal);
            assert_eq!(matched["captures"].as_array().unwrap().len(), 2);
        }
    }
}

#[test]
fn bounded_member_pattern_matches_the_equivalent_query_and_keeps_target_markers_as_data() {
    const EQUIVALENT_QUERY: &str = "(component:Object (component:Members (component:Member (terminal:STRING) @key (component:Value) @value)))";
    let output = run(
        "tests/recipe-fixtures/pattern-member.recipe.json",
        DUPLICATES,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result = report(&output);
    let rule = &result["documents"][0]["rules"][0];
    assert_eq!(rule["source_kind"], "bounded_json_pattern_v1");
    assert_eq!(rule["match_count"], 3);
    let matches = rule["matches"].as_array().unwrap();
    assert_eq!(
        matches[1]["captures"][1]["node"]["text"],
        "\"${value:component:Value}\""
    );

    let direct = run_query(EQUIVALENT_QUERY, DUPLICATES);
    assert!(direct.status.success());
    let direct = report(&direct);
    let pattern_pairs = matches
        .iter()
        .map(|matched| {
            matched["captures"]
                .as_array()
                .unwrap()
                .iter()
                .map(|capture| capture["node"]["text"].as_str().unwrap())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let query_pairs = direct["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|matched| {
            matched["captures"]
                .as_array()
                .unwrap()
                .iter()
                .map(|capture| capture["node"]["text"].as_str().unwrap())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(pattern_pairs, query_pairs);

    let literal = run(
        "tests/recipe-fixtures/pattern-literal-marker.recipe.json",
        "tests/recipe-fixtures/pattern-literal-marker.json",
    );
    assert!(literal.status.success());
    let literal = report(&literal);
    let literal_match = &literal["documents"][0]["rules"][0]["matches"][0];
    assert_eq!(literal_match["captures"].as_array().unwrap().len(), 1);
    assert_eq!(literal_match["captures"][0]["name"], "value");
    assert_eq!(literal_match["captures"][0]["node"]["text"], "\"$\"");
}

#[test]
fn whole_list_pattern_uses_explicit_finite_cardinality_without_greediness() {
    let accepted = run(
        "tests/recipe-fixtures/pattern-members.recipe.json",
        DUPLICATES,
    );
    assert!(accepted.status.success());
    let accepted = report(&accepted);
    let matches = accepted["documents"][0]["rules"][0]["matches"]
        .as_array()
        .unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["captures"].as_array().unwrap().len(), 1);
    assert_eq!(matches[0]["captures"][0]["name"], "members");
    assert_eq!(matches[0]["captures"][0]["node"]["kind"], "Members");
    assert!(matches[0]["captures"][0]["node"]["text"]
        .as_str()
        .unwrap()
        .contains("\"x\": 2"));

    let rejected = run(
        "tests/recipe-fixtures/pattern-members-too-short.recipe.json",
        DUPLICATES,
    );
    assert_eq!(rejected.status.code(), Some(1));
    assert_eq!(report(&rejected)["match_count"], 0);
}

#[test]
fn guarded_transformation_is_snapshot_checked_preview_only_and_reparsed() {
    let original = std::fs::read_to_string("fixtures/editor-example.json").unwrap();
    let output = run(
        "tests/recipe-fixtures/rename-key.recipe.json",
        "fixtures/editor-example.json",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result = report(&output);
    let document = &result["documents"][0];
    let rule = &document["rules"][0];
    assert_eq!(rule["evidence"], "syntactic_pattern_only");
    assert_eq!(rule["match_count"], 3);
    let matches = rule["matches"].as_array().unwrap();
    assert_eq!(matches[0]["transformation"]["status"], "preview_validated");
    assert_eq!(matches[1]["transformation"]["status"], "guard_rejected");
    assert_eq!(matches[2]["transformation"]["status"], "guard_rejected");
    let batch = &document["transformation_batch"];
    assert_eq!(batch["status"], "preview_validated");
    assert_eq!(batch["edit_count"], 1);
    assert_eq!(
        batch["preview"],
        original.replacen("\"name\"", "\"label\"", 1)
    );
    assert_eq!(
        std::fs::read_to_string("fixtures/editor-example.json").unwrap(),
        original,
        "search recipes never write their preview to the input file"
    );
}

#[test]
fn each_guarded_candidate_and_the_combined_multi_edit_preview_are_validated() {
    let original = std::fs::read_to_string("fixtures/editor-example.json").unwrap();
    let output = run(
        "tests/recipe-fixtures/null-values.recipe.json",
        "fixtures/editor-example.json",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result = report(&output);
    let document = &result["documents"][0];
    let rule = &document["rules"][0];
    assert_eq!(rule["match_count"], 3);
    assert!(rule["matches"]
        .as_array()
        .unwrap()
        .iter()
        .all(|matched| matched["transformation"]["status"] == "preview_validated"));
    let batch = &document["transformation_batch"];
    assert_eq!(batch["status"], "preview_validated");
    assert_eq!(batch["edit_count"], 3);
    let expected = original
        .replacen("\"Pyglot\"", "null", 1)
        .replacen("[\"json\", \"parentheses\"]", "null", 1)
        .replacen("true", "null", 1);
    assert_eq!(batch["preview"], expected);
    assert!(serde_json::from_str::<serde_json::Value>(&expected).is_ok());
    assert_eq!(
        std::fs::read_to_string("fixtures/editor-example.json").unwrap(),
        original
    );
}

#[test]
fn identical_proposals_deduplicate_by_content_and_keep_rule_provenance() {
    let output = run(
        "tests/recipe-fixtures/duplicate-edits.recipe.json",
        "fixtures/editor-example.json",
    );
    assert!(output.status.success());
    let result = report(&output);
    let document = &result["documents"][0];
    let batch = &document["transformation_batch"];
    assert_eq!(batch["status"], "preview_validated");
    assert_eq!(batch["edit_count"], 1);
    assert_eq!(batch["proposal_count"], 2);
    assert_eq!(batch["edits"].as_array().unwrap().len(), 1);
    let proposals = batch["edits"][0]["proposals"].as_array().unwrap();
    assert_eq!(proposals.len(), 2);
    assert_eq!(proposals[0]["rule_index"], 0);
    assert_eq!(proposals[1]["rule_index"], 1);
    assert!(batch["preview"].as_str().unwrap().contains("\"label\""));
    for rule in document["rules"].as_array().unwrap() {
        assert!(rule["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|matched| matched["transformation"]["status"] == "preview_validated"));
    }
}

#[test]
fn overlapping_individually_valid_edits_reject_the_whole_batch() {
    let original = std::fs::read_to_string("fixtures/editor-example.json").unwrap();
    let output = run(
        "tests/recipe-fixtures/overlap.recipe.json",
        "fixtures/editor-example.json",
    );
    assert!(output.status.success());
    let result = report(&output);
    let document = &result["documents"][0];
    let batch = &document["transformation_batch"];
    assert_eq!(batch["status"], "rejected");
    assert_eq!(batch["edit_count"], 2);
    assert!(batch["preview"].is_null());
    assert!(batch["errors"][0].as_str().unwrap().contains("overlap"));
    for rule in document["rules"].as_array().unwrap() {
        assert_eq!(
            rule["matches"][0]["transformation"]["status"],
            "batch_rejected"
        );
    }
    assert_eq!(
        std::fs::read_to_string("fixtures/editor-example.json").unwrap(),
        original
    );
}

#[test]
fn unknown_source_kind_discriminator_is_rejected_fail_closed() {
    let output = run(
        "tests/recipe-fixtures/unknown-source-kind.recipe.json",
        DUPLICATES,
    );
    let error = recipe_error(&output, "recipe_format");
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("unknown variant"));
}

#[test]
fn malformed_recipe_and_input_documents_are_protocol_errors() {
    let malformed_recipe = run("tests/recipe-fixtures/malformed.recipe.json", DUPLICATES);
    recipe_error(&malformed_recipe, "recipe_format");

    let malformed_input = run(
        "tests/recipe-fixtures/no-null.recipe.json",
        "tests/recipe-fixtures/malformed-input.json",
    );
    recipe_error(&malformed_input, "unexpected_token");
}

#[test]
fn query_schema_mismatch_is_not_reported_as_a_non_match() {
    let output = run(
        "tests/recipe-fixtures/schema-mismatch.recipe.json",
        DUPLICATES,
    );
    let error = recipe_error(&output, "recipe_query_schema");
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("DefinitelyNotAJsonKind"));
}

#[test]
fn guard_unavailable_is_distinct_from_rejection_and_no_match() {
    let unavailable = run(
        "tests/recipe-fixtures/guard-unavailable.recipe.json",
        DUPLICATES,
    );
    assert!(unavailable.status.success());
    let unavailable = report(&unavailable);
    let unavailable_rule = &unavailable["documents"][0]["rules"][0];
    assert_eq!(unavailable_rule["match_count"], 3);
    for matched in unavailable_rule["matches"].as_array().unwrap() {
        assert_eq!(matched["capture_contract"]["status"], "violated");
        assert_eq!(matched["transformation"]["status"], "guard_unavailable");
        assert!(matched["transformation"]["reason"]
            .as_str()
            .unwrap()
            .contains("capture contract did not pass"));
        assert_ne!(matched["transformation"]["status"], "guard_rejected");
    }
    assert_eq!(
        unavailable["documents"][0]["transformation_batch"]["status"],
        "no_edits"
    );

    let rejected = run(
        "tests/recipe-fixtures/rename-key.recipe.json",
        "fixtures/editor-example.json",
    );
    let rejected = report(&rejected);
    assert!(rejected["documents"][0]["rules"][0]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .any(|matched| matched["transformation"]["status"] == "guard_rejected"));

    let no_match = run(
        "tests/recipe-fixtures/no-null.recipe.json",
        "tests/recipe-fixtures/no-null.json",
    );
    assert_eq!(no_match.status.code(), Some(1));
    let no_match = report(&no_match);
    assert_eq!(no_match["match_count"], 0);
    assert!(no_match["documents"][0]["rules"][0]["matches"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_ne!(
        unavailable_rule["matches"][0]["transformation"]["status"],
        "guard_rejected"
    );
}

#[test]
fn budget_exhaustion_is_protocol_error_not_an_empty_match_set() {
    let output = run("tests/recipe-fixtures/budget.recipe.json", DUPLICATES);
    assert_eq!(output.status.code(), Some(2));
    let error = report(&output);
    assert_eq!(error["protocol"], 2);
    assert_eq!(error["mode"], "search_recipe");
    assert_eq!(error["ok"], false);
    assert_eq!(error["kind"], "recipe_query_budget");
    assert_eq!(error["details"]["cause"], "completed_match_limit_exceeded");
}

#[test]
fn no_match_is_a_complete_versioned_recipe_result() {
    let output = run(
        "tests/recipe-fixtures/no-null.recipe.json",
        "tests/recipe-fixtures/no-null.json",
    );
    assert_eq!(output.status.code(), Some(1));
    let result = report(&output);
    assert_eq!(result["protocol"], 2);
    assert_eq!(result["ok"], true);
    assert_eq!(result["match_count"], 0);
    assert!(result["documents"][0]["rules"][0]["matches"]
        .as_array()
        .unwrap()
        .is_empty());
}
