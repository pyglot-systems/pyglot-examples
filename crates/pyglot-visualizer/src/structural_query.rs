use std::collections::HashMap;

use pyglot::{
    lex::GlobalScannerPlan,
    parser::ParserPlan,
    pilot::token::TargetSpan,
    structural::{
        compile_query, query_with_budgets, QueryError, StructuralDocument, StructuralPlan,
    },
};

pub(crate) const MAX_QUERY_BYTES: usize = 16 * 1024;
pub(crate) const MAX_QUERY_RESULTS: usize = 2_000;
pub(crate) const MAX_QUERY_WORK: usize = 100_000;

/// A pattern node in one strict query revision. Its ordinal follows the public
/// matcher's documented root-first pattern traversal, not a target-tree index.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PatternOccurrenceId {
    pub query_revision: u64,
    pub ordinal: usize,
}

/// A node index scoped to one structural document; indices from another source
/// snapshot are not interchangeable even when their numeric values coincide.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TargetNodeId {
    pub document_revision: u64,
    pub index: usize,
}

/// One complete query embedding, distinct from both its pattern occurrences and
/// the target nodes it happens to contain.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct EmbeddingId {
    pub document_revision: u64,
    pub query_revision: u64,
    pub ordinal: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MatchedPatternNode {
    pub occurrence: PatternOccurrenceId,
    pub target: TargetNodeId,
    pub kind: String,
    pub span: Option<TargetSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CaptureBinding {
    pub name: String,
    /// A binding is associated with a pattern occurrence only through its actual
    /// target-node identity. It remains `None` if the public mapping is ambiguous.
    pub occurrence: Option<PatternOccurrenceId>,
    pub target: TargetNodeId,
    pub span: Option<TargetSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Embedding {
    pub id: EmbeddingId,
    pub root: TargetNodeId,
    pub root_kind: String,
    pub root_span: Option<TargetSpan>,
    pub matched_nodes: Vec<MatchedPatternNode>,
    /// Captures stay grouped, and in the order supplied for this one embedding.
    pub captures: Vec<CaptureBinding>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueryDiagnosticStage {
    Syntax,
    Schema,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StructuralQueryStatus {
    Disabled,
    Pending,
    DocumentUnavailable(String),
    QueryDiagnostic {
        stage: QueryDiagnosticStage,
        message: String,
    },
    QueryInputLimit {
        actual_bytes: usize,
        limit_bytes: usize,
    },
    /// The matcher explicitly stopped before completing the result set.
    BudgetFailure(String),
    /// An execution error other than a documented budget failure is not a no-match.
    EvaluationFailure(String),
    NoMatches,
    Matches {
        count: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StructuralQueryViewModel {
    pub document_revision: u64,
    pub query_revision: u64,
    pub status: StructuralQueryStatus,
    /// Retains every embedding, including those overlapping or sharing target nodes.
    pub embeddings: Vec<Embedding>,
    /// Presentation-only source order; embedding identities retain engine order.
    pub display_order: Vec<EmbeddingId>,
}

impl StructuralQueryViewModel {
    pub(crate) fn pending(document_revision: u64, query_revision: u64) -> Self {
        Self {
            document_revision,
            query_revision,
            status: StructuralQueryStatus::Pending,
            embeddings: Vec::new(),
            display_order: Vec::new(),
        }
    }

    pub(crate) fn query_input_limit(
        document_revision: u64,
        query_revision: u64,
        actual_bytes: usize,
        limit_bytes: usize,
    ) -> Self {
        Self {
            document_revision,
            query_revision,
            status: StructuralQueryStatus::QueryInputLimit {
                actual_bytes,
                limit_bytes,
            },
            embeddings: Vec::new(),
            display_order: Vec::new(),
        }
    }

    pub(crate) fn disabled() -> Self {
        Self {
            document_revision: 0,
            query_revision: 0,
            status: StructuralQueryStatus::Disabled,
            embeddings: Vec::new(),
            display_order: Vec::new(),
        }
    }

    pub(crate) fn unavailable(
        document_revision: u64,
        query_revision: u64,
        message: String,
    ) -> Self {
        Self {
            document_revision,
            query_revision,
            status: StructuralQueryStatus::DocumentUnavailable(message),
            embeddings: Vec::new(),
            display_order: Vec::new(),
        }
    }

    pub(crate) fn embedding(&self, id: EmbeddingId) -> Option<&Embedding> {
        if id.document_revision != self.document_revision
            || id.query_revision != self.query_revision
        {
            return None;
        }
        self.embeddings
            .get(id.ordinal)
            .filter(|embedding| embedding.id == id)
    }

    /// Return all embeddings touching a source selection. This intentionally
    /// selects multiple groups when their matched nodes overlap in source.
    pub(crate) fn embeddings_for_source_span(&self, selection: TargetSpan) -> Vec<EmbeddingId> {
        if selection.start > selection.end {
            return Vec::new();
        }
        self.embeddings
            .iter()
            .filter(|embedding| {
                embedding
                    .matched_nodes
                    .iter()
                    .filter_map(|node| node.span)
                    .any(|span| spans_intersect_or_contain_caret(span, selection))
            })
            .map(|embedding| embedding.id)
            .collect()
    }
}

fn spans_intersect_or_contain_caret(span: TargetSpan, selection: TargetSpan) -> bool {
    if selection.start == selection.end {
        span.start <= selection.start && selection.start <= span.end
    } else {
        span.start < selection.end && selection.start < span.end
    }
}

/// Long-lived query context for one target snapshot. It owns the document and a
/// plan borrowing the worker-owned parser; query revisions can only read this
/// context, so they cannot silently rebuild or re-lex the target.
pub(crate) struct StructuralQuerySession<'parser> {
    plan: StructuralPlan<'parser>,
    document: StructuralDocument,
    document_revision: u64,
}

impl<'parser> StructuralQuerySession<'parser> {
    pub(crate) fn new(
        parser: &'parser ParserPlan,
        scanner_plan: &GlobalScannerPlan,
        source: String,
        document_revision: u64,
    ) -> Result<Self, String> {
        let plan = StructuralPlan::new(parser);
        let document = StructuralDocument::parse(&plan, scanner_plan, source)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            plan,
            document,
            document_revision,
        })
    }

    pub(crate) fn evaluate_query(
        &self,
        query_source: &str,
        query_revision: u64,
    ) -> StructuralQueryViewModel {
        self.evaluate_with_budgets(
            query_source,
            query_revision,
            MAX_QUERY_RESULTS,
            MAX_QUERY_WORK,
        )
    }

    fn evaluate_with_budgets(
        &self,
        query_source: &str,
        query_revision: u64,
        result_limit: usize,
        work_limit: usize,
    ) -> StructuralQueryViewModel {
        let syntax = match compile_query(query_source) {
            Ok(syntax) => syntax,
            Err(error) => {
                return self.diagnostic(query_revision, QueryDiagnosticStage::Syntax, error)
            }
        };
        let query = match self.plan.prepare_query(&syntax) {
            Ok(query) => query,
            Err(error) => {
                return self.diagnostic(query_revision, QueryDiagnosticStage::Schema, error)
            }
        };
        let matches =
            match query_with_budgets(self.document.tree(), &query, result_limit, work_limit) {
                Ok(matches) => matches,
                Err(error) if is_budget_failure(&error) => {
                    return StructuralQueryViewModel {
                        document_revision: self.document_revision,
                        query_revision,
                        status: StructuralQueryStatus::BudgetFailure(error.to_string()),
                        embeddings: Vec::new(),
                        display_order: Vec::new(),
                    }
                }
                Err(error) => {
                    return StructuralQueryViewModel {
                        document_revision: self.document_revision,
                        query_revision,
                        status: StructuralQueryStatus::EvaluationFailure(error.to_string()),
                        embeddings: Vec::new(),
                        display_order: Vec::new(),
                    }
                }
            };
        self.view_model_from_matches(matches, query_revision)
    }

    fn diagnostic(
        &self,
        query_revision: u64,
        stage: QueryDiagnosticStage,
        error: QueryError,
    ) -> StructuralQueryViewModel {
        StructuralQueryViewModel {
            document_revision: self.document_revision,
            query_revision,
            status: StructuralQueryStatus::QueryDiagnostic {
                stage,
                message: error.to_string(),
            },
            embeddings: Vec::new(),
            display_order: Vec::new(),
        }
    }

    fn view_model_from_matches(
        &self,
        matches: Vec<pyglot::structural::QueryMatch>,
        query_revision: u64,
    ) -> StructuralQueryViewModel {
        let mut embeddings = Vec::with_capacity(matches.len());
        for (embedding_ordinal, matched) in matches.into_iter().enumerate() {
            let id = EmbeddingId {
                document_revision: self.document_revision,
                query_revision,
                ordinal: embedding_ordinal,
            };
            let matched_nodes = matched
                .matched_nodes
                .into_iter()
                .enumerate()
                .map(|(pattern_ordinal, node_index)| {
                    let target = TargetNodeId {
                        document_revision: self.document_revision,
                        index: node_index,
                    };
                    MatchedPatternNode {
                        occurrence: PatternOccurrenceId {
                            query_revision,
                            ordinal: pattern_ordinal,
                        },
                        target,
                        kind: self.node_kind(node_index),
                        span: self.checked_node_span(node_index),
                    }
                })
                .collect::<Vec<_>>();

            // Captures are emitted in their own API-defined order. Resolve their
            // pattern occurrence through target identity, never through that order.
            let occurrence_by_target = occurrence_by_target(&matched_nodes);
            let captures = matched
                .captures
                .into_iter()
                .map(|(name, node_index)| {
                    let target = TargetNodeId {
                        document_revision: self.document_revision,
                        index: node_index,
                    };
                    CaptureBinding {
                        name,
                        occurrence: occurrence_by_target.get(&target).copied().flatten(),
                        target,
                        span: self.checked_node_span(node_index),
                    }
                })
                .collect();
            let root = TargetNodeId {
                document_revision: self.document_revision,
                index: matched.root,
            };
            embeddings.push(Embedding {
                id,
                root,
                root_kind: self.node_kind(matched.root),
                root_span: self.checked_node_span(matched.root),
                matched_nodes,
                captures,
            });
        }

        let status = if embeddings.is_empty() {
            StructuralQueryStatus::NoMatches
        } else {
            StructuralQueryStatus::Matches {
                count: embeddings.len(),
            }
        };
        let mut display_order = embeddings
            .iter()
            .map(|embedding| embedding.id)
            .collect::<Vec<_>>();
        display_order.sort_by_key(|id| {
            let embedding = &embeddings[id.ordinal];
            match embedding.root_span {
                Some(span) => (0usize, span.start, span.end, id.ordinal),
                None => (1usize, usize::MAX, usize::MAX, id.ordinal),
            }
        });
        StructuralQueryViewModel {
            document_revision: self.document_revision,
            query_revision,
            status,
            embeddings,
            display_order,
        }
    }

    fn node_kind(&self, node_index: usize) -> String {
        self.document
            .tree()
            .kind(node_index)
            .unwrap_or("<kind unavailable>")
            .to_owned()
    }

    fn checked_node_span(&self, node_index: usize) -> Option<TargetSpan> {
        let span = self.document.tree().node(node_index)?.span()?;
        self.document.source().get(span.start..span.end)?;
        Some(span)
    }

    #[cfg(test)]
    fn document_identity(&self) -> *const StructuralDocument {
        &self.document
    }
}

fn occurrence_by_target(
    nodes: &[MatchedPatternNode],
) -> HashMap<TargetNodeId, Option<PatternOccurrenceId>> {
    let mut occurrences = HashMap::new();
    for node in nodes {
        match occurrences.entry(node.target) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(Some(node.occurrence));
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                entry.insert(None);
            }
        }
    }
    occurrences
}

/// Classifies an engine error as a budget exhaustion rather than a generic
/// evaluation failure, so the interface can offer to raise the budgets instead
/// of reporting an internal error.
///
/// The coupling below is deliberate and pinned, not an accident of convenience:
/// the engine exposes only a message on `QueryError`, with no error kind, so the
/// two literals `"query search-work budget exceeded"` and
/// `"query completed-match limit exceeded"` are the only signal available. An
/// upstream reword silently reclassifies budget exhaustion as an evaluation
/// failure, which is invisible at runtime. The unit test
/// `budget_exhaustion_message_is_pinned_to_the_engine_contract` is the alarm for
/// that: it drives a real `query_with_budgets` exhaustion through the public API
/// and asserts this exact message text, so a reword fails the test loudly.
fn is_budget_failure(error: &QueryError) -> bool {
    matches!(
        error.0.as_str(),
        "query search-work budget exceeded" | "query completed-match limit exceeded"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyglot::{lex::GlobalScannerPlan, lexer_source, parser::ParserPlan};

    const GROUP_GRAMMAR: &str = "axiom Document\nterminal OPEN\nterminal BASE\nterminal CLOSE\n\nDocument = Node*\nNode = OPEN Node CLOSE | BASE\n";
    const GROUP_LEXER: &str =
        "OPEN = \"(\" -> OPEN\nBASE = \"x\" -> BASE\nCLOSE = \")\" -> CLOSE\nWHITESPACE = [\" \" \\t \\r \\n]+ -> skip\n";

    #[test]
    fn bundled_query_matches_the_default_parentheses_sample() {
        let parser = ParserPlan::build(crate::GRAMMAR).unwrap();
        let lexer = lexer_source::parse(crate::LEXER).unwrap();
        let scanner = GlobalScannerPlan::build_default(&lexer).unwrap();
        let session =
            StructuralQuerySession::new(&parser, &scanner, crate::INPUT.into(), 1).unwrap();
        let view = session.evaluate_query(
            "(component:Group (terminal:LEFT) @left (component:Document) @inside (terminal:RIGHT) @right)",
            1,
        );
        assert!(matches!(view.status, StructuralQueryStatus::Matches { .. }));
        assert!(view
            .embeddings
            .iter()
            .all(|embedding| embedding.captures.len() == 3));
    }

    #[test]
    fn invalid_queries_zero_matches_and_budget_failure_are_distinct() {
        let parser = ParserPlan::build(GROUP_GRAMMAR).unwrap();
        let source = lexer_source::parse(GROUP_LEXER).unwrap();
        let scanner = GlobalScannerPlan::build_default(&source).unwrap();
        let empty = StructuralQuerySession::new(&parser, &scanner, String::new(), 4).unwrap();

        assert!(matches!(
            empty.evaluate_query("(", 1).status,
            StructuralQueryStatus::QueryDiagnostic {
                stage: QueryDiagnosticStage::Syntax,
                ..
            }
        ));
        assert!(matches!(
            empty.evaluate_query("(component:Missing)", 2).status,
            StructuralQueryStatus::QueryDiagnostic {
                stage: QueryDiagnosticStage::Schema,
                ..
            }
        ));
        assert_eq!(
            empty.evaluate_query("(component:Node)", 3).status,
            StructuralQueryStatus::NoMatches
        );
        assert!(matches!(
            empty
                .evaluate_with_budgets("(component:Document)", 4, 10, 0)
                .status,
            StructuralQueryStatus::BudgetFailure(_)
        ));
    }

    /// Alarm for the string coupling in `is_budget_failure`. The engine reports
    /// budget exhaustion through a message only, so the two literals there are the
    /// whole signal. This test drives the public `query_with_budgets` API into each
    /// real exhaustion through the session and asserts the exact text: an upstream
    /// reword fails here loudly instead of silently reclassifying budget exhaustion
    /// as a generic evaluation failure.
    #[test]
    fn budget_exhaustion_messages_are_pinned_to_the_engine_contract() {
        let parser = ParserPlan::build(GROUP_GRAMMAR).unwrap();
        let source = lexer_source::parse(GROUP_LEXER).unwrap();
        let scanner = GlobalScannerPlan::build_default(&source).unwrap();
        let session = StructuralQuerySession::new(&parser, &scanner, "((x))".into(), 4).unwrap();
        let syntax = compile_query("(component:Node)").unwrap();
        let prepared = session.plan.prepare_query(&syntax).unwrap();

        let work_exhaustion = query_with_budgets(session.document.tree(), &prepared, 10, 0)
            .expect_err("a zero work budget cannot complete a search");
        assert!(is_budget_failure(&work_exhaustion));
        assert_eq!(
            work_exhaustion.to_string(),
            "query search-work budget exceeded",
            "the engine reworded its search-work budget message; update is_budget_failure"
        );

        let result_exhaustion =
            query_with_budgets(session.document.tree(), &prepared, 1, usize::MAX)
                .expect_err("one completed match cannot hold every node match");
        assert!(is_budget_failure(&result_exhaustion));
        assert_eq!(
            result_exhaustion.to_string(),
            "query completed-match limit exceeded",
            "the engine reworded its completed-match limit message; update is_budget_failure"
        );

        // Negative half of the classifier contract. The assertions above only prove
        // the two budget messages map to BudgetFailure, so a mutation making
        // `is_budget_failure` return true for every error still passes them. These
        // two fail that mutation: an error the engine raises for another reason must
        // stay a diagnostic or an evaluation failure, never a budget exhaustion that
        // offers to raise budgets that were never spent. Both errors come from the
        // engine itself rather than from a hand-built value, so the classification is
        // pinned against real engine output.
        let invalid_pattern = compile_query("(").expect_err("an unclosed pattern cannot compile");
        assert!(
            !is_budget_failure(&invalid_pattern),
            "a syntax error was classified as budget exhaustion"
        );
        let unknown_component = compile_query("(component:Missing)")
            .expect("a pattern naming an unknown component is still syntactically valid");
        let schema_error = session
            .plan
            .prepare_query(&unknown_component)
            .expect_err("the schema rejects a component it does not define");
        assert!(
            !is_budget_failure(&schema_error),
            "an unknown component was classified as budget exhaustion"
        );

        assert!(matches!(
            session
                .evaluate_with_budgets("(component:Node)", 5, 10, 0)
                .status,
            StructuralQueryStatus::BudgetFailure(_)
        ));
    }

    #[test]
    fn query_revisions_reuse_one_document_and_preserve_grouped_overlapping_embeddings() {
        let parser = ParserPlan::build(GROUP_GRAMMAR).unwrap();
        let source = lexer_source::parse(GROUP_LEXER).unwrap();
        let scanner = GlobalScannerPlan::build_default(&source).unwrap();
        let session = StructuralQuerySession::new(&parser, &scanner, "((x))".into(), 9).unwrap();
        let document_identity = session.document_identity();

        let first = session.evaluate_query("(component:Node (component:Node) @child) @group", 11);
        let second = session.evaluate_query("(component:Node (terminal:OPEN) @open) @group", 12);
        assert_eq!(session.document_identity(), document_identity);
        assert_eq!(first.document_revision, 9);
        assert_eq!(second.document_revision, 9);
        assert_eq!(second.query_revision, 12);
        assert_eq!(first.embeddings.len(), 2);
        assert_eq!(first.embeddings[0].captures.len(), 2);

        let overlapping = first.embeddings_for_source_span(TargetSpan { start: 2, end: 3 });
        assert_eq!(overlapping.len(), 2);
        assert_ne!(overlapping[0], overlapping[1]);
        assert!(overlapping.iter().all(|id| first.embedding(*id).is_some()));

        for embedding in &first.embeddings {
            let outer = embedding
                .captures
                .iter()
                .find(|capture| capture.name == "group")
                .unwrap();
            let child = embedding
                .captures
                .iter()
                .find(|capture| capture.name == "child")
                .unwrap();
            assert_ne!(outer.target, child.target);
            assert_eq!(embedding.captures[0].name, "child");
            assert_eq!(embedding.captures[1].name, "group");
            assert_eq!(child.occurrence.unwrap().ordinal, 1);
            assert_eq!(outer.occurrence.unwrap().ordinal, 0);
            assert_eq!(outer.occurrence.unwrap().query_revision, 11);
            assert_eq!(outer.target.document_revision, 9);
            assert_eq!(embedding.id.document_revision, 9);
            assert_eq!(embedding.id.query_revision, 11);
        }
    }

    #[test]
    fn capture_spans_are_exact_utf8_byte_ranges_and_occurrences_map_by_node_identity() {
        let grammar = "axiom Document\nterminal WORD\nDocument = WORD*\n";
        let lexer = "WORD = [\"λ\"]+ -> WORD\n";
        let parser = ParserPlan::build(grammar).unwrap();
        let source = lexer_source::parse(lexer).unwrap();
        let scanner = GlobalScannerPlan::build_default(&source).unwrap();
        let session = StructuralQuerySession::new(&parser, &scanner, "λλ".into(), 2).unwrap();
        let snapshot = session.evaluate_query("(terminal:WORD) @word", 3);
        let capture = &snapshot.embeddings[0].captures[0];
        assert_eq!(capture.span, Some(TargetSpan { start: 0, end: 4 }));
        assert_eq!(capture.occurrence.unwrap().ordinal, 0);
        assert_eq!(
            capture.target.index,
            snapshot.embeddings[0].matched_nodes[0].target.index
        );
        assert_eq!(snapshot.display_order, vec![snapshot.embeddings[0].id]);
    }

    #[test]
    fn invalid_utf8_boundaries_never_become_source_spans() {
        assert_eq!("λ".get(1..2), None);
        let raw = StructuralQueryViewModel {
            document_revision: 1,
            query_revision: 1,
            status: StructuralQueryStatus::NoMatches,
            embeddings: Vec::new(),
            display_order: Vec::new(),
        };
        assert!(raw
            .embeddings_for_source_span(TargetSpan { start: 2, end: 1 })
            .is_empty());
    }
}
