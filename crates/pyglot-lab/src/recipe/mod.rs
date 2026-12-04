//! Versioned, schema-checked search recipes and preview-only edit proposals.
//!
//! This module deliberately wraps the existing Pyglot query compiler rather than
//! adding predicates or another general query language. A recipe owns metadata,
//! capture contracts, and a closed set of typed guards/edits; every query is still
//! compiled and prepared against the grammar explicitly selected by the caller.

mod concrete;

use std::collections::HashMap;
use std::fs;

use pyglot::lex::GlobalScannerPlan;
use pyglot::parser::ParserPlan;
use pyglot::structural::{
    compile_query, query_with_budgets, QueryFailureCause, QueryMatch, StructuralDocument,
    StructuralError, StructuralPlan, StructuralQuery,
};
use serde::Deserialize;
use serde_json::{json, Value};

const FORMAT_NAME: &str = "pyglot-search-recipe";
const FORMAT_VERSION: u32 = 1;
const MAX_RECIPE_BYTES: usize = 256 * 1024;
const MAX_RULES: usize = 64;
const MAX_CAPTURE_CONTRACTS: usize = 32;
const MAX_CAPTURE_BINDINGS: usize = 64;
const MAX_QUERY_BYTES: usize = 16 * 1024;
const MAX_RESULT_LIMIT: usize = 10_000;
const MAX_WORK_LIMIT: usize = 1_000_000;
const MAX_TOTAL_MATCHES_PER_DOCUMENT: usize = 10_000;
const MAX_TRANSFORM_SOURCE_BYTES: usize = 1_000_000;
const MAX_TRANSFORM_CANDIDATES: usize = 64;

fn default_result_limit() -> usize {
    10_000
}

