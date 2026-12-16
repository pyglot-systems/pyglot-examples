//! Typed public recipe facade shared by the CLI and editor integrations.
//!
//! Recipe files are loaded only from an explicit caller-selected path or byte
//! source. A run consumes caller-owned document and schema identities; missing
//! grammar/lexer siblings are withheld outcomes, while malformed sources remain
//! typed errors. The immutable source buffer is the document identity (`Arc::ptr_eq`);
//! caller names/revisions and the opaque schema-generation token remain distinct
//! diagnostic/cache identities. The protocol-2 `Value` is retained solely as a compatibility
//! projection for the existing CLI; an integration test compares its serialized
//! per-document projection with the CLI output to guard zero-behavior-change parity.

use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use pyglot::lexer::GlobalScannerPlan;
use pyglot::parser::{ParseFailure, ParseFailureKind, ParserBuildError, ParserPlan};
use pyglot::pilot::token::TargetSpan;
use pyglot::structural::{StructuralDocument, StructuralError, StructuralPlan};
use pyglot::syntax::lexer as lexer_source;
use serde_json::{json, Value};

use super::checked_edit::SourceSnapshot;
use super::{
    EvidenceLevel, GuardSpec, NodeCategory, PreparedPack, RecipeError, RecipePack, RecipeRule,
    RecipeSource, Severity, TransformSpec, MAX_PAGE_SIZE, MAX_RECIPE_BYTES, MAX_RESULT_LIMIT,
    MAX_WORK_LIMIT,
};

/// Half-open UTF-8 byte coordinates in the exact source snapshot used by a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteSpan {
    /// Inclusive byte offset.
    pub start: usize,
    /// Exclusive byte offset.
    pub end: usize,
}

impl From<TargetSpan> for ByteSpan {
    fn from(span: TargetSpan) -> Self {
        Self {
            start: span.start,
            end: span.end,
        }
    }
}

/// Immutable caller-owned document text and its source revision identity.
/// Cloning preserves source-buffer identity; equal text in a new snapshot does not.
#[derive(Clone)]
pub struct RecipeDocumentSnapshot {
    name: String,
    revision: u64,
    source: Arc<str>,
}

impl RecipeDocumentSnapshot {
    /// Capture one immutable source buffer with caller-supplied name and revision.
    pub fn new(name: impl Into<String>, revision: u64, source: impl Into<Arc<str>>) -> Self {
        Self {
            name: name.into(),
            revision,
            source: source.into(),
        }
    }

    /// Caller-owned source name, not a path interpreted by the recipe engine.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Caller-owned source revision.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Exact immutable source text for this snapshot.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Compare exact source-buffer identity, not contents or a diagnostic token.
    pub fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source)
    }

    pub(crate) fn checked_snapshot(&self) -> SourceSnapshot {
        SourceSnapshot::new(Arc::clone(&self.source))
    }
}

impl fmt::Debug for RecipeDocumentSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecipeDocumentSnapshot")
            .field("name", &self.name)
            .field("revision", &self.revision)
            .field("source_bytes", &self.source.len())
            .finish()
    }
}

/// Opaque caller-owned identity for the grammar/lexer schema selected for a run.
#[derive(Clone, Debug)]
pub struct RecipeSchemaIdentity {
    grammar_name: String,
    grammar_revision: u64,
    lexer_name: String,
    lexer_revision: u64,
    token: Arc<()>,
}

impl RecipeSchemaIdentity {
    /// Bind schema names and revisions; callers should clone this token for runs
    /// against the same schema generation rather than reconstructing it.
    pub fn new(
        grammar_name: impl Into<String>,
        grammar_revision: u64,
        lexer_name: impl Into<String>,
        lexer_revision: u64,
    ) -> Self {
        Self {
            grammar_name: grammar_name.into(),
            grammar_revision,
            lexer_name: lexer_name.into(),
            lexer_revision,
            token: Arc::new(()),
        }
    }

    pub fn grammar_name(&self) -> &str {
        &self.grammar_name
    }

    pub fn grammar_revision(&self) -> u64 {
        self.grammar_revision
    }

    pub fn lexer_name(&self) -> &str {
        &self.lexer_name
    }

    pub fn lexer_revision(&self) -> u64 {
        self.lexer_revision
    }

    /// Exact identity comparison for cloned schema-generation tokens.
    pub fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.token, &other.token)
    }
}

/// Recipe source language and exact authored query/pattern text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecipeRuleSource {
    StructuralQueryV1 { query: String },
    BoundedJsonPatternV1 { pattern: String },
}

/// Stable public severity values for recipe rule metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeSeverity {
    Info,
    Warning,
    Error,
}

/// Stable public evidence labels for recipe rule metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeEvidence {
    SyntacticPatternOnly,
}

/// Typed categories used by recipe guards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeNodeCategory {
    Component,
    Terminal,
}

/// Read-only, fully validated metadata for one recipe rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeRuleMetadata {
    pub id: String,
    pub query_revision: u32,
    pub message: String,
    pub severity: RecipeSeverity,
    pub evidence: RecipeEvidence,
    /// Query or concrete pattern text is preserved verbatim from the source pack.
    pub source: RecipeRuleSource,
    pub captures: Vec<RecipeCaptureContract>,
    pub transform: Option<RecipeTransform>,
}

/// A declared cardinality contract for a named capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeCaptureContract {
    pub name: String,
    pub min: usize,
    pub max: usize,
}

/// Read-only transform metadata surfaced to UI consumers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeTransform {
    pub capture: String,
    pub replacement: String,
    pub guard: RecipeGuard,
}

