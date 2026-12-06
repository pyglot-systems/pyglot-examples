//! Explicitly selected, bounded recipe-result presentation for the grammar workbench.
//!
//! Recipe execution stays in `pyglot_lab::recipe`; this module only submits the
//! current editor snapshots and renders the typed API result. Result spans are
//! useful only with both the exact immutable document buffer and the schema token
//! that produced them, so selection actions carry both identities back to the
//! Workbench for a final stale-result check.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;
use pyglot::pilot::token::TargetSpan;
use pyglot_lab::recipe::{
    BatchMemberOutcome, ByteSpan, CandidateValidationOutcome, CaptureContractOutcome,
    EffectiveRecipeLimits, RecipeBatchOutcome, RecipeDocumentSnapshot, RecipeEvidence,
    RecipeGuardOutcome, RecipeMetadata, RecipeNodeCategory, RecipeNodeResult, RecipeRunError,
    RecipeRunInput, RecipeRunOptions, RecipeRunOutcome, RecipeRunResult, RecipeSchemaIdentity,
    RecipeSet, RecipeSeverity, RecipeWithheldReason, TransformationOutcome,
};

const PAGE_SIZE: usize = 50;
const RESULT_CAP: usize = 1_000;
const WORK_CAP: usize = 100_000;
const MAX_DISPLAY_TEXT_CHARS: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecipeSourceKind {
    Grammar,
    Lexer,
    Input,
}

impl RecipeSourceKind {
    fn label(self) -> &'static str {
        match self {
            Self::Grammar => "grammar",
            Self::Lexer => "lexer",
            Self::Input => "input",
        }
    }
}

/// The worker either withholds oversized definitions before the facade parses them,
/// or returns the facade's typed run result unchanged.
#[derive(Debug)]
pub(crate) enum RecipeExecutionOutcome {
    SourceLimitExceeded {
        source: RecipeSourceKind,
        actual_bytes: usize,
        limit_bytes: usize,
    },
    Facade(Result<RecipeRunOutcome, RecipeRunError>),
}

#[derive(Default)]
pub struct ViewState {
    recipe_path_input: String,
    active_file_identity: Option<String>,
    recipe_set: Option<RecipeSet>,
    outcome: Option<RecipeExecutionOutcome>,
    expected_revision: Option<u64>,
    expected_snapshot: Option<RecipeDocumentSnapshot>,
    expected_schema: Option<RecipeSchemaIdentity>,
    schema_sources: Option<(String, String)>,
    grammar_schema_revision: u64,
    lexer_schema_revision: u64,
    schema_identity: Option<RecipeSchemaIdentity>,
    page_offset: usize,
    load_error: Option<String>,
}

/// One worker request bound to the exact source and schema snapshots submitted by the UI.
pub(crate) struct RecipeRequest {
    recipe_set: RecipeSet,
    snapshot: Option<RecipeDocumentSnapshot>,
    schema_identity: Option<RecipeSchemaIdentity>,
    options: RecipeRunOptions,
}

impl RecipeRequest {
    /// Check all editor inputs on the worker before calling the facade, whose source
    /// parsing precedes query result/work caps. Blank in-bound definitions remain
    /// missing sources and are reported by the facade as `Withheld`.
    pub(crate) fn run(&self, grammar: &str, lexer: &str, source: &str) -> RecipeExecutionOutcome {
        for (kind, actual_bytes, limit_bytes) in [
            (
                RecipeSourceKind::Grammar,
                grammar.len(),
                crate::MAX_DEFINITION_BYTES,
            ),
            (
                RecipeSourceKind::Lexer,
                lexer.len(),
                crate::MAX_DEFINITION_BYTES,
            ),
            (
                RecipeSourceKind::Input,
                source.len(),
                crate::MAX_INPUT_BYTES,
            ),
        ] {
            if actual_bytes > limit_bytes {
                return RecipeExecutionOutcome::SourceLimitExceeded {
                    source: kind,
                    actual_bytes,
                    limit_bytes,
                };
            }
        }

        let snapshot = self
            .snapshot
            .as_ref()
            .expect("an in-bound input has a prepared document snapshot");
        let schema_identity = self
            .schema_identity
            .as_ref()
            .expect("in-bound definitions have a prepared schema identity");
        RecipeExecutionOutcome::Facade(self.recipe_set.run(RecipeRunInput {
            grammar_source: (!grammar.trim().is_empty()).then_some(grammar),
            lexer_source: (!lexer.trim().is_empty()).then_some(lexer),
            snapshot,
            schema_identity: schema_identity.clone(),
            options: self.options,
        }))
    }
}

