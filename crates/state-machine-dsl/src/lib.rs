//! A small, conventional state-machine DSL example split into syntax,
//! structural extraction, semantic validation, and execution.
//!
//! Structural roles describe checked child positions in this grammar. They
//! expose identifier slots but do not resolve those identifiers; [`validate`]
//! performs the domain-specific state-name binding in a separate phase.
//!
//! The separation is deliberate: recognition stays valid for a machine whose
//! references are still broken, which is the state a source file is in while it
//! is being written. An editor can extract declarations from a file that
//! [`validate`] rejects, and the two phases never compete over which error wins.
//!
//! Every report and rendering follows declaration order. Hash containers are
//! membership tests only and are never iterated, so golden fixtures cannot
//! reorder themselves between runs or platforms.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use pyglot::lexer::GlobalScannerPlan;
use pyglot::parser::{ParseFailureKind, ParserPlan};
use pyglot::pilot::token::TargetSpan;
use pyglot::structural::{
    query, FieldOutcome, QueryMatch, StructuralDocument, StructuralError, StructuralNodeView,
    StructuralPlan, StructuralRole,
};
use pyglot::syntax::lexer as lexer_source;

const GRAMMAR: &str = include_str!("../grammars/state-machine.pyglot");
const LEXER: &str = include_str!("../grammars/state-machine.lex");
const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_EDIT_IDENTIFIER_BYTES: usize = 64;

/// Revision assigned by the owner of one exact source snapshot.
///
/// Revisions are document-local and are never allocated globally. Declaration
/// identities derived from them are meaningful only with the machine snapshot
/// that produced them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceRevision(u64);

impl SourceRevision {
    /// Wrap a caller-owned document revision number.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Numeric value supplied by the snapshot owner.
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// A state declaration identity bound to one exact source snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StateId {
    revision: SourceRevision,
    source_snapshot: Arc<str>,
    index: usize,
}

impl StateId {
    /// Revision whose declaration order defines this identity.
    pub const fn revision(&self) -> SourceRevision {
        self.revision
    }

    /// Source-order state declaration index within that revision.
    pub const fn index(&self) -> usize {
        self.index
    }
}

/// A transition declaration identity bound to one exact source snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TransitionId {
    revision: SourceRevision,
    source_snapshot: Arc<str>,
    index: usize,
}

impl TransitionId {
    /// Revision whose declaration order defines this identity.
    pub const fn revision(&self) -> SourceRevision {
        self.revision
    }

    /// Source-order transition declaration index within that revision.
    pub const fn index(&self) -> usize {
        self.index
    }
}

/// Syntax/structure diagnostics produced before semantic state validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceDiagnostic {
    /// A bundled grammar, lexer, role, or query failed to prepare.
    Setup(String),
    /// The scanner found an input token outside the authored lexical subset.
    UnsupportedToken {
        token: String,
        span: Option<TargetSpan>,
    },
    /// The scanner succeeded, but the token sequence did not match the grammar.
    Syntax {
        kind: ParseFailureKind,
        expected: Vec<String>,
        span: Option<TargetSpan>,
    },
    /// A successful parse could not be represented by the expected structural view.
    Structure(String),
}

impl fmt::Display for SourceDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(message) => write!(formatter, "state-machine setup failed: {message}"),
            Self::UnsupportedToken { token, span } => write!(
                formatter,
                "unsupported token {token:?}{}",
                span_suffix(span)
            ),
            Self::Syntax {
                kind,
                expected,
                span,
            } => {
                write!(formatter, "syntax error ({kind:?}){}", span_suffix(span))?;
                if !expected.is_empty() {
                    write!(formatter, "; expected {}", expected.join(", "))?;
                }
                Ok(())
            }
            Self::Structure(message) => {
                write!(formatter, "structural extraction failed: {message}")
            }
        }
    }
}

impl std::error::Error for SourceDiagnostic {}

fn span_suffix(span: &Option<TargetSpan>) -> String {
    match span {
        Some(span) => format!(" at bytes {}..{}", span.start, span.end),
        None => String::new(),
    }
}

/// Syntax-only declarations extracted from one accepted source snapshot.
///
/// Repeated declarations and unresolved references are preserved here so the
/// semantic phase can report all applicable validation issues in one pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineSpec {
    name: String,
    source_revision: SourceRevision,
    source_snapshot: String,
    states: Vec<StateDeclaration>,
    initials: Vec<InitialDeclaration>,
    transitions: Vec<TransitionDeclaration>,
}

impl MachineSpec {
    /// Name written after the `machine` keyword.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Caller-owned revision for this exact source snapshot.
    pub fn source_revision(&self) -> SourceRevision {
        self.source_revision
    }

    /// State declarations in source order, including duplicates.
    pub fn states(&self) -> &[StateDeclaration] {
        &self.states
    }

    /// Initial-state declarations in source order.
    pub fn initials(&self) -> &[InitialDeclaration] {
        &self.initials
    }

    /// Transition declarations in source order, including repeated keys.
    pub fn transitions(&self) -> &[TransitionDeclaration] {
        &self.transitions
    }
}

/// One syntactic state declaration and its source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateDeclaration {
    name: String,
    span: Option<TargetSpan>,
    name_span: Option<TargetSpan>,
}

impl StateDeclaration {
    /// Declared state identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Bounding UTF-8 byte span supplied by the structural parse.
    pub fn span(&self) -> Option<TargetSpan> {
        self.span
    }

    /// Exact identifier token span, when supplied by the structural view.
    pub fn name_span(&self) -> Option<TargetSpan> {
        self.name_span
    }
}

/// One syntactic initial-state declaration and its source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitialDeclaration {
    name: String,
    span: Option<TargetSpan>,
    name_span: Option<TargetSpan>,
}

impl InitialDeclaration {
    /// Referenced initial-state identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Bounding UTF-8 byte span supplied by the structural parse.
    pub fn span(&self) -> Option<TargetSpan> {
        self.span
    }

    /// Exact identifier token span, when supplied by the structural view.
    pub fn name_span(&self) -> Option<TargetSpan> {
        self.name_span
    }
}

/// One syntactic transition declaration and its source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransitionDeclaration {
    source: String,
    target: String,
    event: String,
    span: Option<TargetSpan>,
    source_span: Option<TargetSpan>,
    target_span: Option<TargetSpan>,
    event_span: Option<TargetSpan>,
}

impl TransitionDeclaration {
    /// Source-state identifier as written in the declaration.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Target-state identifier as written in the declaration.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// Event token accepted by this transition.
    pub fn event(&self) -> &str {
        &self.event
    }

    /// Bounding UTF-8 byte span supplied by the structural parse.
    pub fn span(&self) -> Option<TargetSpan> {
        self.span
    }