/// Closed recipe guard description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecipeGuard {
    CaptureTextEquals {
        capture: String,
        expected: String,
    },
    CaptureKindIs {
        capture: String,
        node_kind: String,
        category: RecipeNodeCategory,
    },
}

/// Validated public recipe metadata, including authored rule source text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeMetadata {
    pub id: String,
    pub version: u32,
    pub format_version: u32,
    pub language: String,
    pub result_limit: usize,
    pub work_limit: usize,
    pub rules: Vec<RecipeRuleMetadata>,
}

/// An explicitly loaded and structurally validated recipe set.
#[derive(Clone, Debug)]
pub struct RecipeSet {
    pack: RecipePack,
    metadata: RecipeMetadata,
}

impl RecipeSet {
    /// Parse and validate an explicit recipe JSON source; no catalog discovery occurs.
    pub fn parse_json(source: &[u8]) -> Result<Self, RecipeRunError> {
        let pack = RecipePack::parse(source).map_err(RecipeRunError::from_recipe_error)?;
        let metadata = metadata_from_pack(&pack);
        Ok(Self { pack, metadata })
    }

    /// Load and validate one caller-selected recipe file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, RecipeRunError> {
        let path = path.as_ref();
        let display_path = path.to_string_lossy();
        let metadata = fs::metadata(path).map_err(|error| RecipeRunError::Io {
            message: format!("could not inspect recipe {display_path:?}: {error}"),
        })?;
        if !metadata.is_file() {
            return Err(RecipeRunError::Io {
                message: format!("recipe {display_path:?} is not a regular file"),
            });
        }
        if metadata.len() > MAX_RECIPE_BYTES as u64 {
            return Err(RecipeRunError::LimitExceeded {
                category: RecipeLimitCategory::RecipeFileBytes,
                message: format!("recipe exceeds the {MAX_RECIPE_BYTES}-byte limit"),
            });
        }
        let bytes = fs::read(path).map_err(|error| RecipeRunError::Io {
            message: format!("could not read recipe {display_path:?}: {error}"),
        })?;
        Self::parse_json(&bytes)
    }

    /// Public immutable recipe identity, rules, query/pattern text, and declared limits.
    pub fn metadata(&self) -> &RecipeMetadata {
        &self.metadata
    }

    /// Prepare a validated recipe against in-memory grammar and lexer sources.
    /// Missing sibling sources are reported as `Withheld`, not as malformed data.
    /// Effective result/work limits are the minimum of declaration, caller cap, and
    /// hard engine cap. Reuse the returned preparation for multiple documents.
    pub fn prepare(
        &self,
        grammar_source: Option<&str>,
        lexer_source: Option<&str>,
        schema_identity: RecipeSchemaIdentity,
        options: RecipeRunOptions,
    ) -> Result<RecipePreparation, RecipeRunError> {
        let Some(grammar_source) = grammar_source else {
            return Ok(RecipePreparation::Withheld(
                RecipeWithheldReason::GrammarSourceMissing,
            ));
        };
        let Some(lexer_source) = lexer_source else {
            return Ok(RecipePreparation::Withheld(
                RecipeWithheldReason::LexerSourceMissing,
            ));
        };
        let mut options = options.effective()?;
        let parser = ParserPlan::build(grammar_source).map_err(RecipeRunError::grammar_build)?;
        let lexer = lexer_source::parse(lexer_source).map_err(|error| {
            RecipeRunError::LexerSourceInvalid {
                message: format!("{error:?}"),
                span: Some(ByteSpan {
                    start: error.span.start,
                    end: error.span.end,
                }),
            }
        })?;
        let scanner = GlobalScannerPlan::build_default(&lexer).map_err(|error| {
            RecipeRunError::LexerBuild {
                message: format!("{error:?}"),
            }
        })?;
        let structural = StructuralPlan::new(&parser);
        let mut pack = self.pack.clone();
        options.result_limit = pack.limits.result_limit.min(options.result_limit);
        options.work_limit = pack.limits.work_limit.min(options.work_limit);
        pack.limits.result_limit = options.result_limit;
        pack.limits.work_limit = options.work_limit;
        // Query objects are bound to this exact schema Arc. Validate the recipe
        // now, then rebuild the prepared queries alongside each document plan below.
        PreparedPack::new(pack.clone(), &structural).map_err(RecipeRunError::from_recipe_error)?;
        Ok(RecipePreparation::Ready(PreparedRecipeSet {
            parser,
            scanner,
            pack,
            metadata: self.metadata.clone(),
            schema_identity,
            options,
        }))
    }

    /// Execute this recipe set against one exact caller-owned document snapshot.
    /// Declared result/work limits are clamped by `input.options`; missing sibling
    /// grammar or lexer source is a withheld outcome, not a malformed-recipe error.
    pub fn run(&self, input: RecipeRunInput<'_>) -> Result<RecipeRunOutcome, RecipeRunError> {
        match self.prepare(
            input.grammar_source,
            input.lexer_source,
            input.schema_identity,
            input.options,
        )? {
            RecipePreparation::Withheld(reason) => Ok(RecipeRunOutcome::Withheld(reason)),
            RecipePreparation::Ready(prepared) => prepared
                .run_snapshot(input.snapshot)
                .map(RecipeRunOutcome::Complete),
        }
    }
}

/// Schema preparation is either reusable or explicitly withheld for missing input.
pub enum RecipePreparation {
    Ready(PreparedRecipeSet),
    Withheld(RecipeWithheldReason),
}