#[derive(Clone)]
pub(crate) struct SourceSelection {
    span: ByteSpan,
    snapshot: RecipeDocumentSnapshot,
    schema_identity: RecipeSchemaIdentity,
}

pub(crate) enum UiAction {
    SelectSource(SourceSelection),
    ChangePage(usize),
}

impl ViewState {
    /// A recipe is loaded only from the path the user entered; no directory or fixture discovery occurs.
    pub fn show_file_picker(&mut self, ui: &mut egui::Ui) -> bool {
        let mut loaded = false;
        ui.heading("Recipe results");
        ui.label("Select one saved recipe pack explicitly; test fixtures are not scanned.");
        ui.horizontal(|ui| {
            ui.add_sized(
                [300.0, 24.0],
                egui::TextEdit::singleline(&mut self.recipe_path_input)
                    .hint_text("path/to/recipe.json"),
            );
            if ui.button("Load selected file").clicked() {
                let requested = self.recipe_path_input.clone();
                loaded = self.load_path(&requested);
            }
        });
        if let Some(error) = &self.load_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if let (Some(file), Some(recipe)) = (&self.active_file_identity, &self.recipe_set) {
            let metadata = recipe.metadata();
            ui.small(format!(
                "Active file: {file} · pack {} v{} (format {})",
                metadata.id, metadata.version, metadata.format_version
            ));
        } else {
            ui.weak("No recipe pack is loaded.");
        }
        loaded
    }

    pub(crate) fn load_path(&mut self, path: &str) -> bool {
        self.recipe_path_input = path.to_owned();
        self.load_selected_file()
    }

    fn load_selected_file(&mut self) -> bool {
        let requested = self.recipe_path_input.trim();
        if requested.is_empty() {
            self.load_error = Some("Choose a recipe file path first.".to_owned());
            return false;
        }
        let path = PathBuf::from(requested);
        // Canonicalize before loading so visible provenance names the path handed
        // to the facade. Execution later uses the loaded set, not a second read or scan.
        let resolved_path = std::fs::canonicalize(&path).unwrap_or(path);
        match RecipeSet::load(&resolved_path) {
            Ok(recipe_set) => {
                let file_identity = resolved_path.display().to_string();
                self.active_file_identity = Some(file_identity);
                self.recipe_set = Some(recipe_set);
                self.page_offset = 0;
                self.outcome = None;
                self.expected_revision = None;
                self.expected_snapshot = None;
                self.expected_schema = None;
                self.load_error = None;
                true
            }
            Err(error) => {
                self.load_error = Some(format!("{}: {}", error.code(), error.message()));
                false
            }
        }
    }

    /// Invalidate the prior result and submit immutable document/schema identities.
    pub(crate) fn begin_run(
        &mut self,
        grammar: &str,
        lexer: &str,
        source: &str,
        revision: u64,
    ) -> Option<RecipeRequest> {
        self.outcome = None;
        self.expected_revision = None;
        self.expected_snapshot = None;
        self.expected_schema = None;
        let recipe_set = self.recipe_set.clone()?;
        self.expected_revision = Some(revision);

        // Avoid copying an over-limit target into the immutable facade snapshot on
        // the UI thread. The worker repeats the authoritative size checks before run.
        let snapshot = (source.len() <= crate::MAX_INPUT_BYTES).then(|| {
            RecipeDocumentSnapshot::new("visualizer input", revision, Arc::<str>::from(source))
        });
        self.expected_snapshot = snapshot.clone();

        let schema_identity = if grammar.len() <= crate::MAX_DEFINITION_BYTES
            && lexer.len() <= crate::MAX_DEFINITION_BYTES
        {
            let schema_changed =
                self.schema_sources
                    .as_ref()
                    .is_none_or(|(old_grammar, old_lexer)| {
                        old_grammar != grammar || old_lexer != lexer
                    });
            if schema_changed {
                match &self.schema_sources {
                    Some((old_grammar, old_lexer)) => {
                        if old_grammar != grammar {
                            self.grammar_schema_revision =
                                self.grammar_schema_revision.wrapping_add(1);
                        }
                        if old_lexer != lexer {
                            self.lexer_schema_revision = self.lexer_schema_revision.wrapping_add(1);
                        }
                    }
                    None => {
                        self.grammar_schema_revision = 1;
                        self.lexer_schema_revision = 1;
                    }
                }
                self.schema_sources = Some((grammar.to_owned(), lexer.to_owned()));
                self.schema_identity = Some(RecipeSchemaIdentity::new(
                    "visualizer grammar",
                    self.grammar_schema_revision,
                    "visualizer lexer",
                    self.lexer_schema_revision,
                ));
            }
            self.schema_identity.clone()
        } else {
            None
        };
        // Reuse the opaque schema token across input-only edits; caller-owned source
        // revision remains separate and invalidates source spans for every new buffer.
        self.expected_schema = schema_identity.clone();
        Some(RecipeRequest {
            recipe_set,
            snapshot,
            schema_identity,
            options: RecipeRunOptions {
                page_offset: self.page_offset,
                page_size: PAGE_SIZE,
                max_results: RESULT_CAP,
                max_work: WORK_CAP,
            },
        })
    }

