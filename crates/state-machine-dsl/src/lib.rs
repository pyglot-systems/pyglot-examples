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

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

use pyglot::lex::GlobalScannerPlan;
use pyglot::lexer_source;
use pyglot::parser::{ParseFailureKind, ParserPlan};
use pyglot::pilot::token::TargetSpan;
use pyglot::structural::{
    query, FieldOutcome, QueryMatch, StructuralDocument, StructuralError, StructuralNodeView,
    StructuralPlan, StructuralRole,
};

const GRAMMAR: &str = include_str!("../grammars/state-machine.pyglot");
const LEXER: &str = include_str!("../grammars/state-machine.lex");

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
    states: Vec<StateDeclaration>,
    initials: Vec<InitialDeclaration>,
    transitions: Vec<TransitionDeclaration>,
}

impl MachineSpec {
    /// Name written after the `machine` keyword.
    pub fn name(&self) -> &str {
        &self.name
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
}

/// One syntactic initial-state declaration and its source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitialDeclaration {
    name: String,
    span: Option<TargetSpan>,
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
}

/// One syntactic transition declaration and its source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransitionDeclaration {
    source: String,
    target: String,
    event: String,
    span: Option<TargetSpan>,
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
}

/// Parse and structurally extract one state-machine source file.
///
/// The query results find declaration components; checked caller-declared
/// structural roles then name each declaration's identifier positions. This
/// phase intentionally does not decide whether a referenced state exists.
pub fn parse_source(source: &str) -> Result<MachineSpec, SourceDiagnostic> {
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
        machine.states.push(StateDeclaration {
            name: required_field_text(&declaration, "name")?,
            span: declaration.span(),
        });
    }

    let initial_query = structural
        .compile_query("(component:InitialDecl) @initial")
        .map_err(|error| SourceDiagnostic::Setup(format!("initial query: {error}")))?;
    for matched in query(document.tree(), &initial_query)
        .map_err(|error| SourceDiagnostic::Setup(format!("initial query execution: {error}")))?
    {
        let declaration = captured_view(&document, &matched, "initial")?;
        machine.initials.push(InitialDeclaration {
            name: required_field_text(&declaration, "name")?,
            span: declaration.span(),
        });
    }

    let transition_query = structural
        .compile_query("(component:TransitionDecl) @transition")
        .map_err(|error| SourceDiagnostic::Setup(format!("transition query: {error}")))?;
    for matched in query(document.tree(), &transition_query)
        .map_err(|error| SourceDiagnostic::Setup(format!("transition query execution: {error}")))?
    {
        let declaration = captured_view(&document, &matched, "transition")?;
        machine.transitions.push(TransitionDeclaration {
            source: required_field_text(&declaration, "source")?,
            target: required_field_text(&declaration, "target")?,
            event: required_field_text(&declaration, "event")?,
            span: declaration.span(),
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
    match node.field(field) {
        FieldOutcome::Present(value) => value.text().map(str::to_owned).ok_or_else(|| {
            SourceDiagnostic::Structure(format!(
                "role {field:?} on {:?} has no checked source text",
                node.kind()
            ))
        }),
        // The advanced core reports a role bound inside repetition as Many rather
        // than as a single view. This reader needs one text value per required role
        // and the DSL defines no selection among repeated children, so the rejected
        // alternative of taking the first child would fabricate a value the source
        // never singled out; a repeating field is reported instead.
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
    let mut state_names = HashSet::with_capacity(spec.states.len());
    for state in &spec.states {
        if !state_names.insert(state.name.as_str()) {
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
            // establishes multiplicity, so its span is the earliest valid blame
            // site. Validation rejects this specification before constructing an
            // executable StateMachine; it does not execute any initial state.
            span: many.get(1).and_then(|initial| initial.span),
        }),
    }
    for initial in &spec.initials {
        if !state_names.contains(initial.name.as_str()) {
            issues.push(ValidationIssue::UnknownInitialState {
                name: initial.name.clone(),
                span: initial.span,
            });
        }
    }

    // This index is for membership checks only. Diagnostics and output are
    // emitted by source-ordered vectors, never by hash-map iteration.
    let mut transition_targets = HashMap::<(String, String), String>::new();
    for transition in &spec.transitions {
        if !state_names.contains(transition.source.as_str()) {
            issues.push(ValidationIssue::UnknownTransitionSource {
                name: transition.source.clone(),
                event: transition.event.clone(),
                span: transition.span,
            });
        }
        if !state_names.contains(transition.target.as_str()) {
            issues.push(ValidationIssue::UnknownTransitionTarget {
                name: transition.target.clone(),
                event: transition.event.clone(),
                span: transition.span,
            });
        }

        let key = (transition.source.clone(), transition.event.clone());
        // A repeated key is only benign when it repeats the whole mapping. Two
        // targets for one `(source, event)` is nondeterminism, which needs a
        // different repair than deleting a redundant line, so the two cases are
        // reported as distinct issues instead of one "duplicate transition".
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

    let initial = spec
        .initials
        .first()
        .expect("a validated machine has exactly one initial declaration")
        .name
        .clone();
    let transitions = spec
        .transitions
        .iter()
        .map(|transition| Transition {
            source: transition.source.clone(),
            target: transition.target.clone(),
            event: transition.event.clone(),
        })
        .collect();
    Ok(StateMachine {
        name: spec.name.clone(),
        states: spec.states.iter().map(|state| state.name.clone()).collect(),
        initial,
        transitions,
    })
}

/// A validated, deterministic state machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateMachine {
    name: String,
    states: Vec<String>,
    initial: String,
    transitions: Vec<Transition>,
}

impl StateMachine {
    /// Machine identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// State names in source declaration order.
    pub fn states(&self) -> &[String] {
        &self.states
    }

    /// The unique validated initial state.
    pub fn initial(&self) -> &str {
        &self.initial
    }

    /// Deterministic transitions in source declaration order.
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }

    /// Apply event tokens from the initial state, returning the full state path.
    ///
    /// A token without an outgoing transition is rejected at its step rather
    /// than ignored or guessed; the error lists the tokens supported there.
    pub fn simulate<I, T>(&self, events: I) -> Result<Vec<String>, SimulationError>
    where
        I: IntoIterator<Item = T>,
        T: AsRef<str>,
    {
        let mut current = self.initial.clone();
        let mut path = vec![current.clone()];
        for (index, event) in events.into_iter().enumerate() {
            let event = event.as_ref();
            let Some(transition) = self
                .transitions
                .iter()
                .find(|transition| transition.source == current && transition.event == event)
            else {
                // Suggestions are the vocabulary of the state the machine is
                // actually stuck in, not of the whole machine: the failure is
                // positional. Sorting keeps the list stable when declarations are
                // reordered, which declaration-order reporting cannot do alone.
                let supported = self
                    .transitions
                    .iter()
                    .filter(|transition| transition.source == current)
                    .map(|transition| transition.event.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                return Err(SimulationError::UnsupportedToken {
                    token: event.to_owned(),
                    state: current,
                    step: index + 1,
                    supported,
                });
            };
            current.clone_from(&transition.target);
            path.push(current.clone());
        }
        Ok(path)
    }
}

/// One validated source-state/event/target-state mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    source: String,
    target: String,
    event: String,
}

impl Transition {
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
        let mut lexical = pyglot::lex::LexicalSpec::builder();
        lexical.emit_literal("{", "LBRACE");
        lexical.emit_literal("}", "RBRACE");
        lexical.emit_literal("a", "a");
        lexical.emit_literal("b", "b");
        lexical.skip_regex(r"\s+");
        let scanner = pyglot::lex::GlobalScannerPlan::build_default(&lexical.build())
            .expect("scanner for the authored grammar compiles");
        let structural = pyglot::structural::StructuralPlan::with_authored_roles(&parser);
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
}