/// Reusable validated recipe plus parser/scanner plans and caller schema identity.
/// Each snapshot gets a fresh structural plan and queries resolved against that exact
/// plan: core query/tree compatibility is bound to the plan's schema Arc identity.
pub struct PreparedRecipeSet {
    parser: ParserPlan,
    scanner: GlobalScannerPlan,
    pack: RecipePack,
    metadata: RecipeMetadata,
    schema_identity: RecipeSchemaIdentity,
    options: EffectiveOptions,
}

impl PreparedRecipeSet {
    /// Evaluate one document snapshot without filesystem access or source discovery.
    pub fn run_snapshot(
        &self,
        snapshot: &RecipeDocumentSnapshot,
    ) -> Result<RecipeRunResult, RecipeRunError> {
        let structural = StructuralPlan::new(&self.parser);
        let prepared = PreparedPack::new(self.pack.clone(), &structural)
            .map_err(RecipeRunError::from_recipe_error)?;
        let document =
            StructuralDocument::parse(&structural, &self.scanner, snapshot.source().to_owned())
                .map_err(RecipeRunError::document_parse)?;
        let checked_snapshot = snapshot.checked_snapshot();
        let report = prepared
            .evaluate_document(
                &document,
                &checked_snapshot,
                snapshot.name(),
                snapshot.revision(),
                &structural,
                &self.scanner,
            )
            .map_err(RecipeRunError::from_recipe_error)?;
        RecipeRunResult::from_protocol(
            report,
            self.metadata.clone(),
            snapshot.clone(),
            self.schema_identity.clone(),
            self.options,
        )
    }

    /// Schema identity retained by this reusable preparation.
    pub fn schema_identity(&self) -> &RecipeSchemaIdentity {
        &self.schema_identity
    }
}

fn metadata_from_pack(pack: &RecipePack) -> RecipeMetadata {
    RecipeMetadata {
        id: pack.id.clone(),
        version: pack.version,
        format_version: pack.format_version,
        language: pack.language.clone(),
        result_limit: pack.limits.result_limit,
        work_limit: pack.limits.work_limit,
        rules: pack.rules.iter().map(rule_metadata).collect(),
    }
}

fn rule_metadata(rule: &RecipeRule) -> RecipeRuleMetadata {
    let source = match &rule.source {
        RecipeSource::StructuralQueryV1 { query } => RecipeRuleSource::StructuralQueryV1 {
            query: query.clone(),
        },
        RecipeSource::BoundedJsonPatternV1 { pattern } => RecipeRuleSource::BoundedJsonPatternV1 {
            pattern: pattern.clone(),
        },
    };
    let transform = rule.transform.as_ref().map(|transform| match transform {
        TransformSpec::ReplaceCapture {
            capture,
            replacement,
            guard,
        } => RecipeTransform {
            capture: capture.clone(),
            replacement: replacement.clone(),
            guard: match guard {
                GuardSpec::CaptureTextEquals { capture, expected } => {
                    RecipeGuard::CaptureTextEquals {
                        capture: capture.clone(),
                        expected: expected.clone(),
                    }
                }
                GuardSpec::CaptureKindIs {
                    capture,
                    node_kind,
                    category,
                } => RecipeGuard::CaptureKindIs {
                    capture: capture.clone(),
                    node_kind: node_kind.clone(),
                    category: match category {
                        NodeCategory::Component => RecipeNodeCategory::Component,
                        NodeCategory::Terminal => RecipeNodeCategory::Terminal,
                    },
                },
            },
        },
    });
    RecipeRuleMetadata {
        id: rule.id.clone(),
        query_revision: rule.query_revision,
        message: rule.message.clone(),
        severity: match rule.severity {
            Severity::Info => RecipeSeverity::Info,
            Severity::Warning => RecipeSeverity::Warning,
            Severity::Error => RecipeSeverity::Error,
        },
        evidence: match rule.evidence {
            EvidenceLevel::SyntacticPatternOnly => RecipeEvidence::SyntacticPatternOnly,
        },
        source,
        captures: rule
            .captures
            .iter()
            .map(|contract| RecipeCaptureContract {
                name: contract.name.clone(),
                min: contract.min,
                max: contract.max,
            })
            .collect(),
        transform,
    }
}

/// Caller-owned inputs for one recipe run.
pub struct RecipeRunInput<'a> {
    pub grammar_source: Option<&'a str>,
    pub lexer_source: Option<&'a str>,
    pub snapshot: &'a RecipeDocumentSnapshot,
    pub schema_identity: RecipeSchemaIdentity,
    pub options: RecipeRunOptions,
}

/// Per-call result and work caps plus a global match page request.
/// Caps can only lower validated recipe limits; hard maxima are applied again by the API.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecipeRunOptions {
    pub page_offset: usize,
    pub page_size: usize,
    pub max_results: usize,
    pub max_work: usize,
}