    /// Accept only the current outer revision; complete results must also retain the exact
    /// document and schema identities allocated before the worker started.
    pub(crate) fn install_result(&mut self, outcome: RecipeExecutionOutcome, revision: u64) {
        if self.expected_revision != Some(revision) {
            return;
        }
        if let RecipeExecutionOutcome::Facade(Ok(RecipeRunOutcome::Complete(result))) = &outcome {
            if !self.result_matches_expected(result, revision) {
                return;
            }
            self.page_offset = result.page.offset;
        }
        self.outcome = Some(outcome);
    }

    pub(crate) fn change_page(&mut self, offset: usize) {
        self.page_offset = offset;
        self.outcome = None;
    }

    pub(crate) fn reset_page(&mut self) {
        self.page_offset = 0;
    }

    pub(crate) fn clear_inactive(&mut self) {
        self.outcome = None;
        self.expected_revision = None;
        self.expected_snapshot = None;
        self.expected_schema = None;
    }

    /// Convert a UI row selection only when the loaded result still owns the live input bytes.
    /// The span is rechecked as a UTF-8 range because it crosses from a library result
    /// into an editor cursor, even though the recipe API already returns byte spans.
    pub(crate) fn validate_selection(
        &self,
        selection: &SourceSelection,
        revision: u64,
        source: &str,
    ) -> Option<TargetSpan> {
        let expected_snapshot = self.expected_snapshot.as_ref()?;
        let expected_schema = self.expected_schema.as_ref()?;
        let Some(RecipeExecutionOutcome::Facade(Ok(RecipeRunOutcome::Complete(result)))) =
            self.outcome.as_ref()
        else {
            return None;
        };
        if !self.result_matches_expected(result, revision)
            || !selection.snapshot.same_instance(expected_snapshot)
            || !selection.schema_identity.same_instance(expected_schema)
            || !result.snapshot.same_instance(&selection.snapshot)
            || !result
                .schema_identity
                .same_instance(&selection.schema_identity)
            || selection.snapshot.revision() != revision
            || selection.snapshot.source() != source
        {
            return None;
        }
        let ByteSpan { start, end } = selection.span;
        if start >= end
            || end > source.len()
            || !source.is_char_boundary(start)
            || !source.is_char_boundary(end)
        {
            return None;
        }
        Some(TargetSpan { start, end })
    }

