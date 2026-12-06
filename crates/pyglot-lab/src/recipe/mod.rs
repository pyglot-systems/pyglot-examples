//! Versioned, schema-checked search recipes and preview-only edit proposals.
//!
//! This module deliberately wraps the existing Pyglot query compiler rather than
//! adding predicates or another general query language. A recipe owns metadata,
//! capture contracts, and a closed set of typed guards/edits; every query is still
//! compiled and prepared against the grammar explicitly selected by the caller.

pub(crate) mod checked_edit;
mod concrete;

use std::collections::HashMap;
use std::sync::Arc;

use checked_edit::{CheckedEdit, CheckedEditError, EditSet, SourceSnapshot};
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

    fn replacement(&self) -> &str {
        match self {
            Self::ReplaceCapture { replacement, .. } => replacement,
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
    /// A per-preparation token keeps candidates bound to this exact schema context.
    schema_identity: Arc<()>,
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
        Ok(Self {
            recipe,
            rules,
            schema_identity: Arc::new(()),
        })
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
        let snapshot = SourceSnapshot::new(source.to_owned());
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
                                let identity = CandidateIdentity::new(
                                    &self.recipe,
                                    prepared,
                                    document_revision,
                                    &self.schema_identity,
                                );
                                let candidate = make_candidate(
                                    identity.clone(),
                                    rule_index,
                                    embedding_ordinal,
                                    transform,
                                    node_id,
                                    document,
                                    &snapshot,
                                );
                                match candidate {
                                    Ok(candidate) => {
                                        let validation = candidate.validate(
                                            &identity,
                                            rule_index,
                                            embedding_ordinal,
                                            matches.len(),
                                            transform,
                                            document,
                                            &snapshot,
                                        );
                                        let individual = validation
                                            .map_err(|error| error.to_string())
                                            .and_then(|()| {
                                                checked_edit::apply(
                                                    &snapshot,
                                                    std::slice::from_ref(&candidate.edit),
                                                )
                                                .map_err(|error| {
                                                    format!("{}: {}", error.code(), error.message())
                                                })
                                            });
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
                                    Err(error) => {
                                        let reason = error.to_string();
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
            &snapshot,
            document,
            document_revision,
            self,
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
struct CandidateIdentity {
    recipe_id: String,
    recipe_version: u32,
    format_version: u32,
    rule_id: String,
    query_revision: u32,
    source_kind: &'static str,
    document_revision: usize,
    schema_identity: Arc<()>,
}

impl CandidateIdentity {
    fn new(
        recipe: &RecipePack,
        prepared: &PreparedRule,
        document_revision: usize,
        schema_identity: &Arc<()>,
    ) -> Self {
        Self {
            recipe_id: recipe.id.clone(),
            recipe_version: recipe.version,
            format_version: recipe.format_version,
            rule_id: prepared.recipe.id.clone(),
            query_revision: prepared.recipe.query_revision,
            source_kind: prepared.source.kind,
            document_revision,
            schema_identity: Arc::clone(schema_identity),
        }
    }

    fn matches(&self, other: &Self) -> bool {
        self.recipe_id == other.recipe_id
            && self.recipe_version == other.recipe_version
            && self.format_version == other.format_version
            && self.rule_id == other.rule_id
            && self.query_revision == other.query_revision
            && self.source_kind == other.source_kind
            && self.document_revision == other.document_revision
            && Arc::ptr_eq(&self.schema_identity, &other.schema_identity)
    }
}

#[derive(Clone)]
struct CandidateEdit {
    identity: CandidateIdentity,
    rule_index: usize,
    match_index: usize,
    node_id: usize,
    edit: CheckedEdit,
    expected: String,
    capture: String,
}

#[derive(Debug)]
enum CandidateValidationError {
    IdentityMismatch,
    EmbeddingMismatch,
    SourceSnapshotMismatch,
    TargetNodeUnavailable,
    TargetSpanUnavailable,
    EmptyCaptureSpan,
    TargetSpanMismatch,
    CaptureTextMismatch,
    CheckedEdit(CheckedEditError),
}

impl CandidateValidationError {
    fn code(&self) -> &'static str {
        match self {
            Self::IdentityMismatch => "candidate_identity_mismatch",
            Self::EmbeddingMismatch => "candidate_embedding_mismatch",
            Self::SourceSnapshotMismatch => "candidate_snapshot_mismatch",
            Self::TargetNodeUnavailable => "candidate_node_unavailable",
            Self::TargetSpanUnavailable => "candidate_span_unavailable",
            Self::EmptyCaptureSpan => "empty_capture_span",
            Self::TargetSpanMismatch => "candidate_span_mismatch",
            Self::CaptureTextMismatch => "candidate_capture_text_mismatch",
            Self::CheckedEdit(error) => error.code(),
        }
    }

    fn message(&self) -> &'static str {
        match self {
            Self::IdentityMismatch => "candidate recipe, rule, or schema identity changed",
            Self::EmbeddingMismatch => "candidate embedding no longer belongs to this rule result",
            Self::SourceSnapshotMismatch => "candidate document is not the checked source snapshot",
            Self::TargetNodeUnavailable => "capture target is absent from the source snapshot",
            Self::TargetSpanUnavailable => "capture has no complete source span",
            Self::EmptyCaptureSpan => "recipe capture replacement requires a non-empty source span",
            Self::TargetSpanMismatch => "capture span no longer matches the checked edit range",
            Self::CaptureTextMismatch => "capture text does not match the checked expected bytes",
            Self::CheckedEdit(error) => error.message(),
        }
    }
}

impl std::fmt::Display for CandidateValidationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code(), self.message())
    }
}