impl Default for RecipeRunOptions {
    fn default() -> Self {
        Self {
            page_offset: 0,
            page_size: MAX_PAGE_SIZE,
            max_results: MAX_RESULT_LIMIT,
            max_work: MAX_WORK_LIMIT,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct EffectiveOptions {
    page_offset: usize,
    page_size: usize,
    result_limit: usize,
    work_limit: usize,
}

impl RecipeRunOptions {
    fn effective(self) -> Result<EffectiveOptions, RecipeRunError> {
        if self.page_size == 0 || self.max_results == 0 || self.max_work == 0 {
            return Err(RecipeRunError::LimitExceeded {
                category: RecipeLimitCategory::InvalidRunCap,
                message: "page_size, max_results, and max_work must be positive".to_owned(),
            });
        }
        Ok(EffectiveOptions {
            page_offset: self.page_offset,
            page_size: self.page_size.min(MAX_PAGE_SIZE),
            result_limit: self.max_results.min(MAX_RESULT_LIMIT),
            work_limit: self.max_work.min(MAX_WORK_LIMIT),
        })
    }
}

/// Typed missing-input state, distinct from malformed input errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeWithheldReason {
    GrammarSourceMissing,
    LexerSourceMissing,
}

/// One execution either has a complete typed result or is explicitly withheld.
#[derive(Clone, Debug)]
pub enum RecipeRunOutcome {
    Complete(RecipeRunResult),
    Withheld(RecipeWithheldReason),
}

/// Global match-page accounting; totals include matches omitted from this page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecipePageCounts {
    pub offset: usize,
    pub limit: usize,
    pub returned: usize,
    pub total: usize,
    pub omitted: usize,
}

/// Per-rule ordered matches and exact accounting for the global page.
#[derive(Clone, Debug)]
pub struct RecipeRuleResult {
    pub metadata: RecipeRuleMetadata,
    pub matches: Vec<RecipeMatchResult>,
    pub total_matches: usize,
    pub page_matches: usize,
    pub omitted_matches: usize,
}

/// Structural node information with a source-backed half-open byte span when available.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeNodeResult {
    pub node_id: usize,
    pub kind: Option<String>,
    pub category: Option<RecipeNodeCategory>,
    pub span: Option<ByteSpan>,
    pub text: Option<String>,
}

/// One named capture in an embedding; the source span is never normalized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeCaptureResult {
    pub name: String,
    pub node: RecipeNodeResult,
}

/// Typed capture-contract result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureContractOutcome {
    Passed,
    Violated {
        violations: Vec<CaptureContractViolation>,
    },
}

/// One capture cardinality violation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureContractViolation {
    pub name: String,
    pub min: usize,
    pub max: usize,
    pub actual: usize,
}

/// Typed guard state; categories are stable and independent of display prose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeGuardOutcome {
    NotRequested,
    Passed,
    Rejected(GuardRejectionCategory),
    Unavailable(GuardUnavailableCategory),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardRejectionCategory {
    PredicateNotSatisfied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardUnavailableCategory {
    CaptureContractViolated,
    BindingOrEvidenceUnavailable,
}

/// Individual candidate validation is distinct from the final atomic batch state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateValidationOutcome {
    NotAttempted,
    CandidateValidated,
    EditInvalid,
}

/// Typed final transformation state for one embedding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformationOutcome {
    NotRequested,
    GuardRejected,
    GuardUnavailable,
    ValidationLimitExceeded,
    CandidateValidated,
    EditInvalid,
    BatchRejected,
    PreviewValidated,
}

/// Per-candidate state after the document-wide atomic preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchMemberOutcome {
    NotSubmitted,
    Rejected,
    PreviewValidated,
}

/// One ordered embedding and all of its typed capture/guard/edit outcomes.
#[derive(Clone, Debug)]
pub struct RecipeMatchResult {
    pub ordinal: usize,
    pub root: RecipeNodeResult,
    pub matched_nodes: Vec<RecipeNodeResult>,
    pub captures: Vec<RecipeCaptureResult>,
    pub capture_contract: CaptureContractOutcome,
    pub guard: RecipeGuardOutcome,
    pub candidate_validation: CandidateValidationOutcome,
    pub transformation: TransformationOutcome,
    pub batch_member: BatchMemberOutcome,
}

/// Typed result for the atomic per-document edit batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecipeBatchOutcome {
    NotRequested,
    NoEdits,
    PreviewValidated {
        unique_edits: usize,
        proposals: usize,
    },
    Rejected {
        category: BatchRejectionCategory,
        proposals: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchRejectionCategory {
    AtomicValidationFailed,
}

/// Effective query caps after intersecting recipe declarations, caller caps, and hard limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveRecipeLimits {
    pub result_limit: usize,
    pub work_limit: usize,
    pub page_size: usize,
}

/// Fully typed result for one source snapshot.
#[derive(Clone, Debug)]
pub struct RecipeRunResult {
    pub recipe: RecipeMetadata,
    pub snapshot: RecipeDocumentSnapshot,
    pub schema_identity: RecipeSchemaIdentity,
    pub rules: Vec<RecipeRuleResult>,
    pub total_matches: usize,
    pub page: RecipePageCounts,
    pub limits: EffectiveRecipeLimits,
    pub batch: RecipeBatchOutcome,
    protocol_value: Value,
}