    fn result_matches_expected(&self, result: &RecipeRunResult, revision: u64) -> bool {
        self.expected_snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.revision() == revision && result.snapshot.same_instance(snapshot)
        }) && self
            .expected_schema
            .as_ref()
            .is_some_and(|schema| result.schema_identity.same_instance(schema))
    }

    pub(crate) fn show_results(
        &self,
        ui: &mut egui::Ui,
        source: &str,
        revision: u64,
        pending: bool,
        worker_error: Option<&str>,
    ) -> Option<UiAction> {
        ui.heading("Saved recipe results");
        if let (Some(file), Some(recipe)) = (&self.active_file_identity, &self.recipe_set) {
            show_recipe_provenance(ui, file, recipe.metadata());
        } else {
            ui.label("Load an explicit recipe pack from the left pane to run it here.");
            return None;
        }
        if let Some(error) = &self.load_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if pending {
            ui.spinner();
            ui.label("Running the current snapshot with the selected recipe…");
            return None;
        }
        if let Some(error) = worker_error {
            ui.colored_label(
                egui::Color32::LIGHT_RED,
                format!("Analysis worker unavailable: {error}"),
            );
        }
        let Some(outcome) = &self.outcome else {
            ui.label("No recipe result is attributed to the current source revision yet.");
            return None;
        };
        if self.expected_revision != Some(revision)
            || self.expected_snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.revision() != revision || snapshot.source() != source
            })
        {
            ui.colored_label(
                egui::Color32::YELLOW,
                "The displayed recipe result belongs to a stale source snapshot; source selection is disabled.",
            );
            return None;
        }
        match outcome {
            RecipeExecutionOutcome::SourceLimitExceeded {
                source,
                actual_bytes,
                limit_bytes,
            } => {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    format!(
                        "Withheld: {} is {actual_bytes} bytes; the workbench limit is {limit_bytes} bytes. Recipe execution was not started.",
                        source.label()
                    ),
                );
                None
            }
            RecipeExecutionOutcome::Facade(Err(error)) => {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    format!("{}: {}", error.code(), error.message()),
                );
                if let Some(span) = error.span() {
                    ui.small(format!(
                        "Diagnostic source bytes {}..{} (not necessarily target-input coordinates).",
                        span.start, span.end
                    ));
                }
                None
            }
            RecipeExecutionOutcome::Facade(Ok(RecipeRunOutcome::Withheld(reason))) => {
                ui.colored_label(egui::Color32::YELLOW, withheld_text(*reason));
                None
            }
            RecipeExecutionOutcome::Facade(Ok(RecipeRunOutcome::Complete(result))) => {
                if !self.result_matches_expected(result, revision) {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        "The result's source/schema identity no longer matches this editor; source selection is disabled.",
                    );
                    return None;
                }
                self.show_complete_result(ui, source, result)
            }
        }
    }

    fn show_complete_result(
        &self,
        ui: &mut egui::Ui,
        source: &str,
        result: &RecipeRunResult,
    ) -> Option<UiAction> {
        let file = self
            .active_file_identity
            .as_deref()
            .unwrap_or("<selected file>");
        show_recipe_provenance(ui, file, &result.recipe);
        ui.label(format!(
            "Input {} revision {} · schema {}@{} / {}@{}",
            result.snapshot.name(),
            result.snapshot.revision(),
            result.schema_identity.grammar_name(),
            result.schema_identity.grammar_revision(),
            result.schema_identity.lexer_name(),
            result.schema_identity.lexer_revision(),
        ));
        ui.label(format!(
            "{} total matches · page offset {}, {} returned, {} not shown on this page",
            result.page.total, result.page.offset, result.page.returned, result.page.omitted,
        ));
        ui.label(effective_limits_text(&result.limits));
        ui.label(format!("Batch: {}", batch_label(&result.batch)));

        let mut action = None;
        ui.horizontal(|ui| {
            if result.page.offset > 0 && ui.button("Previous page").clicked() {
                action = Some(UiAction::ChangePage(
                    result.page.offset.saturating_sub(result.page.limit),
                ));
            }
            if result.page.returned > 0
                && result.page.offset.saturating_add(result.page.returned) < result.page.total
                && ui.button("Next page").clicked()
            {
                action = Some(UiAction::ChangePage(
                    result.page.offset.saturating_add(result.page.returned),
                ));
            }
        });
        if result.page.returned == 0 {
            ui.weak(format!(
                "No matches are on this page ({} total across the recipe).",
                result.page.total
            ));
        }

        egui::ScrollArea::vertical()
            .id_salt("recipe-results-list")
            .show(ui, |ui| {
                for rule in &result.rules {
                    let source_text = rule_source_text(&rule.metadata.source);
                    ui.collapsing(
                        format!(
                            "{} · {} match(es) · q{} · {} · {}",
                            rule.metadata.id,
                            rule.total_matches,
                            rule.metadata.query_revision,
                            severity_label(rule.metadata.severity),
                            evidence_label(rule.metadata.evidence)
                        ),
                        |ui| {
                            // Repeat file and pack identity at each result group so rows remain
                            // attributable when viewed or copied independently of the header.
                            ui.small(format!(
                                "{} · {} v{} · rule {} · evidence {} · source {}",
                                file,
                                result.recipe.id,
                                result.recipe.version,
                                rule.metadata.id,
                                evidence_label(rule.metadata.evidence),
                                source_text.0
                            ));
                            ui.label(&rule.metadata.message);
                            ui.collapsing("Authored query / pattern", |ui| {
                                ui.code(source_text.1);
                            });
                            ui.small(format!(
                                "{} match(es) in this page group · {} not shown for this rule",
                                rule.page_matches, rule.omitted_matches
                            ));
                            for matched in &rule.matches {
                                ui.group(|ui| {
                                    ui.strong(format!("Match {}", matched.ordinal));
                                    let root_label = node_label("root", &matched.root);
                                    if let Some(span) = matched.root.span {
                                        if valid_span(source, span)
                                            && ui.button(format!("Select {root_label}")).clicked()
                                        {
                                            action = Some(self.selection_action(result, span));
                                        }
                                    } else {
                                        ui.label(format!("{root_label} · span unavailable"));
                                    }
                                    ui.label(format!(
                                        "Capture contract: {}",
                                        capture_contract_label(&matched.capture_contract)
                                    ));
                                    ui.label(format!("Guard: {}", guard_label(matched.guard)));
                                    ui.label(format!(
                                        "Candidate validation: {}",
                                        candidate_label(matched.candidate_validation)
                                    ));
                                    ui.label(format!(
                                        "Transformation: {} · batch member: {}",
                                        transformation_label(matched.transformation),
                                        batch_member_label(matched.batch_member)
                                    ));
                                    for capture in &matched.captures {
                                        let label = node_label(&format!("@{}", capture.name), &capture.node);
                                        if let Some(span) = capture.node.span {
                                            if valid_span(source, span)
                                                && ui.button(format!("Select {label}")).clicked()
                                            {
                                                action = Some(self.selection_action(result, span));
                                            }
                                        } else {
                                            ui.label(format!("{label} · span unavailable"));
                                        }
                                    }
                                    if !matched.matched_nodes.is_empty() {
                                        ui.small(format!(
                                            "{} matched structural node(s) retained for this embedding.",
                                            matched.matched_nodes.len()
                                        ));
                                    }
                                });
                            }
                        },
                    );
                }
            });
        action
    }

    fn selection_action(&self, result: &RecipeRunResult, span: ByteSpan) -> UiAction {
        UiAction::SelectSource(SourceSelection {
            span,
            snapshot: result.snapshot.clone(),
            schema_identity: result.schema_identity.clone(),
        })
    }
}