    /// Exact source-state identifier token span.
    pub fn source_span(&self) -> Option<TargetSpan> {
        self.source_span
    }

    /// Exact target-state identifier token span.
    pub fn target_span(&self) -> Option<TargetSpan> {
        self.target_span
    }

    /// Exact event identifier token span.
    pub fn event_span(&self) -> Option<TargetSpan> {
        self.event_span
    }
}

/// Parse and structurally extract one state-machine source file.
///
/// The query results find declaration components; checked caller-declared
/// structural roles then name each declaration's identifier positions. This
/// phase intentionally does not decide whether a referenced state exists.
pub fn parse_source(source: &str) -> Result<MachineSpec, SourceDiagnostic> {
    parse_source_with_revision(source, SourceRevision::default())
}

/// Parse one exact source snapshot and bind its local declaration identities to `revision`.
///
/// The caller must increment its document-local revision whenever the source changes;
/// IDs from another revision are not valid for source navigation or edits.
pub fn parse_source_with_revision(
    source: &str,
    revision: SourceRevision,
) -> Result<MachineSpec, SourceDiagnostic> {
    let parser = ParserPlan::build(GRAMMAR)
        .map_err(|error| SourceDiagnostic::Setup(format!("grammar: {error:?}")))?;
    let lexer_spec = lexer_source::parse(LEXER)
        .map_err(|error| SourceDiagnostic::Setup(format!("lexer: {error:?}")))?;
    let scanner = GlobalScannerPlan::build_default(&lexer_spec)
        .map_err(|error| SourceDiagnostic::Setup(format!("scanner: {error:?}")))?;

    // These child indices are schema contracts justified by the authored
    // productions below; they are not semantic bindings or parser provenance.
    let structural = StructuralPlan::with_roles(
        &parser,
        [
            StructuralRole::new("Machine", "name", "IDENTIFIER", true, 1, false),
            StructuralRole::new("StateDecl", "name", "IDENTIFIER", true, 1, false),
            StructuralRole::new("InitialDecl", "name", "IDENTIFIER", true, 1, false),
            StructuralRole::new("TransitionDecl", "source", "IDENTIFIER", true, 1, false),
            StructuralRole::new("TransitionDecl", "target", "IDENTIFIER", true, 3, false),
            StructuralRole::new("TransitionDecl", "event", "IDENTIFIER", true, 5, false),
        ],
    )
    .map_err(|error| SourceDiagnostic::Setup(format!("structural roles: {error}")))?;

    let document = StructuralDocument::parse(&structural, &scanner, source.to_owned())
        .map_err(|error| map_structural_error(error, source))?;
    let root = document.root_node();
    if root.kind() != "Machine" {
        return Err(SourceDiagnostic::Structure(format!(
            "expected Machine root, observed {:?}",
            root.kind()
        )));
    }

    let mut machine = MachineSpec {
        name: required_field_text(&root, "name")?,
        source_revision: revision,
        source_snapshot: source.to_owned(),
        states: Vec::new(),
        initials: Vec::new(),
        transitions: Vec::new(),
    };

    let state_query = structural
        .compile_query("(component:StateDecl) @state")
        .map_err(|error| SourceDiagnostic::Setup(format!("state query: {error}")))?;
    for matched in query(document.tree(), &state_query)
        .map_err(|error| SourceDiagnostic::Setup(format!("state query execution: {error}")))?
    {
        let declaration = captured_view(&document, &matched, "state")?;
        let (name, name_span) = required_field(&declaration, "name")?;
        machine.states.push(StateDeclaration {
            name,
            span: declaration.span(),
            name_span,
        });
    }

    let initial_query = structural
        .compile_query("(component:InitialDecl) @initial")
        .map_err(|error| SourceDiagnostic::Setup(format!("initial query: {error}")))?;
    for matched in query(document.tree(), &initial_query)
        .map_err(|error| SourceDiagnostic::Setup(format!("initial query execution: {error}")))?
    {
        let declaration = captured_view(&document, &matched, "initial")?;
        let (name, name_span) = required_field(&declaration, "name")?;
        machine.initials.push(InitialDeclaration {
            name,
            span: declaration.span(),
            name_span,
        });
    }

    let transition_query = structural
        .compile_query("(component:TransitionDecl) @transition")
        .map_err(|error| SourceDiagnostic::Setup(format!("transition query: {error}")))?;
    for matched in query(document.tree(), &transition_query)
        .map_err(|error| SourceDiagnostic::Setup(format!("transition query execution: {error}")))?
    {
        let declaration = captured_view(&document, &matched, "transition")?;
        let (source, source_span) = required_field(&declaration, "source")?;
        let (target, target_span) = required_field(&declaration, "target")?;
        let (event, event_span) = required_field(&declaration, "event")?;
        machine.transitions.push(TransitionDeclaration {
            source,
            target,
            event,
            span: declaration.span(),
            source_span,
            target_span,
            event_span,
        });
    }

    Ok(machine)
}

fn captured_view<'a>(
    document: &'a StructuralDocument,
    matched: &QueryMatch,
    capture_name: &str,
) -> Result<StructuralNodeView<'a>, SourceDiagnostic> {
    let node_id = matched
        .captures
        .iter()
        .find(|(name, _)| name == capture_name)
        .map(|(_, node_id)| *node_id)
        .ok_or_else(|| {
            SourceDiagnostic::Structure(format!("query omitted required capture {capture_name:?}"))
        })?;
    document.node_view(node_id).ok_or_else(|| {
        SourceDiagnostic::Structure(format!("query returned invalid node id {node_id}"))
    })
}

fn required_field_text(
    node: &StructuralNodeView<'_>,
    field: &str,
) -> Result<String, SourceDiagnostic> {
    required_field(node, field).map(|(text, _)| text)
}

fn required_field(
    node: &StructuralNodeView<'_>,
    field: &str,
) -> Result<(String, Option<TargetSpan>), SourceDiagnostic> {
    match node.field(field) {
        FieldOutcome::Present(value) => {
            let text = value.text().map(str::to_owned).ok_or_else(|| {
                SourceDiagnostic::Structure(format!(
                    "role {field:?} on {:?} has no checked source text",
                    node.kind()
                ))
            })?;
            Ok((text, value.span()))
        }
        // Taking the first repeated child would invent a source identity the
        // grammar never singled out; preserve the checked single-field contract.
        FieldOutcome::Many(_) => Err(SourceDiagnostic::Structure(format!(
            "required role {field:?} on {:?} repeats and has no single value",
            node.kind()
        ))),
        FieldOutcome::Absent => Err(SourceDiagnostic::Structure(format!(
            "required role {field:?} on {:?} was absent",
            node.kind()
        ))),
        FieldOutcome::Unavailable => Err(SourceDiagnostic::Structure(format!(
            "role {field:?} is unavailable on {:?}",
            node.kind()
        ))),
    }
}