impl RecipeRunResult {
    fn from_protocol(
        protocol_value: Value,
        recipe: RecipeMetadata,
        snapshot: RecipeDocumentSnapshot,
        schema_identity: RecipeSchemaIdentity,
        options: EffectiveOptions,
    ) -> Result<Self, RecipeRunError> {
        let total_matches =
            protocol_value["match_count"]
                .as_u64()
                .ok_or_else(|| RecipeRunError::Internal {
                    message: "protocol result is missing its total match count".to_owned(),
                })? as usize;
        let rule_values =
            protocol_value["rules"]
                .as_array()
                .ok_or_else(|| RecipeRunError::Internal {
                    message: "protocol result is missing its rule results".to_owned(),
                })?;
        if rule_values.len() != recipe.rules.len() {
            return Err(RecipeRunError::Internal {
                message: "protocol result rule count does not match recipe metadata".to_owned(),
            });
        }
        let page_start = options.page_offset.min(total_matches);
        let page_end = page_start
            .saturating_add(options.page_size)
            .min(total_matches);
        let mut global_ordinal = 0usize;
        let mut rules = Vec::with_capacity(rule_values.len());
        for (rule_index, rule_value) in rule_values.iter().enumerate() {
            let metadata =
                recipe
                    .rules
                    .get(rule_index)
                    .cloned()
                    .ok_or_else(|| RecipeRunError::Internal {
                        message: "protocol result contains a rule without recipe metadata"
                            .to_owned(),
                    })?;
            let all_matches =
                rule_value["matches"]
                    .as_array()
                    .ok_or_else(|| RecipeRunError::Internal {
                        message: "protocol result is missing a rule match array".to_owned(),
                    })?;
            let total_for_rule = all_matches.len();
            let reported_rule_total =
                rule_value["match_count"]
                    .as_u64()
                    .ok_or_else(|| RecipeRunError::Internal {
                        message: "protocol result is missing a rule match count".to_owned(),
                    })? as usize;
            if reported_rule_total != total_for_rule {
                return Err(RecipeRunError::Internal {
                    message: "protocol result rule match count does not match its matches"
                        .to_owned(),
                });
            }
            let mut matches = Vec::new();
            for (rule_ordinal, match_value) in all_matches.iter().enumerate() {
                if global_ordinal >= page_start && global_ordinal < page_end {
                    let ordinal = match_value["embedding_id"]["ordinal"]
                        .as_u64()
                        .map_or(rule_ordinal, |value| value as usize);
                    matches.push(parse_match_result(match_value, ordinal)?);
                }
                global_ordinal += 1;
            }
            rules.push(RecipeRuleResult {
                metadata,
                page_matches: matches.len(),
                omitted_matches: total_for_rule.saturating_sub(matches.len()),
                total_matches: total_for_rule,
                matches,
            });
        }
        if global_ordinal != total_matches {
            return Err(RecipeRunError::Internal {
                message: "protocol result total does not match its ordered rule matches".to_owned(),
            });
        }
        let returned = page_end.saturating_sub(page_start);
        let page = RecipePageCounts {
            offset: page_start,
            limit: options.page_size,
            returned,
            total: total_matches,
            omitted: total_matches.saturating_sub(returned),
        };
        let limits = EffectiveRecipeLimits {
            result_limit: options.result_limit,
            work_limit: options.work_limit,
            page_size: options.page_size,
        };
        let batch = parse_batch_outcome(&protocol_value["transformation_batch"])?;
        Ok(Self {
            recipe,
            snapshot,
            schema_identity,
            rules,
            total_matches,
            page,
            limits,
            batch,
            protocol_value,
        })
    }

    /// Existing protocol-2 document projection for the CLI; editor integrations should
    /// use the typed fields above. The returned object is not used as API identity.
    pub fn protocol_value(&self) -> Value {
        self.protocol_value.clone()
    }
}

fn parse_match_result(value: &Value, ordinal: usize) -> Result<RecipeMatchResult, RecipeRunError> {
    let root = parse_node(&value["root"])?;
    let matched_nodes = value["matched_nodes"]
        .as_array()
        .ok_or_else(|| RecipeRunError::Internal {
            message: "protocol result is missing matched nodes".to_owned(),
        })?
        .iter()
        .map(parse_node)
        .collect::<Result<Vec<_>, _>>()?;
    let captures = value["captures"]
        .as_array()
        .ok_or_else(|| RecipeRunError::Internal {
            message: "protocol result is missing captures".to_owned(),
        })?
        .iter()
        .map(|capture| {
            let name = capture["name"]
                .as_str()
                .ok_or_else(|| RecipeRunError::Internal {
                    message: "protocol capture is missing its name".to_owned(),
                })?;
            Ok(RecipeCaptureResult {
                name: name.to_owned(),
                node: parse_node(&capture["node"])?,
            })
        })
        .collect::<Result<Vec<_>, RecipeRunError>>()?;
    let capture_contract = parse_capture_contract(&value["capture_contract"])?;
    let status = value["transformation"]["status"].as_str();
    let (guard, candidate_validation, transformation, batch_member) = match status {
        None | Some("not_requested") => (
            RecipeGuardOutcome::NotRequested,
            CandidateValidationOutcome::NotAttempted,
            TransformationOutcome::NotRequested,
            BatchMemberOutcome::NotSubmitted,
        ),
        Some("guard_rejected") => (
            RecipeGuardOutcome::Rejected(GuardRejectionCategory::PredicateNotSatisfied),
            CandidateValidationOutcome::NotAttempted,
            TransformationOutcome::GuardRejected,
            BatchMemberOutcome::NotSubmitted,
        ),
        Some("guard_unavailable") => (
            RecipeGuardOutcome::Unavailable(
                if matches!(capture_contract, CaptureContractOutcome::Violated { .. }) {
                    GuardUnavailableCategory::CaptureContractViolated
                } else {
                    GuardUnavailableCategory::BindingOrEvidenceUnavailable
                },
            ),
            CandidateValidationOutcome::NotAttempted,
            TransformationOutcome::GuardUnavailable,
            BatchMemberOutcome::NotSubmitted,
        ),
        Some("validation_limit_exceeded") => (
            RecipeGuardOutcome::Passed,
            CandidateValidationOutcome::NotAttempted,
            TransformationOutcome::ValidationLimitExceeded,
            BatchMemberOutcome::NotSubmitted,
        ),
        Some("candidate_validated") => (
            RecipeGuardOutcome::Passed,
            CandidateValidationOutcome::CandidateValidated,
            TransformationOutcome::CandidateValidated,
            BatchMemberOutcome::NotSubmitted,
        ),
        Some("edit_invalid") => (
            RecipeGuardOutcome::Passed,
            CandidateValidationOutcome::EditInvalid,
            TransformationOutcome::EditInvalid,
            BatchMemberOutcome::NotSubmitted,
        ),
        Some("batch_rejected") => (
            RecipeGuardOutcome::Passed,
            CandidateValidationOutcome::CandidateValidated,
            TransformationOutcome::BatchRejected,
            BatchMemberOutcome::Rejected,
        ),
        Some("preview_validated") => (
            RecipeGuardOutcome::Passed,
            CandidateValidationOutcome::CandidateValidated,
            TransformationOutcome::PreviewValidated,
            BatchMemberOutcome::PreviewValidated,
        ),
        Some(_) => {
            return Err(RecipeRunError::Internal {
                message: "protocol result contains an unknown transformation state".to_owned(),
            })
        }
    };
    Ok(RecipeMatchResult {
        ordinal,
        root,
        matched_nodes,
        captures,
        capture_contract,
        guard,
        candidate_validation,
        transformation,
        batch_member,
    })
}