impl CandidateEdit {
    /// Recheck complete recipe/schema/document identity before the shared byte contract.
    fn validate(
        &self,
        identity: &CandidateIdentity,
        rule_index: usize,
        expected_match_index: usize,
        match_count: usize,
        transform: &TransformSpec,
        document: &StructuralDocument,
        snapshot: &SourceSnapshot,
    ) -> Result<(), CandidateValidationError> {
        if !self.identity.matches(identity)
            || self.rule_index != rule_index
            || self.capture != transform.capture()
            || self.edit.replacement() != transform.replacement()
        {
            return Err(CandidateValidationError::IdentityMismatch);
        }
        if self.match_index != expected_match_index || self.match_index >= match_count {
            return Err(CandidateValidationError::EmbeddingMismatch);
        }
        if document.source() != snapshot.text() {
            return Err(CandidateValidationError::SourceSnapshotMismatch);
        }
        self.edit
            .validate(snapshot)
            .map_err(CandidateValidationError::CheckedEdit)?;
        if self.edit.range().start == self.edit.range().end {
            return Err(CandidateValidationError::EmptyCaptureSpan);
        }
        let node = document
            .tree()
            .node(self.node_id)
            .ok_or(CandidateValidationError::TargetNodeUnavailable)?;
        let span = node
            .span()
            .ok_or(CandidateValidationError::TargetSpanUnavailable)?;
        if self.edit.range() != &(span.start..span.end) {
            return Err(CandidateValidationError::TargetSpanMismatch);
        }
        let text = document
            .text(self.node_id)
            .ok_or(CandidateValidationError::TargetNodeUnavailable)?;
        if text != self.expected || text.as_bytes() != self.edit.expected_bytes() {
            return Err(CandidateValidationError::CaptureTextMismatch);
        }
        Ok(())
    }
}

fn make_candidate(
    identity: CandidateIdentity,
    rule_index: usize,
    match_index: usize,
    transform: &TransformSpec,
    node_id: usize,
    document: &StructuralDocument,
    snapshot: &SourceSnapshot,
) -> Result<CandidateEdit, CandidateValidationError> {
    let node = document
        .tree()
        .node(node_id)
        .ok_or(CandidateValidationError::TargetNodeUnavailable)?;
    let span = node
        .span()
        .ok_or(CandidateValidationError::TargetSpanUnavailable)?;
    let expected = document
        .text(node_id)
        .ok_or(CandidateValidationError::TargetNodeUnavailable)?
        .to_owned();
    let edit = CheckedEdit::new(
        snapshot.clone(),
        span.start..span.end,
        expected.as_bytes().to_vec(),
        transform.replacement().to_owned(),
    );
    Ok(CandidateEdit {
        identity,
        rule_index,
        match_index,
        node_id,
        edit,
        expected,
        capture: transform.capture().to_owned(),
    })
}