fn map_structural_error(error: StructuralError, source: &str) -> SourceDiagnostic {
    match error {
        StructuralError::Parse(failure) if failure.kind == ParseFailureKind::LexicalFailure => {
            let token = failure
                .span
                .and_then(|span| source.get(span.start..span.end))
                .unwrap_or("<unavailable>")
                .to_owned();
            SourceDiagnostic::UnsupportedToken {
                token,
                span: failure.span,
            }
        }
        StructuralError::Parse(failure) => SourceDiagnostic::Syntax {
            kind: failure.kind,
            expected: failure.expected,
            span: failure.span,
        },
        other => SourceDiagnostic::Structure(other.to_string()),
    }
}

/// Semantic issues found after syntax and structural extraction succeeded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationIssue {
    DuplicateState {
        name: String,
        span: Option<TargetSpan>,
    },
    MissingInitialState,
    MultipleInitialStates {
        count: usize,
        span: Option<TargetSpan>,
    },
    UnknownInitialState {
        name: String,
        span: Option<TargetSpan>,
    },
    UnknownTransitionSource {
        name: String,
        event: String,
        span: Option<TargetSpan>,
    },
    UnknownTransitionTarget {
        name: String,
        event: String,
        span: Option<TargetSpan>,
    },
    DuplicateTransition {
        source: String,
        event: String,
        target: String,
        span: Option<TargetSpan>,
    },
    ConflictingTransition {
        source: String,
        event: String,
        existing_target: String,
        conflicting_target: String,
        span: Option<TargetSpan>,
    },
}

impl fmt::Display for ValidationIssue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateState { name, span } => {
                write!(formatter, "duplicate state {name:?}{}", span_suffix(span))
            }
            Self::MissingInitialState => formatter.write_str("machine must declare one initial state"),
            Self::MultipleInitialStates { count, span } => write!(
                formatter,
                "machine declares {count} initial states; exactly one is required{}",
                span_suffix(span)
            ),
            Self::UnknownInitialState { name, span } => write!(
                formatter,
                "initial state {name:?} is not declared{}",
                span_suffix(span)
            ),
            Self::UnknownTransitionSource { name, event, span } => write!(
                formatter,
                "transition source state {name:?} for event {event:?} is not declared{}",
                span_suffix(span)
            ),
            Self::UnknownTransitionTarget { name, event, span } => write!(
                formatter,
                "transition target state {name:?} for event {event:?} is not declared{}",
                span_suffix(span)
            ),
            Self::DuplicateTransition { source, event, target, span } => write!(
                formatter,
                "duplicate transition {source:?} --{event}--> {target:?}{}",
                span_suffix(span)
            ),
            Self::ConflictingTransition {
                source,
                event,
                existing_target,
                conflicting_target,
                span,
            } => write!(
                formatter,
                "transition {source:?} on {event:?} targets both {existing_target:?} and {conflicting_target:?}{}",
                span_suffix(span)
            ),
        }
    }
}

/// Validate names and determinism, then build the executable machine.
///
/// State references are resolved here by exact identifier spelling. A `(state,
/// event)` pair may have exactly one target, making execution deterministic.
pub fn validate(spec: &MachineSpec) -> Result<StateMachine, Vec<ValidationIssue>> {
    let mut issues = Vec::new();
    // The map supplies exact source-order indices after validation; diagnostics
    // still follow the source vectors, never hash iteration order.
    let mut state_indices = HashMap::<&str, usize>::with_capacity(spec.states.len());
    for (index, state) in spec.states.iter().enumerate() {
        if state_indices.insert(state.name.as_str(), index).is_some() {
            issues.push(ValidationIssue::DuplicateState {
                name: state.name.clone(),
                span: state.span,
            });
        }
    }

    match spec.initials.as_slice() {
        [] => issues.push(ValidationIssue::MissingInitialState),
        [_] => {}
        many => issues.push(ValidationIssue::MultipleInitialStates {
            count: many.len(),
            // The second declaration is the first point where the source
            // establishes multiplicity, so it remains the earliest blame site.
            span: many.get(1).and_then(|initial| initial.span),
        }),
    }
    for initial in &spec.initials {
        if !state_indices.contains_key(initial.name.as_str()) {
            issues.push(ValidationIssue::UnknownInitialState {
                name: initial.name.clone(),
                span: initial.span,
            });
        }
    }

    let mut transition_targets = HashMap::<(String, String), String>::new();
    for transition in &spec.transitions {
        if !state_indices.contains_key(transition.source.as_str()) {
            issues.push(ValidationIssue::UnknownTransitionSource {
                name: transition.source.clone(),
                event: transition.event.clone(),
                span: transition.span,
            });
        }
        if !state_indices.contains_key(transition.target.as_str()) {
            issues.push(ValidationIssue::UnknownTransitionTarget {
                name: transition.target.clone(),
                event: transition.event.clone(),
                span: transition.span,
            });
        }

        let key = (transition.source.clone(), transition.event.clone());
        // Equal keys with unequal targets are nondeterministic; keeping this
        // distinction prevents a conflicting edge from becoming executable.
        if let Some(existing_target) = transition_targets.get(&key) {
            if existing_target == &transition.target {
                issues.push(ValidationIssue::DuplicateTransition {
                    source: transition.source.clone(),
                    event: transition.event.clone(),
                    target: transition.target.clone(),
                    span: transition.span,
                });
            } else {
                issues.push(ValidationIssue::ConflictingTransition {
                    source: transition.source.clone(),
                    event: transition.event.clone(),
                    existing_target: existing_target.clone(),
                    conflicting_target: transition.target.clone(),
                    span: transition.span,
                });
            }
        } else {
            transition_targets.insert(key, transition.target.clone());
        }
    }

    if !issues.is_empty() {
        return Err(issues);
    }

    let initial_declaration = spec
        .initials
        .first()
        .expect("a validated machine has exactly one initial declaration");
    let initial_index = *state_indices
        .get(initial_declaration.name.as_str())
        .expect("validated initial state resolves");
    let revision = spec.source_revision;
    let source_snapshot: Arc<str> = Arc::from(spec.source_snapshot.as_str());
    let state_sources = spec
        .states
        .iter()
        .enumerate()
        .map(|(index, state)| StateSource {
            id: StateId {
                revision,
                source_snapshot: source_snapshot.clone(),
                index,
            },
            name: state.name.clone(),
            declaration_span: state.span,
            name_span: state.name_span,
        })
        .collect();
    let transitions = spec
        .transitions
        .iter()
        .enumerate()
        .map(|(index, transition)| Transition {
            id: TransitionId {
                revision,
                source_snapshot: source_snapshot.clone(),
                index,
            },
            source: transition.source.clone(),
            target: transition.target.clone(),
            event: transition.event.clone(),
            source_state: StateId {
                revision,
                source_snapshot: source_snapshot.clone(),
                index: *state_indices
                    .get(transition.source.as_str())
                    .expect("validated transition source resolves"),
            },
            target_state: StateId {
                revision,
                source_snapshot: source_snapshot.clone(),
                index: *state_indices
                    .get(transition.target.as_str())
                    .expect("validated transition target resolves"),
            },
            declaration_span: transition.span,
            source_span: transition.source_span,
            target_span: transition.target_span,
            event_span: transition.event_span,
        })
        .collect();
    Ok(StateMachine {
        name: spec.name.clone(),
        source_revision: revision,
        source_snapshot: source_snapshot.clone(),
        states: spec.states.iter().map(|state| state.name.clone()).collect(),
        state_sources,
        initial: initial_declaration.name.clone(),
        initial_state: StateId {
            revision,
            source_snapshot,
            index: initial_index,
        },
        initial_declaration_span: initial_declaration.span,
        transitions,
    })
}