fn default_work_limit() -> usize {
    100_000
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RecipePack {
    format: String,
    format_version: u32,
    id: String,
    version: u32,
    /// A human-facing selector. The actual grammar and lexer are the explicit CLI
    /// inputs; every rule is prepared against that invocation's structural schema.
    language: String,
    rules: Vec<RecipeRule>,
    #[serde(default)]
    limits: QueryLimits,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RecipeSource {
    StructuralQueryV1 { query: String },
    BoundedJsonPatternV1 { pattern: String },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecipeRule {
    id: String,
    message: String,
    severity: Severity,
    evidence: EvidenceLevel,
    /// Author-managed revision of this rule's query/pattern source, distinct from
    /// recipe identity, format version, and any target-document snapshot.
    query_revision: u32,
    source: RecipeSource,
    captures: Vec<CaptureContract>,
    #[serde(default)]
    transform: Option<TransformSpec>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EvidenceLevel {
    SyntacticPatternOnly,
}

impl EvidenceLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::SyntacticPatternOnly => "syntactic_pattern_only",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureContract {
    name: String,
    min: usize,
    max: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueryLimits {
    #[serde(default = "default_result_limit")]
    result_limit: usize,
    #[serde(default = "default_work_limit")]
    work_limit: usize,
}

impl Default for QueryLimits {
    fn default() -> Self {
        Self {
            result_limit: default_result_limit(),
            work_limit: default_work_limit(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum GuardSpec {
    /// Compare the capture's exact source spelling. This is a syntax-only guard,
    /// not decoded-value equality or semantic equivalence.
    CaptureTextEquals { capture: String, expected: String },
    CaptureKindIs {
        capture: String,
        node_kind: String,
        category: NodeCategory,
    },
}

impl GuardSpec {
    fn capture(&self) -> &str {
        match self {
            Self::CaptureTextEquals { capture, .. } | Self::CaptureKindIs { capture, .. } => {
                capture
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum NodeCategory {
    Component,
    Terminal,
}

impl NodeCategory {
    fn as_str(self) -> &'static str {
        match self {
            Self::Component => "component",
            Self::Terminal => "terminal",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum TransformSpec {
    ReplaceCapture {
        capture: String,
        replacement: String,
        guard: GuardSpec,
    },
}

impl TransformSpec {
    fn capture(&self) -> &str {
        match self {
            Self::ReplaceCapture { capture, .. } => capture,
        }
    }

    fn guard(&self) -> &GuardSpec {
        match self {
            Self::ReplaceCapture { guard, .. } => guard,
        }
    }
}

#[derive(Debug)]
struct RecipeError {
    kind: &'static str,
    message: String,
    details: Option<Value>,
}

impl RecipeError {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            details: None,
        }
    }

    fn with_details(kind: &'static str, message: impl Into<String>, details: Value) -> Self {
        Self {
            kind,
            message: message.into(),
            details: Some(details),
        }
    }

    fn into_tool_error(self) -> super::ToolError {
        super::ToolError {
            kind: self.kind,
            message: self.message,
            span: None,
            details: self.details,
        }
    }
}

impl RecipePack {
    fn parse(bytes: &[u8]) -> Result<Self, RecipeError> {
        if bytes.len() > MAX_RECIPE_BYTES {
            return Err(RecipeError::new(
                "recipe_limit",
                format!("recipe exceeds the {MAX_RECIPE_BYTES}-byte limit"),
            ));
        }
        let pack: Self = serde_json::from_slice(bytes)
            .map_err(|error| RecipeError::new("recipe_format", error.to_string()))?;
        pack.validate()?;
        Ok(pack)
    }

    fn validate(&self) -> Result<(), RecipeError> {
        if self.format != FORMAT_NAME {
            return Err(RecipeError::new(
                "recipe_format",
                format!("expected recipe format {FORMAT_NAME:?}"),
            ));
        }
        if self.format_version != FORMAT_VERSION {
            return Err(RecipeError::new(
                "recipe_version",
                format!(
                    "unsupported recipe format version {}; supported version is {FORMAT_VERSION}",
                    self.format_version
                ),
            ));
        }
        validate_id(&self.id, "recipe id")?;
        if self.version == 0 {
            return Err(RecipeError::new(
                "recipe_format",
                "recipe version must be a positive integer",
            ));
        }
        if self.language.trim().is_empty() {
            return Err(RecipeError::new(
                "recipe_format",
                "recipe language label must not be empty",
            ));
        }
        if self.rules.is_empty() || self.rules.len() > MAX_RULES {
            return Err(RecipeError::new(
                "recipe_limit",
                format!("a recipe must contain 1..={MAX_RULES} rules"),
            ));
        }
        if self.limits.result_limit == 0 || self.limits.result_limit > MAX_RESULT_LIMIT {
            return Err(RecipeError::new(
                "recipe_limit",
                format!("result_limit must be in 1..={MAX_RESULT_LIMIT}"),
            ));
        }
        if self.limits.work_limit == 0 || self.limits.work_limit > MAX_WORK_LIMIT {
            return Err(RecipeError::new(
                "recipe_limit",
                format!("work_limit must be in 1..={MAX_WORK_LIMIT}"),
            ));
        }

        let mut rule_ids = std::collections::HashSet::new();
        for rule in &self.rules {
            validate_id(&rule.id, "rule id")?;
            if !rule_ids.insert(&rule.id) {
                return Err(RecipeError::new(
                    "recipe_format",
                    format!("duplicate rule id {:?}", rule.id),
                ));
            }
            if rule.message.trim().is_empty() {
                return Err(RecipeError::new(
                    "recipe_format",
                    format!("rule {:?} needs a non-empty message", rule.id),
                ));
            }
            if rule.query_revision == 0 {
                return Err(RecipeError::new(
                    "recipe_format",
                    format!(
                        "query_revision for rule {:?} must be a positive integer",
                        rule.id
                    ),
                ));
            }
            match &rule.source {
                RecipeSource::StructuralQueryV1 { query }
                    if query.trim().is_empty() || query.len() > MAX_QUERY_BYTES =>
                {
                    return Err(RecipeError::new(
                        "recipe_limit",
                        format!(
                            "rule {:?} query must contain 1..={MAX_QUERY_BYTES} bytes",
                            rule.id
                        ),
                    ));
                }
                RecipeSource::BoundedJsonPatternV1 { pattern }
                    if pattern.trim().is_empty() || pattern.len() > MAX_QUERY_BYTES =>
                {
                    return Err(RecipeError::new(
                        "recipe_limit",
                        format!(
                            "rule {:?} concrete pattern must contain 1..={MAX_QUERY_BYTES} bytes",
                            rule.id
                        ),
                    ));
                }
                RecipeSource::BoundedJsonPatternV1 { .. } if self.language != "json" => {
                    return Err(RecipeError::new(
                        "recipe_pattern_unsupported",
                        "bounded_json_pattern_v1 requires the recipe language label 'json'",
                    ));
                }
                _ => {}
            }
            if rule.captures.len() > MAX_CAPTURE_CONTRACTS {
                return Err(RecipeError::new(
                    "recipe_limit",
                    format!("rule {:?} exceeds the capture-contract limit", rule.id),
                ));
            }
            let mut capture_names = std::collections::HashSet::new();
            for contract in &rule.captures {
                validate_id(&contract.name, "capture name")?;
                if !capture_names.insert(&contract.name) {
                    return Err(RecipeError::new(
                        "recipe_format",
                        format!(
                            "rule {:?} has duplicate capture contract {:?}",
                            rule.id, contract.name
                        ),
                    ));
                }
                if contract.min > contract.max || contract.max > MAX_CAPTURE_BINDINGS {
                    return Err(RecipeError::new(
                        "recipe_limit",
                        format!(
                            "capture contract {:?} in rule {:?} must satisfy 0 <= min <= max <= {MAX_CAPTURE_BINDINGS}",
                            contract.name, rule.id
                        ),
                    ));
                }
            }
            if let Some(transform) = &rule.transform {
                validate_id(transform.capture(), "transform capture")?;
                let Some(contract) = rule
                    .captures
                    .iter()
                    .find(|contract| contract.name == transform.capture())
                else {
                    return Err(RecipeError::new(
                        "recipe_format",
                        format!(
                            "transform capture {:?} in rule {:?} needs an explicit capture contract",
                            transform.capture(), rule.id
                        ),
                    ));
                };
                if (contract.min, contract.max) != (1, 1) {
                    return Err(RecipeError::new(
                        "recipe_format",
                        format!(
                            "transform capture {:?} in rule {:?} must have exact cardinality 1",
                            transform.capture(),
                            rule.id
                        ),
                    ));
                }
                if transform.guard().capture() != transform.capture() {
                    return Err(RecipeError::new(
                        "recipe_format",
                        format!(
                            "transform guard and replacement in rule {:?} must name the same capture",
                            rule.id
                        ),
                    ));
                }
                match transform {
                    TransformSpec::ReplaceCapture { replacement, .. }
                        if replacement.len() > MAX_RECIPE_BYTES =>
                    {
                        return Err(RecipeError::new(
                            "recipe_limit",
                            format!("replacement in rule {:?} exceeds the size limit", rule.id),
                        ));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

fn validate_id(value: &str, label: &str) -> Result<(), RecipeError> {
    let mut characters = value.chars();
    let valid_first = characters
        .next()
        .is_some_and(|character| character.is_ascii_alphanumeric());
    if !valid_first
        || !characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
    {
        return Err(RecipeError::new(
            "recipe_format",
            format!("{label} {value:?} must use ASCII letters, digits, dot, underscore, or hyphen"),
        ));
    }
    Ok(())
}

fn validate_pattern_capture_contracts(
    rule: &RecipeRule,
    hole_occurrences: &[String],
) -> Result<(), RecipeError> {
    let mut expected = HashMap::<&str, usize>::new();
    for name in hole_occurrences {
        *expected.entry(name).or_default() += 1;
    }
    if expected.len() != rule.captures.len() {
        return Err(RecipeError::new(
            "recipe_format",
            format!(
                "rule {:?} must declare exactly one capture contract for each public pattern-hole label",
                rule.id
            ),
        ));
    }
    for contract in &rule.captures {
        let count = expected.get(contract.name.as_str()).copied();
        if count != Some(contract.min) || count != Some(contract.max) {
            return Err(RecipeError::new(
                "recipe_format",
                format!(
                    "pattern hole {:?} in rule {:?} occurs {count:?} time(s); its capture contract must state that exact cardinality",
                    contract.name, rule.id
                ),
            ));
        }
    }
    Ok(())
}

struct PreparedSource {
    kind: &'static str,
    query: StructuralQuery,
    post_filter: Option<concrete::PostFilter>,
}

impl PreparedSource {
    fn filter_matches(
        &self,
        document: &StructuralDocument,
        matches: Vec<QueryMatch>,
    ) -> Result<Vec<QueryMatch>, RecipeError> {
        match &self.post_filter {
            Some(filter) => filter.filter_matches(document, matches),
            None => Ok(matches),
        }
    }
}

struct PreparedRule {
    recipe: RecipeRule,
    source: PreparedSource,
}

struct PreparedPack {
    recipe: RecipePack,
    rules: Vec<PreparedRule>,
}

impl PreparedPack {
    fn new(recipe: RecipePack, structural: &StructuralPlan<'_>) -> Result<Self, RecipeError> {
        let mut rules = Vec::with_capacity(recipe.rules.len());
        for rule in &recipe.rules {
            let (query_text, source_kind, post_filter) = match &rule.source {
                RecipeSource::StructuralQueryV1 { query } => {
                    (query.clone(), "structural_query_v1", None)
                }
                RecipeSource::BoundedJsonPatternV1 { pattern } => {
                    let compiled = concrete::compile(pattern)?;
                    validate_pattern_capture_contracts(rule, &compiled.capture_occurrences)?;
                    (
                        compiled.query,
                        "bounded_json_pattern_v1",
                        Some(compiled.post_filter),
                    )
                }
            };
            let syntax = compile_query(&query_text)
                .map_err(|error| RecipeError::new("recipe_query_syntax", error.to_string()))?;
            let query = structural
                .prepare_query(&syntax)
                .map_err(|error| RecipeError::new("recipe_query_schema", error.to_string()))?;
            rules.push(PreparedRule {
                recipe: rule.clone(),
                source: PreparedSource {
                    kind: source_kind,
                    query,
                    post_filter,
                },
            });
        }
        Ok(Self { recipe, rules })
    }

    fn evaluate_document(
        &self,
        document: &StructuralDocument,
        source_path: &str,
        document_revision: usize,
        structural: &StructuralPlan<'_>,
        scanner: &GlobalScannerPlan,
    ) -> Result<Value, RecipeError> {
        let source = document.source();
        let tree = document.tree();
        let mut rule_results = Vec::with_capacity(self.rules.len());
        let mut candidates = Vec::new();
        let mut batch_errors = Vec::new();
        let mut transform_requested = false;
        let mut candidate_count = 0usize;
        let mut total_matches = 0usize;

        for (rule_index, prepared) in self.rules.iter().enumerate() {
            let matches = query_with_budgets(
                tree,
                &prepared.source.query,
                self.recipe.limits.result_limit,
                self.recipe.limits.work_limit,
            )
            .map_err(query_error)?;
            let mut matches = prepared.source.filter_matches(document, matches)?;
            // Preserve each complete QueryMatch while presenting roots in the CLI's
            // established source order. The capture vector remains local to the match.
            matches.sort_by(|left, right| {
                let left_span = tree.node(left.root).and_then(|node| node.span());
                let right_span = tree.node(right.root).and_then(|node| node.span());
                let left_key = left_span.map_or((1, 0, 0), |span| (0, span.start, span.end));
                let right_key = right_span.map_or((1, 0, 0), |span| (0, span.start, span.end));
                left_key
                    .cmp(&right_key)
                    .then_with(|| tree.kind(left.root).cmp(&tree.kind(right.root)))
            });
            total_matches = total_matches
                .checked_add(matches.len())
                .filter(|count| *count <= MAX_TOTAL_MATCHES_PER_DOCUMENT)
                .ok_or_else(|| {
                    RecipeError::new(
                        "recipe_limit",
                        format!(
                            "recipe document exceeds the {MAX_TOTAL_MATCHES_PER_DOCUMENT}-match aggregate limit"
                        ),
                    )
                })?;
            let mut match_results = Vec::with_capacity(matches.len());

            for (embedding_ordinal, matched) in matches.iter().enumerate() {
                let capture_contract =
                    validate_capture_contract(&prepared.recipe.captures, &matched.captures);
                let capture_rows = matched
                    .captures
                    .iter()
                    .map(|(name, node)| {
                        json!({
                            "name": name,
                            "node": super::structural_node_json(document, *node),
                        })
                    })
                    .collect::<Vec<_>>();
                let matched_nodes = matched
                    .matched_nodes
                    .iter()
                    .map(|node| super::structural_node_json(document, *node))
                    .collect::<Vec<_>>();
                let mut record = json!({
                    "embedding_id": {
                        "document_revision": document_revision,
                        "recipe_id": self.recipe.id,
                        "recipe_version": self.recipe.version,
                        "rule_id": prepared.recipe.id,
                        "query_revision": prepared.recipe.query_revision,
                        "ordinal": embedding_ordinal,
                    },
                    "root": super::structural_node_json(document, matched.root),
                    "matched_nodes": matched_nodes,
                    "captures": capture_rows,
                    "capture_contract": capture_contract,
                });

                if let Some(transform) = &prepared.recipe.transform {
                    transform_requested = true;
                    let outcome = if record["capture_contract"]["status"] != "passed" {
                        GuardOutcome::Unavailable(
                            "capture contract did not pass for this embedding".to_owned(),
                        )
                    } else {
                        evaluate_guard(
                            transform.guard(),
                            transform.capture(),
                            &matched.captures,
                            document,
                        )
                    };
                    match outcome {
                        GuardOutcome::Rejected(reason) => {
                            record["transformation"] = json!({
                                "status": "guard_rejected",
                                "reason": reason,
                            });
                        }
                        GuardOutcome::Unavailable(reason) => {
                            record["transformation"] = json!({
                                "status": "guard_unavailable",
                                "reason": reason,
                            });
                        }
                        GuardOutcome::Passed(node_id) => {
                            candidate_count += 1;
                            if candidate_count > MAX_TRANSFORM_CANDIDATES {
                                let reason = format!(
                                    "transformation candidate count exceeds the {MAX_TRANSFORM_CANDIDATES}-candidate validation limit"
                                );
                                record["transformation"] = json!({
                                    "status": "validation_limit_exceeded",
                                    "reason": reason,
                                });
                                push_unique_batch_error(&mut batch_errors, reason);
                            } else if source.len() > MAX_TRANSFORM_SOURCE_BYTES {
                                let reason = format!(
                                    "source exceeds the {MAX_TRANSFORM_SOURCE_BYTES}-byte transformation validation limit"
                                );
                                record["transformation"] = json!({
                                    "status": "validation_limit_exceeded",
                                    "reason": reason,
                                });
                                push_unique_batch_error(&mut batch_errors, reason);
                            } else {
                                let candidate = make_candidate(
                                    rule_index,
                                    embedding_ordinal,
                                    transform,
                                    node_id,
                                    document,
                                );
                                match candidate {
                                    Ok(candidate) => {
                                        let individual =
                                            apply_edits(source, std::slice::from_ref(&candidate));
                                        match individual {
                                            Ok(preview) => match StructuralDocument::parse(
                                                structural, scanner, preview,
                                            ) {
                                                Ok(_) => {
                                                    record["transformation"] = json!({
                                                        "status": "candidate_validated",
                                                        "capture": transform.capture(),
                                                    });
                                                    candidates.push(candidate);
                                                }
                                                Err(error) => {
                                                    let reason = format!(
                                                        "individual preview did not parse: {error}"
                                                    );
                                                    record["transformation"] = json!({
                                                        "status": "edit_invalid",
                                                        "reason": reason,
                                                    });
                                                    push_unique_batch_error(
                                                        &mut batch_errors,
                                                        reason,
                                                    );
                                                }
                                            },
                                            Err(reason) => {
                                                record["transformation"] = json!({
                                                    "status": "edit_invalid",
                                                    "reason": reason,
                                                });
                                                push_unique_batch_error(&mut batch_errors, reason);
                                            }
                                        }
                                    }
                                    Err(reason) => {
                                        record["transformation"] = json!({
                                            "status": "edit_invalid",
                                            "reason": reason,
                                        });
                                        push_unique_batch_error(&mut batch_errors, reason);
                                    }
                                }
                            }
                        }
                    }
                }
                match_results.push(record);
            }

            rule_results.push(json!({
                "rule_id": prepared.recipe.id,
                "query_revision": prepared.recipe.query_revision,
                "source_kind": prepared.source.kind,
                "message": prepared.recipe.message,
                "severity": prepared.recipe.severity.as_str(),
                "evidence": prepared.recipe.evidence.as_str(),
                "match_count": match_results.len(),
                "matches": match_results,
            }));
        }

        let transformation_batch = validate_batch(
            source,
            structural,
            scanner,
            &mut candidates,
            &mut batch_errors,
            transform_requested,
            &mut rule_results,
        );
        Ok(json!({
            "source": source_path,
            "document_revision": {
                "scope": "recipe_invocation_local",
                "ordinal": document_revision,
                "source_bytes": source.len(),
                "target_node_id_scope": "structural_tree_local_to_this_document_revision",
            },
            "rules": rule_results,
            "transformation_batch": transformation_batch,
            "match_count": total_matches,
        }))
    }
}

fn push_unique_batch_error(errors: &mut Vec<String>, reason: String) {
    if !errors.contains(&reason) {
        errors.push(reason);
    }
}

fn query_error(error: pyglot::structural::QueryError) -> RecipeError {
    let cause = match error.cause() {
        QueryFailureCause::SearchWorkBudgetExhausted => "search_work_budget_exhausted",
        QueryFailureCause::CompletedMatchLimitExceeded => "completed_match_limit_exceeded",
        QueryFailureCause::RoleEvidenceUnavailable => "role_evidence_unavailable",
        QueryFailureCause::Other => "other",
        _ => "other",
    };
    if matches!(
        error.cause(),
        QueryFailureCause::SearchWorkBudgetExhausted
            | QueryFailureCause::CompletedMatchLimitExceeded
    ) {
        RecipeError::with_details(
            "recipe_query_budget",
            error.to_string(),
            json!({"cause": cause}),
        )
    } else {
        RecipeError::with_details(
            "recipe_query_evaluation",
            error.to_string(),
            json!({"cause": cause}),
        )
    }
}

fn validate_capture_contract(contracts: &[CaptureContract], captures: &[(String, usize)]) -> Value {
    let mut counts = HashMap::<&str, usize>::new();
    for (name, _) in captures {
        *counts.entry(name).or_default() += 1;
    }
    let violations = contracts
        .iter()
        .filter_map(|contract| {
            let actual = counts.get(contract.name.as_str()).copied().unwrap_or(0);
            (actual < contract.min || actual > contract.max).then(|| {
                json!({
                    "name": contract.name,
                    "expected": {"min": contract.min, "max": contract.max},
                    "actual": actual,
                })
            })
        })
        .collect::<Vec<_>>();
    json!({
        "status": if violations.is_empty() { "passed" } else { "violated" },
        "violations": violations,
    })
}

enum GuardOutcome {
    Passed(usize),
    Rejected(String),
    Unavailable(String),
}

fn evaluate_guard(
    guard: &GuardSpec,
    transform_capture: &str,
    captures: &[(String, usize)],
    document: &StructuralDocument,
) -> GuardOutcome {
    let matching = captures
        .iter()
        .filter(|(name, _)| name == guard.capture())
        .collect::<Vec<_>>();
    if matching.len() != 1 || guard.capture() != transform_capture {
        return GuardOutcome::Unavailable(format!(
            "guard capture {:?} is not uniquely bound in this embedding",
            guard.capture()
        ));
    }
    let node_id = matching[0].1;
    match guard {
        GuardSpec::CaptureTextEquals { expected, .. } => match document.text(node_id) {
            Some(text) if text == expected => GuardOutcome::Passed(node_id),
            Some(_) => GuardOutcome::Rejected(format!(
                "capture {:?} did not have the expected source spelling",
                guard.capture()
            )),
            None => GuardOutcome::Unavailable(format!(
                "capture {:?} has no checked source text",
                guard.capture()
            )),
        },
        GuardSpec::CaptureKindIs {
            node_kind: kind,
            category,
            ..
        } => {
            let tree = document.tree();
            let actual_kind = tree.kind(node_id);
            let actual_category = tree.is_terminal(node_id);
            let expected_terminal = matches!(category, NodeCategory::Terminal);
            match (actual_kind, actual_category) {
                (Some(actual_kind), Some(actual_category))
                    if actual_kind == kind && actual_category == expected_terminal =>
                {
                    GuardOutcome::Passed(node_id)
                }
                (Some(_), Some(_)) => GuardOutcome::Rejected(format!(
                    "capture {:?} is not the expected {} kind {:?}",
                    guard.capture(),
                    category.as_str(),
                    kind
                )),
                _ => GuardOutcome::Unavailable(format!(
                    "capture {:?} has no available kind evidence",
                    guard.capture()
                )),
            }
        }
    }
}

#[derive(Clone)]
struct CandidateEdit {
    rule_index: usize,
    match_index: usize,
    start: usize,
    end: usize,
    expected: String,
    replacement: String,
    capture: String,
}

fn make_candidate(
    rule_index: usize,
    match_index: usize,
    transform: &TransformSpec,
    node_id: usize,
    document: &StructuralDocument,
) -> Result<CandidateEdit, String> {
    let source = document.source();
    let node = document
        .tree()
        .node(node_id)
        .ok_or_else(|| "capture target is absent from the source snapshot".to_owned())?;
    let span = node
        .span()
        .ok_or_else(|| "capture has no complete source span".to_owned())?;
    if span.start >= span.end
        || span.end > source.len()
        || !source.is_char_boundary(span.start)
        || !source.is_char_boundary(span.end)
    {
        return Err("capture span is empty, outside the snapshot, or not UTF-8 aligned".to_owned());
    }
    let expected = source
        .get(span.start..span.end)
        .ok_or_else(|| "capture span is not a checked source slice".to_owned())?;
    if document.text(node_id) != Some(expected) {
        return Err("capture text does not belong to this exact source snapshot".to_owned());
    }
    let TransformSpec::ReplaceCapture {
        capture,
        replacement,
        ..
    } = transform;
    Ok(CandidateEdit {
        rule_index,
        match_index,
        start: span.start,
        end: span.end,
        expected: expected.to_owned(),
        replacement: replacement.clone(),
        capture: capture.clone(),
    })
}

fn apply_edits(source: &str, edits: &[CandidateEdit]) -> Result<String, String> {
    let mut ordered = edits.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|edit| (edit.start, edit.end));
    for edit in &ordered {
        if edit.start >= edit.end
            || edit.end > source.len()
            || !source.is_char_boundary(edit.start)
            || !source.is_char_boundary(edit.end)
            || source.get(edit.start..edit.end) != Some(edit.expected.as_str())
        {
            return Err("edit no longer addresses its checked source slice".to_owned());
        }
    }
    for pair in ordered.windows(2) {
        if pair[0].end > pair[1].start || pair[0].start == pair[1].start {
            return Err("edit batch contains overlapping or same-position edits".to_owned());
        }
    }
    let mut output = source.to_owned();
    for edit in ordered.into_iter().rev() {
        output.replace_range(edit.start..edit.end, &edit.replacement);
    }
    Ok(output)
}

fn validate_batch(
    source: &str,
    structural: &StructuralPlan<'_>,
    scanner: &GlobalScannerPlan,
    candidates: &mut [CandidateEdit],
    errors: &mut Vec<String>,
    transform_requested: bool,
    rule_results: &mut [Value],
) -> Value {
    if !transform_requested {
        return json!({"status": "not_requested", "edits": []});
    }
    if candidates.is_empty() && errors.is_empty() {
        return json!({"status": "no_edits", "edits": []});
    }
    if errors.is_empty() {
        let mut ordered = candidates.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|edit| (edit.start, edit.end));
        for pair in ordered.windows(2) {
            if pair[0].end > pair[1].start || pair[0].start == pair[1].start {
                errors.push(format!(
                    "overlap between {}:{}..{} and {}:{}..{}",
                    pair[0].capture,
                    pair[0].start,
                    pair[0].end,
                    pair[1].capture,
                    pair[1].start,
                    pair[1].end
                ));
            }
        }
    }
    if errors.is_empty() {
        match apply_edits(source, candidates) {
            Ok(preview) => match StructuralDocument::parse(structural, scanner, preview.clone()) {
                Ok(_) => {
                    for edit in candidates.iter() {
                        set_match_transform_status(rule_results, edit, "preview_validated", None);
                    }
                    let edits = candidates
                        .iter()
                        .map(|edit| {
                            json!({
                                "rule_index": edit.rule_index,
                                "match_index": edit.match_index,
                                "capture": edit.capture,
                                "span": {"start": edit.start, "end": edit.end},
                                "expected": edit.expected,
                                "replacement": edit.replacement,
                            })
                        })
                        .collect::<Vec<_>>();
                    return json!({
                        "status": "preview_validated",
                        "edit_count": edits.len(),
                        "edits": edits,
                        "preview": preview,
                    });
                }
                Err(error) => errors.push(format!("combined preview did not parse: {error}")),
            },
            Err(error) => errors.push(error),
        }
    }
    for edit in candidates.iter() {
        set_match_transform_status(
            rule_results,
            edit,
            "batch_rejected",
            Some("another candidate failed atomic batch validation"),
        );
    }
    json!({
        "status": "rejected",
        "edit_count": candidates.len(),
        "edits": candidates.iter().map(|edit| json!({
            "rule_index": edit.rule_index,
            "match_index": edit.match_index,
            "capture": edit.capture,
            "span": {"start": edit.start, "end": edit.end},
            "expected": edit.expected,
            "replacement": edit.replacement,
        })).collect::<Vec<_>>(),
        "errors": errors,
    })
}

fn set_match_transform_status(
    rule_results: &mut [Value],
    edit: &CandidateEdit,
    status: &str,
    reason: Option<&str>,
) {
    let Some(record) = rule_results
        .get_mut(edit.rule_index)
        .and_then(|rule| rule["matches"].as_array_mut())
        .and_then(|matches| matches.get_mut(edit.match_index))
    else {
        return;
    };
    record["transformation"]["status"] = json!(status);
    if let Some(reason) = reason {
        record["transformation"]["reason"] = json!(reason);
    }
}

fn read_recipe(path: &str) -> Result<RecipePack, super::ToolError> {
    let metadata = fs::metadata(path).map_err(|error| {
        super::ToolError::new("io", format!("could not inspect recipe {path:?}: {error}"))
    })?;
    if !metadata.is_file() {
        return Err(super::ToolError::new(
            "io",
            format!("recipe {path:?} is not a regular file"),
        ));
    }
    if metadata.len() > MAX_RECIPE_BYTES as u64 {
        return Err(super::ToolError::new(
            "recipe_limit",
            format!("recipe exceeds the {MAX_RECIPE_BYTES}-byte limit"),
        ));
    }
    let bytes = fs::read(path).map_err(|error| {
        super::ToolError::new("io", format!("could not read recipe {path:?}: {error}"))
    })?;
    RecipePack::parse(&bytes).map_err(RecipeError::into_tool_error)
}

/// Execute one recipe pack against all explicitly supplied, deterministically expanded inputs.
/// A recipe has its own protocol and never changes the legacy inline/query-file result shape.
pub(super) fn search_inputs(
    grammar_path: &str,
    lexer_path: &str,
    recipe_path: &str,
    inputs: &[String],
) -> Result<Value, super::ToolError> {
    let expanded_inputs = super::expand_search_inputs(inputs)?;
    let recipe = read_recipe(recipe_path)?;
    let grammar_source = super::read_file(grammar_path, "grammar")?;
    let lexer_source = super::read_file(lexer_path, "lexer source")?;
    let parser = ParserPlan::build(&grammar_source).map_err(super::build_error)?;
    let structural = StructuralPlan::new(&parser);
    let scanner = super::scanner_plan(&lexer_source)?;
    let prepared = PreparedPack::new(recipe, &structural).map_err(RecipeError::into_tool_error)?;
    let mut documents = Vec::with_capacity(expanded_inputs.len());
    let mut total_matches = 0usize;

    for (document_revision, path) in expanded_inputs.iter().enumerate() {
        let source = super::read_input(path)?;
        let document = StructuralDocument::parse(&structural, &scanner, source).map_err(
            |error| match error {
                StructuralError::Parse(failure) => super::parse_failure(failure),
                other => super::ToolError::new("structural_view", other.to_string()),
            },
        )?;
        let result = prepared
            .evaluate_document(&document, path, document_revision, &structural, &scanner)
            .map_err(RecipeError::into_tool_error)?;
        total_matches += result["match_count"].as_u64().unwrap_or(0) as usize;
        documents.push(result);
    }

    Ok(json!({
        "protocol": 2,
        "mode": "search_recipe",
        "ok": true,
        "recipe": {
            "id": prepared.recipe.id,
            "version": prepared.recipe.version,
            "format_version": prepared.recipe.format_version,
            "language": prepared.recipe.language,
            "path": recipe_path,
        },
        "schema_selection": {
            "grammar": grammar_path,
            "lexer": lexer_path,
            "note": "the CLI-selected grammar and lexer are authoritative; every rule was schema-checked against them",
        },
        "document_count": documents.len(),
        "match_count": total_matches,
        "documents": documents,
    }))
}

pub(super) fn text_report(report: &Value) -> String {
    let mut output = format!(
        "recipe {} v{}: {} match(es) across {} input(s)\n",
        report["recipe"]["id"].as_str().unwrap_or("?"),
        report["recipe"]["version"].as_u64().unwrap_or(0),
        report["match_count"].as_u64().unwrap_or(0),
        report["document_count"].as_u64().unwrap_or(0),
    );
    for document in report["documents"].as_array().into_iter().flatten() {
        let source = document["source"].as_str().unwrap_or("<input>");
        for rule in document["rules"].as_array().into_iter().flatten() {
            let rule_id = rule["rule_id"].as_str().unwrap_or("?");
            for matched in rule["matches"].as_array().into_iter().flatten() {
                let root = &matched["root"];
                let span = match (root["span"]["start"].as_u64(), root["span"]["end"].as_u64()) {
                    (Some(start), Some(end)) => format!("{start}..{end}"),
                    _ => "span unavailable".to_owned(),
                };
                output.push_str(&format!(
                    "{}:{} {} {}\n",
                    super::display_line_safe_text(source),
                    span,
                    rule_id,
                    root["kind"].as_str().unwrap_or("?"),
                ));
                for capture in matched["captures"].as_array().into_iter().flatten() {
                    let node = &capture["node"];
                    output.push_str(&format!(
                        "  @{} {} = {}\n",
                        capture["name"].as_str().unwrap_or("?"),
                        super::capture_span_text(node),
                        super::display_line_safe_text(node["text"].as_str().unwrap_or("")),
                    ));
                }
                if let Some(status) = matched["transformation"]["status"].as_str() {
                    output.push_str(&format!("  transformation: {status}\n"));
                }
            }
        }
        let batch = &document["transformation_batch"];
        if let Some(status) = batch["status"].as_str() {
            output.push_str(&format!("  edit batch: {status}\n"));
            if let Some(preview) = batch["preview"].as_str() {
                output.push_str(&format!(
                    "  preview: {}\n",
                    super::display_line_safe_text(preview)
                ));
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::{apply_edits, evaluate_guard, CandidateEdit, GuardOutcome, GuardSpec, RecipePack};

    #[test]
    fn missing_guard_binding_is_unavailable_not_rejected() {
        let grammar_source = std::fs::read_to_string("grammars/json.pyglot").unwrap();
        let lexer_source = std::fs::read_to_string("grammars/json.lex").unwrap();
        let parser = super::ParserPlan::build(&grammar_source).unwrap();
        let structural = super::StructuralPlan::new(&parser);
        let scanner = super::super::scanner_plan(&lexer_source).unwrap();
        let document =
            super::StructuralDocument::parse(&structural, &scanner, "{}".to_owned()).unwrap();
        let guard = GuardSpec::CaptureTextEquals {
            capture: "key".to_owned(),
            expected: "\"x\"".to_owned(),
        };

        let outcome = evaluate_guard(&guard, "key", &[], &document);
        assert!(matches!(
            outcome,
            GuardOutcome::Unavailable(reason) if reason.contains("not uniquely bound")
        ));
    }

    #[test]
    fn versioned_pack_rejects_unknown_fields_and_invalid_capture_bounds() {
        let unknown = br#"{
            "format":"pyglot-search-recipe","format_version":1,"id":"demo","version":1,
            "language":"json","extra":true,"rules":[]
        }"#;
        assert!(RecipePack::parse(unknown).is_err());

        let invalid_bounds = br#"{
            "format":"pyglot-search-recipe","format_version":1,"id":"demo","version":1,
            "language":"json","rules":[{"id":"r","query_revision":1,"message":"m","severity":"info",
            "evidence":"syntactic_pattern_only","source":{"kind":"structural_query_v1","query":"(component:Member)"},
            "captures":[{"name":"key","min":2,"max":1}]}]
        }"#;
        assert!(RecipePack::parse(invalid_bounds).is_err());

        let open_guard = br#"{
            "format":"pyglot-search-recipe","format_version":1,"id":"demo","version":1,
            "language":"json","rules":[{"id":"r","query_revision":1,"message":"m",
            "severity":"info","evidence":"syntactic_pattern_only",
            "source":{"kind":"structural_query_v1","query":"(component:Member (terminal:STRING) @key)"},
            "captures":[{"name":"key","min":1,"max":1}],
            "transform":{"kind":"replace_capture","capture":"key","replacement":"x",
            "guard":{"kind":"capture_text_equals","capture":"key","expected":"x","regex":".*"}}}]
        }"#;
        assert!(RecipePack::parse(open_guard).is_err());
    }

    #[test]
    fn edit_batches_require_snapshot_exact_slices_and_reject_overlap() {
        let source = "aλz";
        let good = CandidateEdit {
            rule_index: 0,
            match_index: 0,
            start: 1,
            end: 3,
            expected: "λ".to_owned(),
            replacement: "x".to_owned(),
            capture: "name".to_owned(),
        };
        assert_eq!(
            apply_edits(source, std::slice::from_ref(&good)).unwrap(),
            "axz"
        );

        let stale = CandidateEdit {
            expected: "y".to_owned(),
            ..good.clone()
        };
        assert!(apply_edits(source, &[stale]).is_err());

        let overlapping = CandidateEdit {
            start: 2,
            end: 3,
            expected: "z".to_owned(),
            ..good
        };
        assert!(apply_edits(source, &[overlapping.clone(), overlapping]).is_err());
    }
}