fn effective_limits_text(limits: &EffectiveRecipeLimits) -> String {
    format!(
        "Effective limits: {} results, {} work units, {} rows/page",
        limits.result_limit, limits.work_limit, limits.page_size
    )
}

fn show_recipe_provenance(ui: &mut egui::Ui, file: &str, recipe: &RecipeMetadata) {
    ui.strong(format!(
        "Recipe file: {file} · {} v{} (format {})",
        recipe.id, recipe.version, recipe.format_version
    ));
}

fn valid_span(source: &str, span: ByteSpan) -> bool {
    span.start < span.end
        && span.end <= source.len()
        && source.is_char_boundary(span.start)
        && source.is_char_boundary(span.end)
}

fn node_label(label: &str, node: &RecipeNodeResult) -> String {
    let category = match node.category {
        Some(RecipeNodeCategory::Component) => "component",
        Some(RecipeNodeCategory::Terminal) => "terminal",
        None => "unknown category",
    };
    let kind = node.kind.as_deref().unwrap_or("unknown kind");
    let span = node
        .span
        .map(|span| format!("bytes {}..{}", span.start, span.end))
        .unwrap_or_else(|| "span unavailable".to_owned());
    let text = node
        .text
        .as_deref()
        .map(display_text)
        .unwrap_or_else(|| "text unavailable".to_owned());
    format!("{label} · {category}:{kind} · {span} · {text}")
}

fn display_text(text: &str) -> String {
    let mut chars = text.chars();
    let displayed = chars
        .by_ref()
        .take(MAX_DISPLAY_TEXT_CHARS)
        .collect::<String>();
    if chars.next().is_some() {
        format!("{displayed}…")
    } else {
        displayed
    }
}

fn rule_source_text(source: &pyglot_lab::recipe::RecipeRuleSource) -> (&'static str, &str) {
    match source {
        pyglot_lab::recipe::RecipeRuleSource::StructuralQueryV1 { query } => {
            ("structural query", query)
        }
        pyglot_lab::recipe::RecipeRuleSource::BoundedJsonPatternV1 { pattern } => {
            ("bounded JSON pattern", pattern)
        }
    }
}

fn severity_label(severity: RecipeSeverity) -> &'static str {
    match severity {
        RecipeSeverity::Info => "info",
        RecipeSeverity::Warning => "warning",
        RecipeSeverity::Error => "error",
    }
}

fn evidence_label(evidence: RecipeEvidence) -> &'static str {
    match evidence {
        RecipeEvidence::SyntacticPatternOnly => "syntactic pattern only",
    }
}