/// One validated state declaration with its snapshot-local identity and source map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateSource {
    id: StateId,
    name: String,
    declaration_span: Option<TargetSpan>,
    name_span: Option<TargetSpan>,
}

impl StateSource {
    /// Snapshot-local state identity.
    pub fn id(&self) -> &StateId {
        &self.id
    }

    /// Declared state identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Exact declaration range in the source snapshot.
    pub fn declaration_span(&self) -> Option<TargetSpan> {
        self.declaration_span
    }

    /// Exact state-name token range in the source snapshot.
    pub fn name_span(&self) -> Option<TargetSpan> {
        self.name_span
    }
}

/// A validated, deterministic machine tied to one immutable source snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateMachine {
    name: String,
    source_revision: SourceRevision,
    source_snapshot: Arc<str>,
    states: Vec<String>,
    state_sources: Vec<StateSource>,
    initial: String,
    initial_state: StateId,
    initial_declaration_span: Option<TargetSpan>,
    transitions: Vec<Transition>,
}

impl StateMachine {
    /// Machine identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Revision assigned by the source owner; IDs from any other revision are stale.
    pub fn source_revision(&self) -> SourceRevision {
        self.source_revision
    }

    /// State names in source declaration order.
    pub fn states(&self) -> &[String] {
        &self.states
    }

    /// State declaration identities and exact source ranges in declaration order.
    pub fn state_sources(&self) -> &[StateSource] {
        &self.state_sources
    }

    /// Resolve a state ID only within the snapshot that created it.
    pub fn state_source(&self, id: &StateId) -> Option<&StateSource> {
        (id.revision == self.source_revision && id.source_snapshot == self.source_snapshot)
            .then(|| self.state_sources.get(id.index))
            .flatten()
    }

    /// The unique validated initial state name.
    pub fn initial(&self) -> &str {
        &self.initial
    }

    /// Snapshot-local identity of the unique initial state.
    pub fn initial_state_id(&self) -> &StateId {
        &self.initial_state
    }

    /// Exact `initial` declaration range, when supplied by the structural view.
    pub fn initial_declaration_span(&self) -> Option<TargetSpan> {
        self.initial_declaration_span
    }