fn validate_batch(
    snapshot: &SourceSnapshot,
    document: &StructuralDocument,
    document_revision: usize,
    prepared_pack: &PreparedPack,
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
        for candidate in candidates.iter() {
            let Some(prepared_rule) = prepared_pack.rules.get(candidate.rule_index) else {
                push_unique_batch_error(
                    errors,
                    "candidate refers to an unknown recipe rule".to_owned(),
                );
                continue;
            };
            let Some(transform) = prepared_rule.recipe.transform.as_ref() else {
                push_unique_batch_error(
                    errors,
                    "candidate refers to a rule without a transformation".to_owned(),
                );
                continue;
            };
            let identity = CandidateIdentity::new(
                &prepared_pack.recipe,
                prepared_rule,
                document_revision,
                &prepared_pack.schema_identity,
            );
            let Some(match_records) = rule_results
                .get(candidate.rule_index)
                .and_then(|rule| rule["matches"].as_array())
            else {
                push_unique_batch_error(
                    errors,
                    CandidateValidationError::EmbeddingMismatch.to_string(),
                );
                continue;
            };
            let match_count = match_records.len();
            let Some(report_ordinal) = match_records
                .get(candidate.match_index)
                .and_then(|record| record["embedding_id"]["ordinal"].as_u64())
                .and_then(|ordinal| usize::try_from(ordinal).ok())
            else {
                push_unique_batch_error(
                    errors,
                    CandidateValidationError::EmbeddingMismatch.to_string(),
                );
                continue;
            };
            if report_ordinal != candidate.match_index {
                push_unique_batch_error(
                    errors,
                    CandidateValidationError::EmbeddingMismatch.to_string(),
                );
                continue;
            }
            if let Err(error) = candidate.validate(
                &identity,
                candidate.rule_index,
                report_ordinal,
                match_count,
                transform,
                document,
                snapshot,
            ) {
                push_unique_batch_error(errors, error.to_string());
            }
        }
    }

    let edit_set = if errors.is_empty() {
        let proposals = candidates
            .iter()
            .map(|candidate| candidate.edit.clone())
            .collect::<Vec<_>>();
        match EditSet::validate(snapshot, &proposals) {
            Ok(edit_set) => Some(edit_set),
            Err(error) => {
                push_unique_batch_error(errors, format!("{}: {}", error.code(), error.message()));
                None
            }
        }
    } else {
        None
    };

    if let Some(edit_set) = edit_set {
        let preview = edit_set.apply();
        match StructuralDocument::parse(structural, scanner, preview.clone()) {
            Ok(_) => {
                for edit in candidates.iter() {
                    set_match_transform_status(rule_results, edit, "preview_validated", None);
                }
                let edits = edit_set
                    .edits()
                    .iter()
                    .zip(edit_set.origins())
                    .map(|(edit, origins)| {
                        let representative = &candidates[origins[0]];
                        json!({
                            "rule_index": representative.rule_index,
                            "match_index": representative.match_index,
                            "capture": representative.capture,
                            "span": {"start": edit.range().start, "end": edit.range().end},
                            "expected": representative.expected,
                            "replacement": edit.replacement(),
                            "proposals": origins.iter().map(|origin| {
                                let proposal = &candidates[*origin];
                                json!({
                                    "rule_index": proposal.rule_index,
                                    "match_index": proposal.match_index,
                                    "capture": proposal.capture,
                                })
                            }).collect::<Vec<_>>(),
                        })
                    })
                    .collect::<Vec<_>>();
                return json!({
                    "status": "preview_validated",
                    "edit_count": edits.len(),
                    "proposal_count": candidates.len(),
                    "edits": edits,
                    "preview": preview,
                });
            }
            Err(error) => {
                push_unique_batch_error(errors, format!("combined preview did not parse: {error}"))
            }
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
        "proposal_count": candidates.len(),
        "edits": candidates.iter().map(|edit| json!({
            "rule_index": edit.rule_index,
            "match_index": edit.match_index,
            "capture": edit.capture,
            "span": {"start": edit.edit.range().start, "end": edit.edit.range().end},
            "expected": edit.expected,
            "replacement": edit.edit.replacement(),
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
    use super::{
        evaluate_guard, CandidateEdit, CandidateIdentity, CandidateValidationError, CheckedEdit,
        CheckedEditError, GuardOutcome, GuardSpec, PreparedPack, RecipePack, SourceSnapshot,
    };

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
    fn candidate_validation_binds_recipe_schema_snapshot_and_expected_bytes() {
        let grammar_source = std::fs::read_to_string("grammars/json.pyglot").unwrap();
        let lexer_source = std::fs::read_to_string("grammars/json.lex").unwrap();
        let parser = super::ParserPlan::build(&grammar_source).unwrap();
        let structural = super::StructuralPlan::new(&parser);
        let scanner = super::super::scanner_plan(&lexer_source).unwrap();
        let recipe = super::read_recipe("tests/recipe-fixtures/rename-key.recipe.json").unwrap();
        let prepared = PreparedPack::new(recipe, &structural).unwrap();
        let rule = &prepared.rules[0];
        let transform = rule.recipe.transform.as_ref().unwrap();
        let document =
            super::StructuralDocument::parse(&structural, &scanner, r#"{"name":1}"#.to_owned())
                .unwrap();
        let query_syntax =
            super::compile_query("(component:Member (terminal:STRING) @key)").unwrap();
        let query = structural.prepare_query(&query_syntax).unwrap();
        let matches = super::query_with_budgets(document.tree(), &query, 16, 100).unwrap();
        let node_id = matches[0]
            .captures
            .iter()
            .find(|(name, _)| name == "key")
            .unwrap()
            .1;
        let snapshot = SourceSnapshot::new(document.source().to_owned());
        let identity = CandidateIdentity::new(&prepared.recipe, rule, 0, &prepared.schema_identity);
        let candidate = super::make_candidate(
            identity.clone(),
            0,
            0,
            transform,
            node_id,
            &document,
            &snapshot,
        )
        .unwrap();
        assert!(candidate
            .validate(
                &identity,
                0,
                0,
                matches.len(),
                transform,
                &document,
                &snapshot
            )
            .is_ok());

        let other_prepared = PreparedPack::new(prepared.recipe.clone(), &structural).unwrap();
        let other_identity = CandidateIdentity::new(
            &other_prepared.recipe,
            &other_prepared.rules[0],
            0,
            &other_prepared.schema_identity,
        );
        assert!(matches!(
            candidate.validate(
                &other_identity,
                0,
                0,
                matches.len(),
                transform,
                &document,
                &snapshot
            ),
            Err(CandidateValidationError::IdentityMismatch)
        ));

        let foreign_snapshot = SourceSnapshot::new(document.source().to_owned());
        assert!(matches!(
            candidate.validate(
                &identity,
                0,
                0,
                matches.len(),
                transform,
                &document,
                &foreign_snapshot
            ),
            Err(CandidateValidationError::CheckedEdit(
                CheckedEditError::SnapshotMismatch
            ))
        ));

        let stale_edit = CheckedEdit::new(
            snapshot.clone(),
            candidate.edit.range().clone(),
            vec![b'X'; candidate.edit.expected_bytes().len()],
            candidate.edit.replacement().to_owned(),
        );
        let stale = CandidateEdit {
            edit: stale_edit,
            ..candidate.clone()
        };
        assert!(matches!(
            stale.validate(
                &identity,
                0,
                0,
                matches.len(),
                transform,
                &document,
                &snapshot
            ),
            Err(CandidateValidationError::CheckedEdit(
                CheckedEditError::StaleExpectedSlice
            ))
        ));
    }
}