fn parse_node(value: &Value) -> Result<RecipeNodeResult, RecipeRunError> {
    let span = match (
        value["span"]["start"].as_u64(),
        value["span"]["end"].as_u64(),
    ) {
        (Some(start), Some(end)) => Some(ByteSpan {
            start: start as usize,
            end: end as usize,
        }),
        _ => None,
    };
    let category = match value["category"].as_str() {
        Some("component") => Some(RecipeNodeCategory::Component),
        Some("terminal") => Some(RecipeNodeCategory::Terminal),
        _ => {
            return Err(RecipeRunError::Internal {
                message: "protocol result contains an unknown node category".to_owned(),
            })
        }
    };
    let Some(node_id) = value["id"].as_u64() else {
        return Err(RecipeRunError::Internal {
            message: "protocol result contains a node without an id".to_owned(),
        });
    };
    Ok(RecipeNodeResult {
        node_id: node_id as usize,
        kind: value["kind"].as_str().map(str::to_owned),
        category,
        span,
        text: value["text"].as_str().map(str::to_owned),
    })
}

fn parse_capture_contract(value: &Value) -> Result<CaptureContractOutcome, RecipeRunError> {
    match value["status"].as_str() {
        Some("passed") => Ok(CaptureContractOutcome::Passed),
        Some("violated") => {
            let violations = value["violations"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|violation| {
                    let Some(name) = violation["name"].as_str() else {
                        return Err(RecipeRunError::Internal {
                            message: "capture-contract violation has no name".to_owned(),
                        });
                    };
                    Ok(CaptureContractViolation {
                        name: name.to_owned(),
                        min: violation["expected"]["min"].as_u64().unwrap_or(0) as usize,
                        max: violation["expected"]["max"].as_u64().unwrap_or(0) as usize,
                        actual: violation["actual"].as_u64().unwrap_or(0) as usize,
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(CaptureContractOutcome::Violated { violations })
        }
        _ => Err(RecipeRunError::Internal {
            message: "protocol result contains an unknown capture-contract state".to_owned(),
        }),
    }
}

fn parse_batch_outcome(value: &Value) -> Result<RecipeBatchOutcome, RecipeRunError> {
    match value["status"].as_str() {
        Some("not_requested") => Ok(RecipeBatchOutcome::NotRequested),
        Some("no_edits") => Ok(RecipeBatchOutcome::NoEdits),
        Some("preview_validated") => {
            let unique_edits =
                value["edit_count"]
                    .as_u64()
                    .ok_or_else(|| RecipeRunError::Internal {
                        message: "validated batch is missing its unique edit count".to_owned(),
                    })? as usize;
            let proposals =
                value["proposal_count"]
                    .as_u64()
                    .ok_or_else(|| RecipeRunError::Internal {
                        message: "validated batch is missing its proposal count".to_owned(),
                    })? as usize;
            Ok(RecipeBatchOutcome::PreviewValidated {
                unique_edits,
                proposals,
            })
        }
        Some("rejected") => {
            let proposals =
                value["proposal_count"]
                    .as_u64()
                    .ok_or_else(|| RecipeRunError::Internal {
                        message: "rejected batch is missing its proposal count".to_owned(),
                    })? as usize;
            Ok(RecipeBatchOutcome::Rejected {
                category: BatchRejectionCategory::AtomicValidationFailed,
                proposals,
            })
        }
        _ => Err(RecipeRunError::Internal {
            message: "protocol result contains an unknown transformation-batch state".to_owned(),
        }),
    }
}

/// Stable public categories for recipe API failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeLimitCategory {
    RecipeFileBytes,
    DeclaredRecipeLimit,
    InvalidRunCap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsupportedRecipeCategory {
    FormatVersion,
    PatternLanguage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrammarBuildCategory {
    Source,
    Unsupported,
    GraphValidation,
    Conflict,
    ResourceLimit,
    Internal,
    Artifact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeParseCategory {
    UnexpectedToken,
    EarlyEof,
    LexicalFailure,
    Conflict,
    Internal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryBudgetCategory {
    SearchWork,
    CompletedMatches,
}

/// Closed typed error surface; `code` and `message` remain separate for CLI mapping.
#[derive(Clone, Debug)]
pub enum RecipeRunError {
    Io {
        message: String,
    },
    MalformedRecipe {
        message: String,
        details: Option<Value>,
    },
    UnsupportedRecipe {
        category: UnsupportedRecipeCategory,
        message: String,
        details: Option<Value>,
    },
    GrammarBuild {
        category: GrammarBuildCategory,
        message: String,
        span: Option<ByteSpan>,
        details: Option<Value>,
    },
    LexerSourceInvalid {
        message: String,
        span: Option<ByteSpan>,
    },
    LexerBuild {
        message: String,
    },
    DocumentParse {
        category: RecipeParseCategory,
        message: String,
        span: Option<ByteSpan>,
    },
    QueryCompile {
        message: String,
        details: Option<Value>,
    },
    QuerySchema {
        message: String,
        details: Option<Value>,
    },
    BudgetExceeded {
        category: QueryBudgetCategory,
        message: String,
        details: Option<Value>,
    },
    LimitExceeded {
        category: RecipeLimitCategory,
        message: String,
    },
    QueryEvaluation {
        message: String,
        details: Option<Value>,
    },
    StructuralView {
        message: String,
    },
    Internal {
        message: String,
    },
}

impl RecipeRunError {
    fn from_recipe_error(error: RecipeError) -> Self {
        match error.kind {
            "recipe_format" => Self::MalformedRecipe {
                message: error.message,
                details: error.details,
            },
            "recipe_version" => Self::UnsupportedRecipe {
                category: UnsupportedRecipeCategory::FormatVersion,
                message: error.message,
                details: error.details,
            },
            "recipe_pattern_unsupported" => Self::UnsupportedRecipe {
                category: UnsupportedRecipeCategory::PatternLanguage,
                message: error.message,
                details: error.details,
            },
            "recipe_limit" => Self::LimitExceeded {
                category: RecipeLimitCategory::DeclaredRecipeLimit,
                message: error.message,
            },
            "recipe_query_syntax" => Self::QueryCompile {
                message: error.message,
                details: error.details,
            },
            "recipe_query_schema" => Self::QuerySchema {
                message: error.message,
                details: error.details,
            },
            "recipe_query_budget" => Self::BudgetExceeded {
                category: budget_category(&error.details),
                message: error.message,
                details: error.details,
            },
            "recipe_query_evaluation" => Self::QueryEvaluation {
                message: error.message,
                details: error.details,
            },
            _ => Self::Internal {
                message: format!("{}: {}", error.kind, error.message),
            },
        }
    }

    fn grammar_build(error: ParserBuildError) -> Self {
        match error {
            ParserBuildError::Conflict { diagnostics } => {
                let details = diagnostics
                    .iter()
                    .map(|conflict| {
                        let kind = match conflict.kind {
                            pyglot::parser::ParserConflictKind::ShiftReduce => "shift_reduce",
                            pyglot::parser::ParserConflictKind::ReduceReduce => "reduce_reduce",
                            pyglot::parser::ParserConflictKind::Convergence => "convergence",
                        };
                        json!({
                            "kind": kind,
                            "lookahead": conflict.lookahead,
                            "symbol": conflict.symbol,
                            "participants": conflict.participants.len(),
                        })
                    })
                    .collect::<Vec<_>>();
                let message = format!(
                    "parser generation found {} conflict(s): {diagnostics:?}",
                    details.len()
                );
                Self::GrammarBuild {
                    category: GrammarBuildCategory::Conflict,
                    message,
                    span: None,
                    details: Some(json!({"conflicts": details})),
                }
            }
            ParserBuildError::Source(error) => Self::GrammarBuild {
                category: GrammarBuildCategory::Source,
                message: format!("parser plan could not be built: Source({error:?})"),
                span: Some(ByteSpan {
                    start: error.span.start,
                    end: error.span.end,
                }),
                details: None,
            },
            ParserBuildError::Unsupported(error) => Self::GrammarBuild {
                category: GrammarBuildCategory::Unsupported,
                message: format!("parser plan could not be built: {error:?}"),
                span: None,
                details: None,
            },
            // `GraphValidation` is the variant core added for refusals of the
            // programmatic-graph construction route: an input whose graph shape the
            // canonical construction refuses to interpret at all. It stays deliberately
            // distinct from `Conflict`, which reports a valid normalized grammar the
            // ELR(1) class cannot execute, and from `ResourceLimit`, which reports a
            // declared budget being saturated. This route builds from authored grammar
            // text, where core still reports a normalization refusal as `Internal`, so
            // the arm is unreachable today; it exists so that if the refusal ever
            // reaches this surface it renders its own typed payload instead of being
            // classified as an internal malfunction. `code()` keeps mapping it to the
            // generic `grammar` code until the arm becomes reachable and a consumer
            // actually needs to tell the two refusals apart.
            ParserBuildError::GraphValidation(error) => Self::GrammarBuild {
                category: GrammarBuildCategory::GraphValidation,
                message: format!("parser plan could not be built: GraphValidation({error:?})"),
                span: None,
                details: None,
            },
            // `..` deliberately: core widens this variant with the resource
            // dimension, the limit and the saturated observed lower bound.
            // This arm reports the authored rule only, so it must keep
            // compiling while the payload grows.
            ParserBuildError::ResourceLimit { rule, .. } => Self::GrammarBuild {
                category: GrammarBuildCategory::ResourceLimit,
                message: format!(
                    "parser plan could not be built: ResourceLimit {{ rule: {rule:?} }}"
                ),
                span: None,
                details: None,
            },
            ParserBuildError::Internal(message) => Self::GrammarBuild {
                category: GrammarBuildCategory::Internal,
                message: format!("parser plan could not be built: Internal({message:?})"),
                span: None,
                details: None,
            },
            ParserBuildError::Artifact(error) => Self::GrammarBuild {
                category: GrammarBuildCategory::Artifact,
                message: format!("parser plan could not be built: Artifact({error:?})"),
                span: None,
                details: None,
            },
        }
    }

    fn document_parse(error: StructuralError) -> Self {
        match error {
            StructuralError::Parse(failure) => {
                let (category, message) = parse_failure_parts(&failure);
                Self::DocumentParse {
                    category,
                    message,
                    span: failure.span.map(Into::into),
                }
            }
            other => Self::StructuralView {
                message: other.to_string(),
            },
        }
    }

    /// Stable machine-readable category code; never derive it from `message()`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io { .. } => "io",
            Self::MalformedRecipe { .. } => "recipe_format",
            Self::UnsupportedRecipe { category, .. } => match category {
                UnsupportedRecipeCategory::FormatVersion => "recipe_version",
                UnsupportedRecipeCategory::PatternLanguage => "recipe_pattern_unsupported",
            },
            Self::GrammarBuild { category, .. } => match category {
                GrammarBuildCategory::Conflict => "grammar_conflict",
                _ => "grammar",
            },
            Self::LexerSourceInvalid { .. } => "lexer_source",
            Self::LexerBuild { .. } => "scanner_build",
            Self::DocumentParse { category, .. } => match category {
                RecipeParseCategory::UnexpectedToken => "unexpected_token",
                RecipeParseCategory::EarlyEof => "early_eof",
                RecipeParseCategory::LexicalFailure => "lexical_failure",
                RecipeParseCategory::Conflict => "parse_conflict",
                RecipeParseCategory::Internal => "internal",
            },
            Self::QueryCompile { .. } => "recipe_query_syntax",
            Self::QuerySchema { .. } => "recipe_query_schema",
            Self::BudgetExceeded { .. } => "recipe_query_budget",
            Self::LimitExceeded { category, .. } => match category {
                RecipeLimitCategory::RecipeFileBytes => "recipe_limit",
                RecipeLimitCategory::DeclaredRecipeLimit => "recipe_limit",
                RecipeLimitCategory::InvalidRunCap => "recipe_limit",
            },
            Self::QueryEvaluation { .. } => "recipe_query_evaluation",
            Self::StructuralView { .. } => "structural_view",
            Self::Internal { .. } => "internal",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Io { message }
            | Self::MalformedRecipe { message, .. }
            | Self::UnsupportedRecipe { message, .. }
            | Self::GrammarBuild { message, .. }
            | Self::LexerSourceInvalid { message, .. }
            | Self::LexerBuild { message }
            | Self::DocumentParse { message, .. }
            | Self::QueryCompile { message, .. }
            | Self::QuerySchema { message, .. }
            | Self::BudgetExceeded { message, .. }
            | Self::LimitExceeded { message, .. }
            | Self::QueryEvaluation { message, .. }
            | Self::StructuralView { message }
            | Self::Internal { message } => message,
        }
    }

    pub fn span(&self) -> Option<ByteSpan> {
        match self {
            Self::GrammarBuild { span, .. }
            | Self::LexerSourceInvalid { span, .. }
            | Self::DocumentParse { span, .. } => *span,
            _ => None,
        }
    }

    /// Optional stable protocol details for the CLI compatibility projection.
    pub fn details(&self) -> Option<&Value> {
        match self {
            Self::MalformedRecipe { details, .. }
            | Self::UnsupportedRecipe { details, .. }
            | Self::GrammarBuild { details, .. }
            | Self::QueryCompile { details, .. }
            | Self::QuerySchema { details, .. }
            | Self::BudgetExceeded { details, .. }
            | Self::QueryEvaluation { details, .. } => details.as_ref(),
            _ => None,
        }
    }
}

impl fmt::Display for RecipeRunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code(), self.message())
    }
}

impl std::error::Error for RecipeRunError {}

fn budget_category(details: &Option<Value>) -> QueryBudgetCategory {
    match details
        .as_ref()
        .and_then(|details| details["cause"].as_str())
    {
        Some("search_work_budget_exhausted") => QueryBudgetCategory::SearchWork,
        _ => QueryBudgetCategory::CompletedMatches,
    }
}

fn parse_failure_parts(failure: &ParseFailure) -> (RecipeParseCategory, String) {
    let (category, base) = match &failure.kind {
        ParseFailureKind::UnexpectedToken => (
            RecipeParseCategory::UnexpectedToken,
            "unexpected input token".to_owned(),
        ),
        ParseFailureKind::EarlyEof => (
            RecipeParseCategory::EarlyEof,
            "input ended before the grammar was complete".to_owned(),
        ),
        ParseFailureKind::LexicalFailure => (
            RecipeParseCategory::LexicalFailure,
            "scanner could not produce the next token".to_owned(),
        ),
        ParseFailureKind::Conflict => (
            RecipeParseCategory::Conflict,
            "parser could not select one action".to_owned(),
        ),
        ParseFailureKind::Internal(message) => (RecipeParseCategory::Internal, message.clone()),
    };
    let message = if failure.expected.is_empty() {
        base
    } else {
        format!("{base}; expected {}", failure.expected.join(", "))
    };
    (category, message)
}