    /// Deterministic transitions in source declaration order.
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }

    /// Resolve a transition ID only within the snapshot that created it.
    pub fn transition(&self, id: &TransitionId) -> Option<&Transition> {
        (id.revision == self.source_revision && id.source_snapshot == self.source_snapshot)
            .then(|| self.transitions.get(id.index))
            .flatten()
    }

    /// Execute events and retain the actual transition chosen for each successful step.
    ///
    /// The trace is an observation of this simulator's deterministic execution, not
    /// a path reconstructed from the rendered graph. Unsupported input leaves the
    /// successful prefix and its failure available for an interactive view.
    pub fn simulate_trace<I, T>(&self, events: I) -> SimulationTrace
    where
        I: IntoIterator<Item = T>,
        T: AsRef<str>,
    {
        let mut current = self.initial_state.clone();
        let mut state_path = vec![current.clone()];
        let mut steps = Vec::new();
        for (event_index, event) in events.into_iter().enumerate() {
            let event = event.as_ref();
            let Some(transition) = self
                .transitions
                .iter()
                .find(|transition| transition.source_state == current && transition.event == event)
            else {
                // Suggestions come from the state where execution actually stopped;
                // sorting makes diagnostics stable without changing trace order.
                let supported = self
                    .transitions
                    .iter()
                    .filter(|transition| transition.source_state == current)
                    .map(|transition| transition.event.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                let state = self
                    .state_source(&current)
                    .expect("simulator state belongs to this snapshot")
                    .name
                    .clone();
                return SimulationTrace {
                    source_revision: self.source_revision,
                    state_path,
                    steps,
                    failure: Some(SimulationError::UnsupportedToken {
                        token: event.to_owned(),
                        state,
                        step: event_index + 1,
                        supported,
                    }),
                };
            };
            let fired = SimulationStep {
                event_index,
                event: event.to_owned(),
                transition: transition.id.clone(),
                source: transition.source_state.clone(),
                target: transition.target_state.clone(),
            };
            current.clone_from(&transition.target_state);
            steps.push(fired);
            state_path.push(current.clone());
        }
        SimulationTrace {
            source_revision: self.source_revision,
            state_path,
            steps,
            failure: None,
        }
    }

    /// Apply event tokens from the initial state, returning the full state path.
    pub fn simulate<I, T>(&self, events: I) -> Result<Vec<String>, SimulationError>
    where
        I: IntoIterator<Item = T>,
        T: AsRef<str>,
    {
        let trace = self.simulate_trace(events);
        if let Some(error) = trace.failure {
            return Err(error);
        }
        Ok(trace
            .state_path
            .iter()
            .map(|id| {
                self.state_source(id)
                    .expect("trace state belongs to this snapshot")
                    .name
                    .clone()
            })
            .collect())
    }

    /// Build a checked event-token edit for this exact source snapshot.
    ///
    /// The resulting edit carries its source revision, exact byte interval, and
    /// expected original token bytes. Replacements are ASCII identifier-shaped and
    /// bounded to 64 bytes; the actual lexer/parser and semantic validator still run
    /// when the edit is applied, which is how reserved words and event conflicts are
    /// rejected.
    pub fn plan_transition_event_rename(
        &self,
        source: &str,
        current_revision: SourceRevision,
        id: &TransitionId,
        replacement: &str,
    ) -> Result<CheckedSourceEdit, SourceEditError> {
        if current_revision != self.source_revision || id.revision != self.source_revision {
            return Err(SourceEditError::StaleRevision);
        }
        if source != self.source_snapshot.as_ref() {
            return Err(SourceEditError::SourceMismatch);
        }
        if source.len() > MAX_SOURCE_BYTES {
            return Err(SourceEditError::SourceTooLarge(source.len()));
        }
        if replacement.len() > MAX_EDIT_IDENTIFIER_BYTES {
            return Err(SourceEditError::ReplacementTooLarge(replacement.len()));
        }
        if !is_identifier(replacement) {
            return Err(SourceEditError::InvalidIdentifier);
        }
        let transition = self.transition(id).ok_or(SourceEditError::StaleRevision)?;
        let span = transition
            .event_span
            .ok_or(SourceEditError::SourceSpanUnavailable)?;
        let expected_original = source
            .get(span.start..span.end)
            .ok_or(SourceEditError::InvalidSourceSpan)?;
        if expected_original != transition.event {
            return Err(SourceEditError::SourceMismatch);
        }
        Ok(CheckedSourceEdit {
            source_revision: current_revision,
            span,
            expected_original: expected_original.to_owned(),
            replacement: replacement.to_owned(),
            transition_index: id.index,
            expected_event: transition.event.clone(),
        })
    }

    /// Apply a planned event rename off to the side and publish it only as a
    /// reparsed, revalidated snapshot with the expected one-event semantic delta.
    pub fn apply_transition_event_rename(
        &self,
        source: &str,
        current_revision: SourceRevision,
        next_revision: SourceRevision,
        edit: &CheckedSourceEdit,
    ) -> Result<EditedSourceSnapshot, SourceEditError> {
        if current_revision != self.source_revision
            || edit.source_revision != self.source_revision
            || next_revision.value() <= current_revision.value()
        {
            return Err(SourceEditError::StaleRevision);
        }
        if source != self.source_snapshot.as_ref() {
            return Err(SourceEditError::SourceMismatch);
        }
        if source.len() > MAX_SOURCE_BYTES {
            return Err(SourceEditError::SourceTooLarge(source.len()));
        }
        let current = source
            .get(edit.span.start..edit.span.end)
            .ok_or(SourceEditError::InvalidSourceSpan)?;
        if current != edit.expected_original {
            return Err(SourceEditError::SourceMismatch);
        }

        // The byte splice preserves every unrelated byte, including line endings
        // and indentation; no source regeneration or formatting pass is involved.
        let mut candidate = String::with_capacity(
            source.len() - edit.expected_original.len() + edit.replacement.len(),
        );
        candidate.push_str(&source[..edit.span.start]);
        candidate.push_str(&edit.replacement);
        candidate.push_str(&source[edit.span.end..]);

        let parsed = parse_source_with_revision(&candidate, next_revision)
            .map_err(|error| SourceEditError::CandidateRejected(error.to_string()))?;
        // validate() reports the full issue set, not a single error: the
        // rejection reason joins every issue so the consumer sees all reasons
        // the candidate failed to revalidate.
        let machine = validate(&parsed).map_err(|errors| {
            SourceEditError::CandidateRejected(
                errors
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })?;
        if !event_rename_is_expected(self, &machine, edit) {
            return Err(SourceEditError::SemanticDeltaMismatch);
        }
        Ok(EditedSourceSnapshot {
            source: candidate,
            machine,
        })
    }
}

/// One exact, revision-checked source edit planned from a graph selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedSourceEdit {
    source_revision: SourceRevision,
    span: TargetSpan,
    expected_original: String,
    replacement: String,
    transition_index: usize,
    expected_event: String,
}

impl CheckedSourceEdit {
    /// Revision from which the token interval was captured.
    pub fn source_revision(&self) -> SourceRevision {
        self.source_revision
    }

    /// Exact UTF-8 byte interval to replace.
    pub fn span(&self) -> TargetSpan {
        self.span
    }

    /// Exact bytes that must still occupy the interval before applying the edit.
    pub fn expected_original(&self) -> &str {
        &self.expected_original
    }

    /// Bounded identifier spelling to splice into the interval.
    pub fn replacement(&self) -> &str {
        &self.replacement
    }
}

/// Candidate source and validated machine produced atomically by a checked edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditedSourceSnapshot {
    source: String,
    machine: StateMachine,
}

impl EditedSourceSnapshot {
    /// Edited UTF-8 source, with bytes outside the selected token preserved.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Reparsed and revalidated machine for the edited source revision.
    pub fn machine(&self) -> &StateMachine {
        &self.machine
    }
}

fn event_rename_is_expected(
    before: &StateMachine,
    after: &StateMachine,
    edit: &CheckedSourceEdit,
) -> bool {
    before.name == after.name
        && before.states == after.states
        && before.initial == after.initial
        && before.transitions.len() == after.transitions.len()
        && before
            .transitions
            .iter()
            .zip(&after.transitions)
            .enumerate()
            .all(|(index, (old, new))| {
                old.source == new.source
                    && old.target == new.target
                    && new.event
                        == if index == edit.transition_index {
                            edit.replacement.as_str()
                        } else {
                            old.event.as_str()
                        }
            })
        && before
            .transitions
            .get(edit.transition_index)
            .is_some_and(|transition| transition.event == edit.expected_event)
}

fn is_identifier(value: &str) -> bool {
    let mut chars = value.bytes();
    matches!(chars.next(), Some(b'A'..=b'Z' | b'a'..=b'z' | b'_'))
        && chars.all(|byte| matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

/// One validated source-state/event/target-state mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    id: TransitionId,
    source: String,
    target: String,
    event: String,
    source_state: StateId,
    target_state: StateId,
    declaration_span: Option<TargetSpan>,
    source_span: Option<TargetSpan>,
    target_span: Option<TargetSpan>,
    event_span: Option<TargetSpan>,
}

impl Transition {
    /// Snapshot-local transition declaration identity.
    pub fn id(&self) -> &TransitionId {
        &self.id
    }

    /// Source-state identity chosen by validation.
    pub fn source_state_id(&self) -> &StateId {
        &self.source_state
    }

    /// Target-state identity chosen by validation.
    pub fn target_state_id(&self) -> &StateId {
        &self.target_state
    }

    /// Source state.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Target state.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// Required input event token.
    pub fn event(&self) -> &str {
        &self.event
    }

    /// Exact full transition declaration range in the source snapshot.
    pub fn declaration_span(&self) -> Option<TargetSpan> {
        self.declaration_span
    }

    /// Exact source-state identifier token range.
    pub fn source_span(&self) -> Option<TargetSpan> {
        self.source_span
    }

    /// Exact target-state identifier token range.
    pub fn target_span(&self) -> Option<TargetSpan> {
        self.target_span
    }

    /// Exact event identifier token range.
    pub fn event_span(&self) -> Option<TargetSpan> {
        self.event_span
    }
}

/// One successful, real simulator step with snapshot-bound graph identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimulationStep {
    event_index: usize,
    event: String,
    transition: TransitionId,
    source: StateId,
    target: StateId,
}