fn capture_contract_label(outcome: &CaptureContractOutcome) -> String {
    match outcome {
        CaptureContractOutcome::Passed => "passed".to_owned(),
        CaptureContractOutcome::Violated { violations } => format!(
            "violated: {}",
            violations
                .iter()
                .map(|violation| format!(
                    "@{} expected {}..{}, got {}",
                    violation.name, violation.min, violation.max, violation.actual
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn guard_label(outcome: RecipeGuardOutcome) -> String {
    match outcome {
        RecipeGuardOutcome::NotRequested => "not requested".to_owned(),
        RecipeGuardOutcome::Passed => "passed".to_owned(),
        RecipeGuardOutcome::Rejected(category) => format!("rejected ({category:?})"),
        RecipeGuardOutcome::Unavailable(category) => format!("unavailable ({category:?})"),
    }
}

fn candidate_label(outcome: CandidateValidationOutcome) -> &'static str {
    match outcome {
        CandidateValidationOutcome::NotAttempted => "not attempted",
        CandidateValidationOutcome::CandidateValidated => "candidate validated",
        CandidateValidationOutcome::EditInvalid => "edit invalid",
    }
}

fn transformation_label(outcome: TransformationOutcome) -> &'static str {
    match outcome {
        TransformationOutcome::NotRequested => "not requested",
        TransformationOutcome::GuardRejected => "guard rejected",
        TransformationOutcome::GuardUnavailable => "guard unavailable",
        TransformationOutcome::ValidationLimitExceeded => "validation limit exceeded",
        TransformationOutcome::CandidateValidated => "candidate validated",
        TransformationOutcome::EditInvalid => "edit invalid",
        TransformationOutcome::BatchRejected => "batch rejected",
        TransformationOutcome::PreviewValidated => "preview validated",
    }
}

fn batch_member_label(outcome: BatchMemberOutcome) -> &'static str {
    match outcome {
        BatchMemberOutcome::NotSubmitted => "not submitted",
        BatchMemberOutcome::Rejected => "rejected",
        BatchMemberOutcome::PreviewValidated => "preview validated",
    }
}

fn batch_label(outcome: &RecipeBatchOutcome) -> String {
    match outcome {
        RecipeBatchOutcome::NotRequested => "not requested".to_owned(),
        RecipeBatchOutcome::NoEdits => "no edits".to_owned(),
        RecipeBatchOutcome::PreviewValidated {
            unique_edits,
            proposals,
        } => format!("preview validated ({unique_edits} unique edits, {proposals} proposals)"),
        RecipeBatchOutcome::Rejected {
            category,
            proposals,
        } => format!("rejected ({category:?}, {proposals} proposals)"),
    }
}

fn withheld_text(reason: RecipeWithheldReason) -> &'static str {
    match reason {
        RecipeWithheldReason::GrammarSourceMissing => {
            "Withheld: grammar source is missing; the recipe is not malformed."
        }
        RecipeWithheldReason::LexerSourceMissing => {
            "Withheld: lexer source is missing; the recipe is not malformed."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_outcome_labels_keep_rejected_states_distinct() {
        assert_eq!(
            transformation_label(TransformationOutcome::GuardRejected),
            "guard rejected"
        );
        assert_eq!(
            transformation_label(TransformationOutcome::GuardUnavailable),
            "guard unavailable"
        );
        assert_eq!(
            transformation_label(TransformationOutcome::ValidationLimitExceeded),
            "validation limit exceeded"
        );
        assert_eq!(
            transformation_label(TransformationOutcome::EditInvalid),
            "edit invalid"
        );
        assert_eq!(
            transformation_label(TransformationOutcome::BatchRejected),
            "batch rejected"
        );
        assert_eq!(
            transformation_label(TransformationOutcome::PreviewValidated),
            "preview validated"
        );
    }

    #[test]
    fn display_spans_are_exact_utf8_boundaries_and_node_text_is_bounded() {
        let source = "λ()";
        assert!(valid_span(source, ByteSpan { start: 0, end: 3 }));
        assert!(!valid_span(source, ByteSpan { start: 1, end: 3 }));
        assert!(!valid_span(source, ByteSpan { start: 0, end: 99 }));
        let text = "λ".repeat(MAX_DISPLAY_TEXT_CHARS + 2);
        assert!(display_text(&text).ends_with('…'));
        assert!(display_text(&text).chars().count() <= MAX_DISPLAY_TEXT_CHARS + 1);
    }

    fn sample_recipe() -> RecipeSet {
        RecipeSet::parse_json(include_bytes!("../recipes/parentheses-groups.recipe.json"))
            .expect("bundled sample is a valid explicit recipe pack")
    }

    fn sample_snapshot() -> RecipeDocumentSnapshot {
        RecipeDocumentSnapshot::new("test input", 41, Arc::<str>::from(crate::INPUT))
    }

    fn sample_schema() -> RecipeSchemaIdentity {
        RecipeSchemaIdentity::new("test grammar", 7, "test lexer", 9)
    }

    fn sample_options() -> RecipeRunOptions {
        RecipeRunOptions {
            page_offset: 0,
            page_size: PAGE_SIZE,
            max_results: RESULT_CAP,
            max_work: WORK_CAP,
        }
    }

    #[test]
    fn rendered_effective_limits_report_ui_clamps_below_recipe_declarations() {
        let declared_limits = include_str!("../recipes/parentheses-groups.recipe.json");
        assert!(declared_limits.contains("\"result_limit\": 5000"));
        assert!(declared_limits.contains("\"work_limit\": 500000"));

        let mut view = ViewState::default();
        view.recipe_set = Some(sample_recipe());
        let request = view
            .begin_run(crate::GRAMMAR, crate::LEXER, crate::INPUT, 77)
            .unwrap();
        let RecipeExecutionOutcome::Facade(Ok(RecipeRunOutcome::Complete(result))) =
            request.run(crate::GRAMMAR, crate::LEXER, crate::INPUT)
        else {
            panic!("the bounded sample run should complete")
        };
        assert_eq!(result.limits.result_limit, RESULT_CAP);
        assert_eq!(result.limits.work_limit, WORK_CAP);
        assert_eq!(result.limits.page_size, PAGE_SIZE);
        // This is the exact label emitted by the result view, not merely the request options.
        assert_eq!(
            effective_limits_text(&result.limits),
            format!(
                "Effective limits: {RESULT_CAP} results, {WORK_CAP} work units, {PAGE_SIZE} rows/page"
            )
        );
    }

    #[test]
    fn recipes_are_loaded_only_from_an_explicitly_selected_path() {
        let mut view = ViewState::default();
        assert!(view
            .begin_run(crate::GRAMMAR, crate::LEXER, crate::INPUT, 1)
            .is_none());
        assert!(view.active_file_identity.is_none());

        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("recipes/parentheses-groups.recipe.json");
        assert!(view.load_path(path.to_str().unwrap()));
        assert!(view.active_file_identity.is_some());
        assert_eq!(
            view.recipe_set.as_ref().unwrap().metadata().id,
            "pyglot.parentheses-groups"
        );
    }

    #[test]
    fn page_offset_beyond_total_and_zero_cap_are_handled_explicitly() {
        let recipe = sample_recipe();
        let snapshot = sample_snapshot();
        let schema = sample_schema();
        let result = recipe
            .run(RecipeRunInput {
                grammar_source: Some(crate::GRAMMAR),
                lexer_source: Some(crate::LEXER),
                snapshot: &snapshot,
                schema_identity: schema.clone(),
                options: RecipeRunOptions {
                    page_offset: usize::MAX,
                    ..sample_options()
                },
            })
            .expect("large page offset is a valid empty page request");
        let RecipeRunOutcome::Complete(result) = result else {
            panic!("the supplied grammar and lexer permit a complete run")
        };
        assert!(result.total_matches > 0);
        assert_eq!(result.page.offset, result.total_matches);
        assert_eq!(result.page.returned, 0);
        assert!(result.rules.iter().all(|rule| rule.matches.is_empty()));

        for options in [
            RecipeRunOptions {
                page_size: 0,
                ..sample_options()
            },
            RecipeRunOptions {
                max_results: 0,
                ..sample_options()
            },
            RecipeRunOptions {
                max_work: 0,
                ..sample_options()
            },
        ] {
            let error = recipe
                .run(RecipeRunInput {
                    grammar_source: Some(crate::GRAMMAR),
                    lexer_source: Some(crate::LEXER),
                    snapshot: &snapshot,
                    schema_identity: schema.clone(),
                    options,
                })
                .expect_err("zero UI caps must not be silently promoted to positive values");
            assert!(matches!(
                error,
                RecipeRunError::LimitExceeded {
                    category: pyglot_lab::recipe::RecipeLimitCategory::InvalidRunCap,
                    ..
                }
            ));
        }
    }

    #[test]
    fn absent_lexer_is_a_withheld_run_not_a_malformed_recipe() {
        let recipe = sample_recipe();
        let snapshot = sample_snapshot();
        let outcome = recipe
            .run(RecipeRunInput {
                grammar_source: Some(crate::GRAMMAR),
                lexer_source: None,
                snapshot: &snapshot,
                schema_identity: sample_schema(),
                options: sample_options(),
            })
            .expect("a missing sibling source is a typed withheld outcome");
        assert!(matches!(
            outcome,
            RecipeRunOutcome::Withheld(RecipeWithheldReason::LexerSourceMissing)
        ));
        let missing_grammar = recipe
            .run(RecipeRunInput {
                grammar_source: None,
                lexer_source: Some(crate::LEXER),
                snapshot: &snapshot,
                schema_identity: sample_schema(),
                options: sample_options(),
            })
            .expect("a missing grammar source is also a typed withheld outcome");
        assert!(matches!(
            missing_grammar,
            RecipeRunOutcome::Withheld(RecipeWithheldReason::GrammarSourceMissing)
        ));
    }

    #[test]
    fn span_publication_requires_exact_document_and_schema_identity() {
        let mut view = ViewState::default();
        view.recipe_set = Some(sample_recipe());
        view.active_file_identity = Some("explicitly-selected sample pack".to_owned());
        let revision = 41;
        let request = view
            .begin_run(crate::GRAMMAR, crate::LEXER, crate::INPUT, revision)
            .expect("loaded recipe creates a snapshot-bound request");
        let outcome = request.run(crate::GRAMMAR, crate::LEXER, crate::INPUT);
        view.install_result(outcome, revision);
        let result = match view.outcome.as_ref().unwrap() {
            RecipeExecutionOutcome::Facade(Ok(RecipeRunOutcome::Complete(result))) => result,
            other => panic!("expected a complete facade result, got {other:?}"),
        };
        let span = result.rules[0].matches[0].captures[0]
            .node
            .span
            .expect("captured delimiter has a source span");
        let UiAction::SelectSource(selection) = view.selection_action(result, span) else {
            panic!("a source span produces a source-selection action")
        };

        assert_eq!(
            view.validate_selection(&selection, revision, crate::INPUT),
            Some(TargetSpan {
                start: span.start,
                end: span.end
            })
        );
        assert_eq!(
            view.validate_selection(&selection, revision + 1, crate::INPUT),
            None
        );

        view.expected_schema = Some(RecipeSchemaIdentity::new(
            "other grammar",
            8,
            "other lexer",
            10,
        ));
        assert_eq!(
            view.validate_selection(&selection, revision, crate::INPUT),
            None
        );
        view.expected_schema = Some(selection.schema_identity.clone());

        let expected = view.expected_snapshot.clone().unwrap();
        let changed_source_identity =
            RecipeDocumentSnapshot::new(expected.name(), revision, Arc::<str>::from(crate::INPUT));
        view.expected_snapshot = Some(changed_source_identity);
        assert_eq!(
            view.validate_selection(&selection, revision, crate::INPUT),
            None
        );
    }

    #[test]
    fn schema_identity_is_separate_from_document_revision() {
        let mut view = ViewState::default();
        view.recipe_set = Some(sample_recipe());
        let first = view
            .begin_run(crate::GRAMMAR, crate::LEXER, "()", 1)
            .unwrap();
        let next_input = view
            .begin_run(crate::GRAMMAR, crate::LEXER, "(())", 2)
            .unwrap();
        assert!(first
            .schema_identity
            .as_ref()
            .unwrap()
            .same_instance(next_input.schema_identity.as_ref().unwrap()));
        assert!(!first
            .snapshot
            .as_ref()
            .unwrap()
            .same_instance(next_input.snapshot.as_ref().unwrap()));

        let changed_schema = view
            .begin_run("different grammar", crate::LEXER, "(())", 3)
            .unwrap();
        assert!(!next_input
            .schema_identity
            .as_ref()
            .unwrap()
            .same_instance(changed_schema.schema_identity.as_ref().unwrap()));
    }

    #[test]
    fn guard_rejection_remains_a_typed_per_match_outcome() {
        let source = r#"{
            "format":"pyglot-search-recipe","format_version":1,
            "id":"test.guard-rejection","version":1,"language":"pyglot-visualizer",
            "rules":[{
                "id":"reject-open","query_revision":1,"message":"guard rejection test",
                "severity":"warning","evidence":"syntactic_pattern_only",
                "source":{"kind":"structural_query_v1","query":"(component:Group (terminal:LEFT) @open (terminal:RIGHT) @close)"},
                "captures":[{"name":"open","min":1,"max":1},{"name":"close","min":1,"max":1}],
                "transform":{"kind":"replace_capture","capture":"open","replacement":"x",
                    "guard":{"kind":"capture_text_equals","capture":"open","expected":"not an opening token"}}
            }]
        }"#;
        let recipe = RecipeSet::parse_json(source.as_bytes()).unwrap();
        let snapshot = sample_snapshot();
        let result = recipe
            .run(RecipeRunInput {
                grammar_source: Some(crate::GRAMMAR),
                lexer_source: Some(crate::LEXER),
                snapshot: &snapshot,
                schema_identity: sample_schema(),
                options: sample_options(),
            })
            .unwrap();
        let RecipeRunOutcome::Complete(result) = result else {
            panic!("recipe run should complete")
        };
        let matched = &result.rules[0].matches[0];
        assert_eq!(
            matched.guard,
            RecipeGuardOutcome::Rejected(
                pyglot_lab::recipe::GuardRejectionCategory::PredicateNotSatisfied
            )
        );
        assert_eq!(matched.transformation, TransformationOutcome::GuardRejected);
        assert_eq!(
            transformation_label(matched.transformation),
            "guard rejected"
        );
    }
}