impl SimulationStep {
    /// Zero-based index of the input token that caused this transition.
    pub fn event_index(&self) -> usize {
        self.event_index
    }

    /// Input token consumed by this actual step.
    pub fn event(&self) -> &str {
        &self.event
    }

    /// Exact source declaration identity that fired.
    pub fn transition_id(&self) -> &TransitionId {
        &self.transition
    }

    /// State before the transition fired.
    pub fn source_state_id(&self) -> &StateId {
        &self.source
    }

    /// State after the transition fired.
    pub fn target_state_id(&self) -> &StateId {
        &self.target
    }
}

/// Successful execution prefix, state path, and optional unsupported-token failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimulationTrace {
    source_revision: SourceRevision,
    state_path: Vec<StateId>,
    steps: Vec<SimulationStep>,
    failure: Option<SimulationError>,
}

impl SimulationTrace {
    /// Source revision that owns every identity in this trace.
    pub fn source_revision(&self) -> SourceRevision {
        self.source_revision
    }

    /// State IDs visited, including the initial state and each successful target.
    pub fn state_path(&self) -> &[StateId] {
        &self.state_path
    }

    /// Real successful transitions in execution order.
    pub fn steps(&self) -> &[SimulationStep] {
        &self.steps
    }

    /// Failure after the successful prefix, if an event had no outgoing edge.
    pub fn failure(&self) -> Option<&SimulationError> {
        self.failure.as_ref()
    }
}

/// A simulation token that has no transition from the current state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimulationError {
    UnsupportedToken {
        token: String,
        state: String,
        step: usize,
        supported: Vec<String>,
    },
}

impl fmt::Display for SimulationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedToken {
                token,
                state,
                step,
                supported,
            } => write!(
                formatter,
                "unsupported token {token:?} from state {state:?} at step {step}; supported: [{}]",
                supported.join(", ")
            ),
        }
    }
}

impl std::error::Error for SimulationError {}

/// Why a snapshot-bound source edit was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceEditError {
    /// The caller revision or declaration ID does not belong to this machine snapshot.
    StaleRevision,
    /// The current source bytes or selected token no longer match the analyzed snapshot.
    SourceMismatch,
    /// The source exceeds the edit contract's byte limit; carries its length.
    SourceTooLarge(usize),
    /// The replacement exceeds the identifier byte limit; carries its length.
    ReplacementTooLarge(usize),
    /// The replacement is not a nonempty ASCII identifier-shaped token.
    InvalidIdentifier,
    /// The candidate failed the bundled lexer/parser or semantic validator.
    CandidateRejected(String),
    /// The candidate changed semantics beyond the selected event rename.
    SemanticDeltaMismatch,
    /// Structural extraction did not provide the selected event token span.
    SourceSpanUnavailable,
    /// The captured span is not a valid UTF-8 byte range in the exact source.
    InvalidSourceSpan,
}

impl fmt::Display for SourceEditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StaleRevision => write!(formatter, "source edit belongs to a stale revision"),
            Self::SourceMismatch => write!(formatter, "source bytes do not match the analyzed snapshot"),
            Self::SourceTooLarge(actual) => write!(
                formatter,
                "source is {actual} bytes; edits are limited to {MAX_SOURCE_BYTES} bytes"
            ),
            Self::ReplacementTooLarge(actual) => write!(
                formatter,
                "replacement is {actual} bytes; identifiers are limited to {MAX_EDIT_IDENTIFIER_BYTES} bytes"
            ),
            Self::InvalidIdentifier => write!(formatter, "replacement is not an ASCII identifier"),
            Self::CandidateRejected(message) => write!(formatter, "edited source was rejected: {message}"),
            Self::SemanticDeltaMismatch => write!(formatter, "edited source changed semantics beyond the event rename"),
            Self::SourceSpanUnavailable => write!(formatter, "event identifier source span is unavailable"),
            Self::InvalidSourceSpan => write!(formatter, "event identifier source span is invalid"),
        }
    }
}

impl std::error::Error for SourceEditError {}

/// Render a stable Graphviz DOT description in source declaration order.
pub fn render_dot(machine: &StateMachine) -> String {
    use fmt::Write as _;

    let start_id = unique_start_id(machine);
    let mut output = String::new();
    writeln!(output, "digraph {} {{", dot_quote(&machine.name)).expect("String write");
    writeln!(output, "  rankdir=LR;").expect("String write");
    writeln!(output, "  {} [shape=point];", dot_quote(&start_id)).expect("String write");
    writeln!(
        output,
        "  {} -> {};",
        dot_quote(&start_id),
        dot_quote(&machine.initial)
    )
    .expect("String write");
    for state in &machine.states {
        writeln!(output, "  {} [shape=circle];", dot_quote(state)).expect("String write");
    }
    for transition in &machine.transitions {
        writeln!(
            output,
            "  {} -> {} [label={}];",
            dot_quote(&transition.source),
            dot_quote(&transition.target),
            dot_quote(&transition.event)
        )
        .expect("String write");
    }
    output.push_str("}\n");
    output
}

/// Render a stable Mermaid state diagram in source declaration order.
pub fn render_mermaid(machine: &StateMachine) -> String {
    use fmt::Write as _;

    let mut output = String::from("stateDiagram-v2\n");
    // Unlike DOT, these names are emitted bare, which is safe only because the
    // lexer restricts IDENTIFIER to `[A-Za-z_][A-Za-z0-9_]*`. Widening that
    // character class would require revisiting this renderer; the alias form is
    // what lets a quoted display name coexist with an unquoted edge endpoint.
    for state in &machine.states {
        writeln!(output, "    state \"{state}\" as {state}").expect("String write");
    }
    writeln!(output, "    [*] --> {}", machine.initial).expect("String write");
    for transition in &machine.transitions {
        writeln!(
            output,
            "    {} --> {} : {}",
            transition.source, transition.target, transition.event
        )
        .expect("String write");
    }
    output
}

fn unique_start_id(machine: &StateMachine) -> String {
    // DOT identifies nodes by their spelling, so if an author declared a state
    // named exactly like this synthetic id the start point and that state would
    // silently merge into one node. Widening the suffix keeps them distinct
    // without reserving any name the author might want.
    let mut candidate = "__pyglot_start".to_owned();
    while machine.states.iter().any(|state| state == &candidate) {
        candidate.push('_');
    }
    candidate
}

fn dot_quote(value: &str) -> String {
    // Current ASCII IDENTIFIER syntax excludes quotes, backslashes, and line
    // breaks. Escaping at this DOT output boundary keeps serialization safe if
    // the source language later admits those characters.
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    format!("\"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(path: &str) -> MachineSpec {
        let source = std::fs::read_to_string(path).expect("fixture source");
        parse_source(&source).expect("fixture parses")
    }

    /// Repetition around an annotated role means the source never singled out
    /// one value for that role. The DSL defines no selection among repeated
    /// occurrences, so reading one of them would invent a distinction the
    /// author never made; the document is refused instead.
    #[test]
    fn required_role_bound_inside_repetition_is_reported_as_repeating() {
        // The shipped `.sm` fixtures cannot reach this contract: the state
        // machine grammar declares no authored role at all, and the checked
        // positional roles the reader installs resolve to at most one child,
        // so `required_field_text` can only see Present, Absent or Unavailable.
        // An authored grammar whose repeated atom carries the role is the only shape this crate
        // can construct to reach the outcome. Whether other inputs reach it is core behaviour in
        // the pinned dependency and is not claimed here.
        let grammar = concat!(
            "axiom Bag;\n",
            "terminal LBRACE;\n",
            "terminal RBRACE;\n",
            "Bag = LBRACE @name Item* RBRACE;\n",
            "Item = \"a\" | \"b\";\n",
        );
        let parser = pyglot::parser::ParserPlan::build_with_roles(grammar)
            .expect("grammar with a role inside repetition compiles");
        let mut lexical = pyglot::lexer::LexicalSpec::builder();
        lexical.emit_literal("{", "LBRACE");
        lexical.emit_literal("}", "RBRACE");
        lexical.emit_literal("a", "a");
        lexical.emit_literal("b", "b");
        lexical.skip_regex(r"\s+");
        let scanner = pyglot::lexer::GlobalScannerPlan::build_default(&lexical.build())
            .expect("scanner for the authored grammar compiles");
        // The structural constructor reads the authored projection out of the very plan
        // it is handed, so this schema is the one `build_with_roles` prepared from this
        // grammar snapshot — the retired pairing call delegated here unchanged. The
        // discrimination this test needs survives: with no projection embedded the same
        // field read is `Unavailable`, not `Many`, so a silently role-less plan could
        // not pass for a repeating one.
        let structural = pyglot::structural::StructuralPlan::new(&parser);
        let document =
            pyglot::structural::StructuralDocument::parse(&structural, &scanner, "{ a b }")
                .expect("source repeating the annotated role parses");

        // The structure variant is shared with the absent and unavailable outcomes, so the wording
        // is the only discriminator available to this crate: there is no stable diagnostic code to
        // assert on. The coupling to prose is deliberate and scoped to this test.
        let error = required_field_text(&document.root_node(), "name")
            .expect_err("a repeating role has no single text value");
        let SourceDiagnostic::Structure(message) = &error else {
            panic!("expected a structure diagnostic, observed {error:?}");
        };
        assert!(
            message.contains("repeats"),
            "unexpected diagnostic: {message}"
        );
    }

    #[test]
    fn structural_queries_extract_roles_without_resolving_names() {
        let machine = spec(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures/valid/turnstile.sm"
        ));
        assert_eq!(machine.name(), "turnstile");
        assert_eq!(
            machine
                .states()
                .iter()
                .map(StateDeclaration::name)
                .collect::<Vec<_>>(),
            ["locked", "unlocked"]
        );
        assert_eq!(machine.initials()[0].name(), "locked");
        assert_eq!(
            machine
                .transitions()
                .iter()
                .map(|transition| (transition.source(), transition.event(), transition.target()))
                .collect::<Vec<_>>(),
            [
                ("locked", "coin", "unlocked"),
                ("unlocked", "push", "locked")
            ]
        );
        assert!(machine.transitions()[0].span().is_some());
    }

    #[test]
    fn semantic_validation_and_simulation_are_separate_from_parsing() {
        let parsed = spec(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures/valid/turnstile.sm"
        ));
        let validated = validate(&parsed).expect("references and determinism are valid");
        assert_eq!(
            validated.simulate(["coin", "push"]).unwrap(),
            ["locked", "unlocked", "locked"]
        );
        assert!(matches!(
            validated.simulate(["push"]),
            Err(SimulationError::UnsupportedToken { token, state, step, supported })
                if token == "push" && state == "locked" && step == 1 && supported == ["coin"]
        ));
    }

    #[test]
    fn semantic_validation_rejects_duplicate_and_unknown_references() {
        let duplicate = spec(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures/invalid/duplicate-state.sm"
        ));
        assert!(validate(&duplicate)
            .unwrap_err()
            .iter()
            .any(|issue| matches!(
                issue,
                ValidationIssue::DuplicateState { name, .. } if name == "idle"
            )));

        let unknown = spec(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures/invalid/unknown-target.sm"
        ));
        assert!(validate(&unknown).unwrap_err().iter().any(|issue| matches!(
            issue,
            ValidationIssue::UnknownTransitionTarget { name, .. } if name == "missing"
        )));
    }

    #[test]
    fn lexical_unknown_token_keeps_its_source_span() {
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures/invalid/unsupported-token.sm"
        ))
        .expect("fixture source");
        assert!(matches!(
            parse_source(&source),
            Err(SourceDiagnostic::UnsupportedToken { token, span: Some(span) })
                if token == "@" && &source[span.start..span.end] == "@"
        ));
    }

    #[test]
    fn event_rename_rejects_source_event_conflicts_after_revalidation() {
        let source = "machine conflict { state locked; state unlocked; initial locked; transition locked -> unlocked on coin; transition locked -> locked on key; }";
        let revision = SourceRevision::new(88);
        let machine = validate(&parse_source_with_revision(source, revision).unwrap()).unwrap();
        let id = machine.transitions()[0].id();
        let edit = machine
            .plan_transition_event_rename(source, revision, id, "key")
            .expect("identifier-shaped replacement is planned against exact event bytes");

        assert!(matches!(
            machine.apply_transition_event_rename(
                source,
                revision,
                SourceRevision::new(89),
                &edit
            ),
            Err(SourceEditError::CandidateRejected(message))
                if message.contains("targets both")
        ));
    }

    #[test]
    fn graph_serializers_are_deterministic_and_escape_dot_strings() {
        let machine = validate(&spec(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures/valid/turnstile.sm"
        )))
        .unwrap();
        assert_eq!(
            render_dot(&machine),
            include_str!("../fixtures/golden/turnstile.dot")
        );
        assert_eq!(
            render_mermaid(&machine),
            include_str!("../fixtures/golden/turnstile.mmd")
        );
        let machine_again = validate(&spec(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures/valid/turnstile.sm"
        )))
        .unwrap();
        assert_eq!(render_dot(&machine), render_dot(&machine_again));
        assert_eq!(render_mermaid(&machine), render_mermaid(&machine_again));
        assert_eq!(dot_quote("a\"b"), "\"a\\\"b\"");
    }

    #[test]
    fn synthetic_dot_start_id_cannot_collide_with_a_state() {
        let spec =
            parse_source("machine collision { state __pyglot_start; initial __pyglot_start; }")
                .expect("machine parses");
        let machine = validate(&spec).expect("state reference resolves");
        let dot = render_dot(&machine);
        assert!(dot.contains("\"__pyglot_start_\" [shape=point]"));
        assert!(dot.contains("\"__pyglot_start\" [shape=circle]"));
        let mermaid = render_mermaid(&machine);
        assert!(mermaid.contains("    state \"__pyglot_start\" as __pyglot_start\n"));
        assert!(mermaid.contains("    [*] --> __pyglot_start\n"));
    }

    #[test]
    fn simulation_trace_references_fired_declarations_in_its_snapshot() {
        let revision = SourceRevision::new(23);
        let parsed = parse_source_with_revision(
            "machine turnstile { state locked; state unlocked; initial locked; transition locked -> unlocked on coin; transition unlocked -> locked on push; }",
            revision,
        )
        .expect("machine parses");
        let machine = validate(&parsed).expect("machine validates");
        let trace = machine.simulate_trace(["coin", "unsupported"]);

        assert_eq!(trace.source_revision(), revision);
        assert_eq!(trace.steps().len(), 1);
        assert_eq!(trace.steps()[0].event_index(), 0);
        assert_eq!(trace.steps()[0].event(), "coin");
        assert_eq!(
            trace.steps()[0].transition_id(),
            machine.transitions()[0].id()
        );
        assert_eq!(
            trace.steps()[0].source_state_id(),
            machine.initial_state_id()
        );
        assert_eq!(
            trace.state_path(),
            &[
                machine.initial_state_id().clone(),
                machine.transitions()[0].target_state_id().clone()
            ]
        );
        assert!(matches!(
            trace.failure(),
            Some(SimulationError::UnsupportedToken { step: 2, state, .. }) if state == "unlocked"
        ));

        let other_revision = SourceRevision::new(24);
        let other = validate(
            &parse_source_with_revision(
                "machine turnstile { state locked; state unlocked; initial locked; transition locked -> unlocked on coin; transition unlocked -> locked on push; }",
                other_revision,
            )
            .unwrap(),
        )
        .unwrap();
        assert!(other.state_source(machine.initial_state_id()).is_none());
        assert!(other.transition(machine.transitions()[0].id()).is_none());
        assert_ne!(machine.initial_state_id(), other.initial_state_id());

        let same_revision_different_source = validate(
            &parse_source_with_revision(
                "machine turnstile { state locked; state unlocked; initial locked; transition locked -> unlocked on coin; transition unlocked -> locked on push; } // different snapshot",
                revision,
            )
            .unwrap(),
        )
        .unwrap();
        assert!(same_revision_different_source
            .state_source(machine.initial_state_id())
            .is_none());
        assert!(same_revision_different_source
            .transition(machine.transitions()[0].id())
            .is_none());
    }

    #[test]
    fn event_edit_reparses_preserves_unicode_crlf_bytes_and_semantics() {
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures/valid/turnstile-edit-crlf.sm"
        ))
        .expect("CRLF fixture source");
        assert!(source.contains("Präzise Quelle 🌿"));
        assert!(source.contains("\r\n"));
        assert!(!source.replace("\r\n", "").contains('\n'));

        let revision = SourceRevision::new(41);
        let parsed = parse_source_with_revision(&source, revision).expect("fixture parses");
        let state_span = parsed.states()[0].span().expect("state declaration span");
        let initial_span = parsed.initials()[0]
            .span()
            .expect("initial declaration span");
        let transition_span = parsed.transitions()[0]
            .span()
            .expect("transition declaration span");
        assert_eq!(&source[state_span.start..state_span.end], "state locked;");
        assert_eq!(
            &source[initial_span.start..initial_span.end],
            "initial locked;"
        );
        assert_eq!(
            &source[transition_span.start..transition_span.end],
            "transition locked -> unlocked on coin;"
        );
        let event_span = parsed.transitions()[0]
            .event_span()
            .expect("event token span");
        assert_eq!(&source[event_span.start..event_span.end], "coin");
        let original = validate(&parsed).expect("fixture validates");
        let transition_id = original.transitions()[0].id();
        let event_span = original.transitions()[0]
            .event_span()
            .expect("event has an exact identifier span");
        let edit = original
            .plan_transition_event_rename(&source, revision, transition_id, "accept")
            .expect("current graph selection plans its exact event token");
        assert_eq!(edit.source_revision(), revision);
        assert_eq!(edit.span(), event_span);
        assert_eq!(edit.expected_original(), "coin");
        assert_eq!(edit.replacement(), "accept");

        let edited_snapshot = original
            .apply_transition_event_rename(&source, revision, SourceRevision::new(42), &edit)
            .expect("candidate reparses and has only the expected event delta");
        let edited = edited_snapshot.source();
        assert_eq!(&edited[..event_span.start], &source[..event_span.start]);
        assert_eq!(
            &edited[event_span.start + "accept".len()..],
            &source[event_span.end..]
        );
        let changed = edited_snapshot.machine();
        assert_eq!(changed.transitions()[0].event(), "accept");
        assert_eq!(
            original.simulate(["coin", "push"]).unwrap(),
            changed.simulate(["accept", "push"]).unwrap()
        );
        assert!(edited.contains("Präzise Quelle 🌿"));
        assert!(edited.contains("\r\n"));

        assert_eq!(
            original.apply_transition_event_rename(
                &source,
                SourceRevision::new(42),
                SourceRevision::new(43),
                &edit,
            ),
            Err(SourceEditError::StaleRevision)
        );
        let reserved = original
            .plan_transition_event_rename(&source, revision, transition_id, "state")
            .expect("reserved words are lexed and rejected by the parser, not text heuristics");
        assert!(matches!(
            original.apply_transition_event_rename(
                &source,
                revision,
                SourceRevision::new(42),
                &reserved
            ),
            Err(SourceEditError::CandidateRejected(_))
        ));
        assert_eq!(
            original.plan_transition_event_rename(
                &source.replace("coin", "other"),
                revision,
                transition_id,
                "accept"
            ),
            Err(SourceEditError::SourceMismatch)
        );
    }
}
