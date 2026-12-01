use eframe::egui;
use pyglot::lex::{GlobalScanner, GlobalScannerPlan};
use pyglot::lexer_source;
use pyglot::parser::{
    InspectedLookahead, ParseFailure, ParserInspection, ParserPlan, SourceParseEvent,
    SourceParseObserver,
};
use pyglot::pilot::token::TargetSpan;
use pyglot::pilot::types::{NoTokenCause, TokenSource};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

const GRAMMAR: &str = "axiom Document\nterminal LEFT\nterminal RIGHT\n\nDocument = Group*\nGroup = LEFT Document RIGHT\n";
const LEXER: &str =
    "LEFT = \"(\" -> LEFT\nRIGHT = \")\" -> RIGHT\nWHITESPACE = [\" \" \\t \\r \\n]+ -> skip\n";
const INPUT: &str = "(()())";
const MAX_INPUT_BYTES: usize = 64 * 1024;
const MAX_DEFINITION_BYTES: usize = 64 * 1024;
const MAX_VISIBLE_TOKENS: usize = 10_000;
const MAX_VISIBLE_EVENTS: usize = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Token {
        terminal: String,
        span: Option<TargetSpan>,
    },
    Reduction {
        component: String,
        arity: usize,
    },
    Accepted,
}

#[derive(Default)]
struct EventLog {
    events: Vec<Event>,
    truncated: bool,
}

impl SourceParseObserver for EventLog {
    fn on_event(&mut self, event: SourceParseEvent<'_>) {
        let event = match event {
            SourceParseEvent::TerminalRead { terminal, span } => Event::Token {
                terminal: terminal.to_owned(),
                span,
            },
            SourceParseEvent::ComponentReduced { component, arity } => Event::Reduction {
                component: component.to_owned(),
                arity,
            },
            SourceParseEvent::Accepted => Event::Accepted,
            SourceParseEvent::Failed { .. } => return,
        };
        if self.events.len() < MAX_VISIBLE_EVENTS {
            self.events.push(event);
        } else {
            self.truncated = true;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Token {
    terminal: String,
    span: TargetSpan,
    lexeme: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Diagnostic {
    Grammar(String),
    Limit(String),
    Lexical(TargetSpan),
    Parse(ParseFailure),
}

#[derive(Default)]
struct Analysis {
    inspection: Option<ParserInspection>,
    tokens: Vec<Token>,
    events: Vec<Event>,
    events_truncated: bool,
    diagnostic: Option<Diagnostic>,
    tree: Option<DerivTree>,
}

/// Rebuilds the authored scanner/parser plans and observes one complete input.
/// The event log contains only identities and spans actually provided by Pyglot.
fn analyze(grammar: &str, lexer: &str, input: &str) -> Analysis {
    if grammar.len() > MAX_DEFINITION_BYTES || lexer.len() > MAX_DEFINITION_BYTES {
        return Analysis {
            diagnostic: Some(Diagnostic::Limit(format!(
                "grammar and lexical definitions are limited to {MAX_DEFINITION_BYTES} bytes each"
            ))),
            ..Analysis::default()
        };
    }
    if input.len() > MAX_INPUT_BYTES {
        return Analysis {
            diagnostic: Some(Diagnostic::Limit(format!(
                "input exceeds the workbench limit of {MAX_INPUT_BYTES} bytes"
            ))),
            ..Analysis::default()
        };
    }
    let parser = match ParserPlan::build(grammar) {
        Ok(parser) => parser,
        Err(error) => {
            return Analysis {
                diagnostic: Some(Diagnostic::Grammar(format!("{error:?}"))),
                ..Analysis::default()
            }
        }
    };
    let inspection = parser.inspect();
    let spec = match lexer_source::parse(lexer) {
        Ok(spec) => spec,
        Err(error) => {
            return Analysis {
                diagnostic: Some(Diagnostic::Grammar(format!("lexer: {error:?}"))),
                ..Analysis::default()
            }
        }
    };
    let scanner_plan = match GlobalScannerPlan::build_default(&spec) {
        Ok(plan) => plan,
        Err(error) => {
            return Analysis {
                diagnostic: Some(Diagnostic::Grammar(format!("scanner: {error:?}"))),
                ..Analysis::default()
            }
        }
    };
    let mut scanner = GlobalScanner::new(input, &scanner_plan);
    let mut tokens = Vec::new();
    loop {
        if let Some(terminal) = scanner.peek() {
            let Some(span) = scanner.token_span() else {
                return Analysis {
                    diagnostic: Some(Diagnostic::Grammar("scanner omitted a token span".into())),
                    ..Analysis::default()
                };
            };
            let Some(lexeme) = scanner.current_lexeme() else {
                return Analysis {
                    diagnostic: Some(Diagnostic::Grammar("scanner omitted a token lexeme".into())),
                    ..Analysis::default()
                };
            };
            if tokens.len() == MAX_VISIBLE_TOKENS {
                return Analysis {
                    tokens,
                    diagnostic: Some(Diagnostic::Limit(format!(
                        "token display exceeds {MAX_VISIBLE_TOKENS} tokens"
                    ))),
                    ..Analysis::default()
                };
            }
            tokens.push(Token {
                terminal: terminal.name().to_owned(),
                span,
                lexeme: lexeme.to_owned(),
            });
            scanner.bump();
            continue;
        }
        match scanner.no_token_cause() {
            NoTokenCause::EndOfInput => break,
            NoTokenCause::LexicalFailure { span: Some(span) } => {
                return Analysis {
                    inspection: Some(inspection),
                    tokens,
                    diagnostic: Some(Diagnostic::Lexical(span)),
                    ..Analysis::default()
                };
            }
            NoTokenCause::LexicalFailure { span: None } => {
                return Analysis {
                    tokens,
                    diagnostic: Some(Diagnostic::Grammar("scanner failed without a span".into())),
                    ..Analysis::default()
                };
            }
        }
    }
    let mut log = EventLog::default();
    let result = parser.parse_observed(&mut GlobalScanner::new(input, &scanner_plan), &mut log);
    let tree = build_derivation_tree(&log.events, &tokens, log.truncated);
    Analysis {
        inspection: Some(inspection),
        tokens,
        events: log.events,
        events_truncated: log.truncated,
        diagnostic: result.err().map(Diagnostic::Parse),
        tree,
    }
}

/// One node of the component-level tree reconstructed from observed postorder events.
/// `name` is an authored component (internal node) or terminal (leaf) name.
/// `span` is the observer-provided span for leaves and the derived union of child
/// spans for internal nodes; it is `None` whenever the parser did not report the
/// information, and it is never fabricated. This node is not an authored EBNF
/// occurrence: component-collapsed events cannot identify alternatives, groupings,
/// or repetition/optional operators.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DerivNode {
    name: String,
    kind: DerivNodeKind,
    /// Child arity reported by the observer event; 0 for terminal leaves.
    arity: usize,
    /// Child node indices, left to right.
    children: Vec<usize>,
    /// Exact token span or the union of descendant token spans, never an EBNF occurrence range.
    span: Option<TargetSpan>,
    /// Whether all descendant terminal reads supplied real source spans.
    span_complete: bool,
    /// Token index associated with this observed leaf, when it matches the scanner output.
    token_index: Option<usize>,
    /// Observer event index that produced this node, for synchronized selection.
    event_index: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DerivNodeKind {
    Terminal,
    Component,
}

/// Tree reconstructed from the observed postorder event sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DerivTree {
    nodes: Vec<DerivNode>,
    /// Completed forest roots; valid accepted parses normally have one.
    roots: Vec<usize>,
    /// True only when the parser accepted, the observer was not truncated, and
    /// the arities yielded exactly one root.
    complete: bool,
    accepted: bool,
    truncated: bool,
    arity_error: Option<(usize, usize, usize)>,
    /// Observer event index -> node index, for synchronized selection.
    event_to_node: Vec<Option<usize>>,
}

/// Reconstructs the component-level forest from postorder events. A reduction
/// consumes exactly its observed arity; an impossible arity stops reconstruction
/// rather than silently fabricating missing children. Token-to-scanner links are
/// created only when terminal identity and provided span match.
fn build_derivation_tree(events: &[Event], tokens: &[Token], truncated: bool) -> Option<DerivTree> {
    let accepted = matches!(events.last(), Some(Event::Accepted));
    let mut tree = DerivTree {
        nodes: Vec::new(),
        roots: Vec::new(),
        complete: false,
        accepted,
        truncated,
        arity_error: None,
        event_to_node: vec![None; events.len()],
    };
    let mut stack: Vec<usize> = Vec::new();
    let mut token_cursor = 0;
    for (index, event) in events.iter().enumerate() {
        match event {
            Event::Token { terminal, span } => {
                let token_index = tokens
                    .iter()
                    .enumerate()
                    .skip(token_cursor)
                    .find(|(_, token)| token.terminal == *terminal && Some(token.span) == *span)
                    .map(|(index, _)| index);
                if let Some(index) = token_index {
                    token_cursor = index + 1;
                }
                let node = tree.nodes.len();
                tree.event_to_node[index] = Some(node);
                stack.push(node);
                tree.nodes.push(DerivNode {
                    name: terminal.clone(),
                    kind: DerivNodeKind::Terminal,
                    arity: 0,
                    children: Vec::new(),
                    span: *span,
                    span_complete: span.is_some(),
                    token_index,
                    event_index: Some(index),
                });
            }
            Event::Reduction { component, arity } => {
                if *arity > stack.len() {
                    tree.arity_error = Some((index, *arity, stack.len()));
                    break;
                }
                let split = stack.len() - arity;
                let children = stack.split_off(split);
                let span_complete = children
                    .iter()
                    .all(|child| tree.nodes[*child].span_complete);
                let spans: Vec<TargetSpan> = children
                    .iter()
                    .filter_map(|child| tree.nodes[*child].span)
                    .collect();
                let span = (span_complete && !spans.is_empty()).then(|| TargetSpan {
                    start: spans.iter().map(|span| span.start).min().unwrap_or(0),
                    end: spans.iter().map(|span| span.end).max().unwrap_or(0),
                });
                let node = tree.nodes.len();
                tree.event_to_node[index] = Some(node);
                stack.push(node);
                tree.nodes.push(DerivNode {
                    name: component.clone(),
                    kind: DerivNodeKind::Component,
                    arity: *arity,
                    children,
                    span,
                    span_complete,
                    token_index: None,
                    event_index: Some(index),
                });
            }
            Event::Accepted => {}
        }
    }
    tree.roots = stack;
    tree.complete = accepted && !truncated && tree.arity_error.is_none() && tree.roots.len() == 1;
    if tree.complete {
        if let Some(accepted_index) = events
            .iter()
            .position(|event| matches!(event, Event::Accepted))
        {
            tree.event_to_node[accepted_index] = tree.roots.first().copied();
        }
    }
    (!tree.nodes.is_empty() || accepted).then_some(tree)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Pilot,
    Tokens,
    Derivation,
    Tree,
}

fn result_matches_revision(result_revision: u64, current_revision: u64) -> bool {
    result_revision == current_revision
}

struct Workbench {
    grammar: String,
    lexer: String,
    input: String,
    analysis: Analysis,
    selected_span: Option<TargetSpan>,
    selected_token: Option<usize>,
    selected_event: Option<usize>,
    selected_state: Option<usize>,
    state_page: usize,
    visible_graph: Option<VisiblePilotGraph>,
    pilot_matches: Option<CachedPilotMatches>,
    focus_neighborhood: bool,
    neighborhood_radius: usize,
    neighborhood_root: Option<usize>,
    pane: Pane,
    filter: String,
    tree_selection: Option<usize>,
    definition_highlight: Option<TargetSpan>,
    definition_navigation_pending: bool,
    expanded_tree_nodes: std::collections::HashSet<usize>,
    show_all_labels: bool,
    selected_transition: Option<usize>,
    revision: u64,
    analyzed_revision: u64,
    sender: Sender<(u64, Analysis)>,
    receiver: Receiver<(u64, Analysis)>,
    pending: bool,
    latest_revision: Arc<AtomicU64>,
}

impl Default for Workbench {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        let latest_revision = Arc::new(AtomicU64::new(0));
        let mut app = Self {
            grammar: GRAMMAR.into(),
            lexer: LEXER.into(),
            input: INPUT.into(),
            analysis: Analysis::default(),
            selected_span: None,
            selected_token: None,
            selected_event: None,
            selected_state: None,
            state_page: 0,
            visible_graph: None,
            pilot_matches: None,
            focus_neighborhood: false,
            neighborhood_radius: 2,
            neighborhood_root: None,
            pane: Pane::Pilot,
            filter: String::new(),
            tree_selection: None,
            definition_highlight: None,
            definition_navigation_pending: false,
            expanded_tree_nodes: std::collections::HashSet::new(),
            show_all_labels: false,
            selected_transition: None,
            revision: 0,
            analyzed_revision: u64::MAX,
            sender,
            receiver,
            pending: false,
            latest_revision,
        };
        app.regenerate();
        app
    }
}

impl Workbench {
    fn regenerate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.analysis = Analysis::default();
        self.visible_graph = None;
        self.pilot_matches = None;
        self.neighborhood_root = None;
        self.selected_span = None;
        self.selected_token = None;
        self.selected_event = None;
        self.selected_state = None;
        self.selected_transition = None;
        self.state_page = 0;
        self.tree_selection = None;
        self.definition_highlight = None;
        self.definition_navigation_pending = false;
        self.pending = true;
        let revision = self.revision;
        self.latest_revision.store(revision, Ordering::Relaxed);
        let latest_revision = Arc::clone(&self.latest_revision);
        let grammar = self.grammar.clone();
        let lexer = self.lexer.clone();
        let input = self.input.clone();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            // Coalesce rapid edits before doing expensive plan construction. An
            // already-running older job may finish, but its revision is rejected.
            std::thread::sleep(Duration::from_millis(100));
            if latest_revision.load(Ordering::Relaxed) != revision {
                return;
            }
            let analysis = analyze(&grammar, &lexer, &input);
            let _ = sender.send((revision, analysis));
        });
    }

    fn collect_analysis(&mut self) {
        while let Ok((revision, analysis)) = self.receiver.try_recv() {
            if result_matches_revision(revision, self.revision) {
                self.expanded_tree_nodes = analysis
                    .tree
                    .as_ref()
                    .map(|tree| {
                        tree.nodes
                            .iter()
                            .enumerate()
                            .filter(|(_, node)| {
                                node.kind == DerivNodeKind::Component && !node.children.is_empty()
                            })
                            .map(|(index, _)| index)
                            .collect()
                    })
                    .unwrap_or_default();
                self.analysis = analysis;
                self.tree_selection = None;
                self.visible_graph = None;
                self.pilot_matches = None;
                self.analyzed_revision = revision;
                self.pending = false;
            }
        }
    }

    fn select_event(&mut self, index: usize) {
        self.selected_event = Some(index);
        let tree_node = self.analysis.tree.as_ref().and_then(|tree| {
            tree.event_to_node
                .get(index)
                .copied()
                .flatten()
                .and_then(|node| tree.nodes.get(node).cloned().map(|value| (node, value)))
        });
        if let Some((node_index, node)) = tree_node {
            self.tree_selection = Some(node_index);
            self.selected_span = node.span;
            self.selected_token = node.token_index;
            self.highlight_node_declaration(&node);
            return;
        }
        self.tree_selection = None;
        self.selected_token = None;
        match self.analysis.events.get(index).cloned() {
            Some(Event::Token { terminal, span }) => {
                self.selected_span = span;
                self.highlight_terminal_declaration(&terminal);
            }
            Some(Event::Reduction { component, .. }) => {
                self.selected_span = None;
                self.highlight_component_declaration(&component);
            }
            Some(Event::Accepted) | None => {
                self.selected_span = None;
                self.definition_highlight = None;
                self.definition_navigation_pending = false;
            }
        }
    }

    /// Selects a reconstructed tree node and links it to its observed span,
    /// event and token where those identities are retained by the observer.
    fn select_tree_node(&mut self, node_index: usize) {
        let Some(node) = self
            .analysis
            .tree
            .as_ref()
            .and_then(|tree| tree.nodes.get(node_index))
            .cloned()
        else {
            return;
        };
        self.tree_selection = Some(node_index);
        self.selected_span = node.span;
        self.selected_token = node.token_index;
        self.selected_event = node.event_index;
        self.highlight_node_declaration(&node);
    }

    /// Selects a scanner token and its event-derived leaf when the token identity
    /// and exact observer-provided byte span match.
    fn select_token(&mut self, token_index: usize) {
        let Some((span, terminal)) = self
            .analysis
            .tokens
            .get(token_index)
            .map(|token| (token.span, token.terminal.clone()))
        else {
            return;
        };
        self.selected_token = Some(token_index);
        self.selected_span = Some(span);
        let tree_node = self.analysis.tree.as_ref().and_then(|tree| {
            tree.nodes
                .iter()
                .position(|node| node.token_index == Some(token_index))
        });
        if let Some(node) = tree_node {
            self.select_tree_node(node);
        } else {
            self.tree_selection = None;
            self.selected_event = None;
            self.highlight_terminal_declaration(&terminal);
        }
    }

    fn highlight_node_declaration(&mut self, node: &DerivNode) {
        match node.kind {
            DerivNodeKind::Component => self.highlight_component_declaration(&node.name),
            DerivNodeKind::Terminal => self.highlight_terminal_declaration(&node.name),
        }
    }

    fn highlight_component_declaration(&mut self, name: &str) {
        self.definition_highlight = component_declaration_span(&self.grammar, name);
        self.definition_navigation_pending = self.definition_highlight.is_some();
    }

    fn highlight_terminal_declaration(&mut self, name: &str) {
        self.definition_highlight = terminal_declaration_span(&self.grammar, name);
        self.definition_navigation_pending = self.definition_highlight.is_some();
    }
}

/// Maps a component name to an exact rule-head spelling when the authored line
/// has an unambiguous `Name =` form. This is a source-name lookup only, not a
/// machine-position-to-EBNF-occurrence mapping.
fn component_declaration_span(source: &str, component: &str) -> Option<TargetSpan> {
    let mut line_start = 0;
    for line in source.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        if let Some((lhs, _)) = content.split_once('=') {
            let trimmed = lhs.trim();
            if trimmed == component {
                let leading = lhs.len() - lhs.trim_start().len();
                let start = line_start + leading;
                return Some(TargetSpan {
                    start,
                    end: start + component.len(),
                });
            }
        }
        line_start += line.len();
    }
    None
}

/// Maps a terminal name to a direct `terminal NAME` declaration only. The
/// source grammar parser does not expose declaration byte spans, so this
/// deliberately avoids matching arbitrary uses in right-hand sides.
fn terminal_declaration_span(source: &str, terminal: &str) -> Option<TargetSpan> {
    let mut line_start = 0;
    for line in source.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let trimmed = content.trim_start();
        if let Some(rest) = trimmed.strip_prefix("terminal") {
            let leading = content.len() - trimmed.len();
            let whitespace = rest.len() - rest.trim_start().len();
            if whitespace > 0 && rest.trim() == terminal {
                let start = line_start + leading + "terminal".len() + whitespace;
                return Some(TargetSpan {
                    start,
                    end: start + terminal.len(),
                });
            }
        }
        line_start += line.len();
    }
    None
}

#[derive(Clone, Copy)]
enum SourceSyntax {
    Grammar,
    Lexer,
    Input,
}

fn syntax_color(source: &str, syntax: SourceSyntax) -> egui::Color32 {
    use egui::Color32 as C;
    if matches!(source, "axiom" | "terminal" | "skip") {
        return C::from_rgb(206, 154, 255);
    }
    if source.starts_with('"') || source.starts_with('\'') {
        return C::from_rgb(158, 211, 157);
    }
    if source.chars().all(|ch| ch.is_ascii_digit()) {
        return C::from_rgb(232, 183, 116);
    }
    if source.starts_with('#') || source.starts_with("//") {
        return C::from_rgb(128, 145, 165);
    }
    if matches!(syntax, SourceSyntax::Lexer) && source == "->" {
        return C::from_rgb(238, 196, 103);
    }
    if source.chars().all(|ch| ch.is_ascii_punctuation()) {
        return C::from_rgb(115, 193, 231);
    }
    C::from_rgb(204, 216, 233)
}

fn syntax_layout(
    source: &str,
    syntax: SourceSyntax,
    selected_span: Option<TargetSpan>,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut cursor = 0;
    while cursor < source.len() {
        let ch = source[cursor..]
            .chars()
            .next()
            .expect("cursor stays on a char boundary");
        let end = if ch.is_whitespace() {
            source[cursor..]
                .char_indices()
                .find_map(|(offset, ch)| (!ch.is_whitespace()).then_some(cursor + offset))
                .unwrap_or(source.len())
        } else if source[cursor..].starts_with("//") || ch == '#' {
            source[cursor..]
                .find('\n')
                .map_or(source.len(), |offset| cursor + offset)
        } else if ch == '"' || ch == '\'' {
            let quote = ch;
            let mut end = cursor + ch.len_utf8();
            let scan_start = end;
            let mut escaped = false;
            for next in source[scan_start..]
                .char_indices()
                .map(|(offset, ch)| (scan_start + offset, ch))
            {
                end = next.0 + next.1.len_utf8();
                if escaped {
                    escaped = false;
                } else if next.1 == '\\' {
                    escaped = true;
                } else if next.1 == quote {
                    break;
                }
            }
            end
        } else if ch.is_alphanumeric() || ch == '_' {
            source[cursor..]
                .char_indices()
                .find_map(|(offset, ch)| {
                    (!(ch.is_alphanumeric() || ch == '_')).then_some(cursor + offset)
                })
                .unwrap_or(source.len())
        } else if source[cursor..].starts_with("->") {
            cursor + 2
        } else {
            cursor + ch.len_utf8()
        };
        let token = &source[cursor..end];
        let color = syntax_color(token, syntax);
        if let Some(span) = selected_span.filter(|span| cursor < span.end && end > span.start) {
            let selected_start = cursor.max(span.start);
            let selected_end = end.min(span.end);
            if selected_start > cursor {
                job.append(
                    &source[cursor..selected_start],
                    0.0,
                    egui::TextFormat {
                        font_id: egui::FontId::monospace(14.0),
                        color,
                        ..Default::default()
                    },
                );
            }
            job.append(
                &source[selected_start..selected_end],
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(14.0),
                    color: egui::Color32::BLACK,
                    background: egui::Color32::from_rgb(245, 184, 82),
                    ..Default::default()
                },
            );
            if selected_end < end {
                job.append(
                    &source[selected_end..end],
                    0.0,
                    egui::TextFormat {
                        font_id: egui::FontId::monospace(14.0),
                        color,
                        ..Default::default()
                    },
                );
            }
        } else {
            job.append(
                token,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(14.0),
                    color,
                    ..Default::default()
                },
            );
        }
        cursor = end;
    }
    job
}

fn code_editor(
    ui: &mut egui::Ui,
    text: &mut String,
    syntax: SourceSyntax,
    selected_span: Option<TargetSpan>,
    rows: usize,
    navigate_to_span: bool,
) -> egui::text_edit::TextEditOutput {
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
        let mut job = syntax_layout(text.as_str(), syntax, selected_span);
        job.wrap.max_width = wrap_width;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let mut output = egui::TextEdit::multiline(text)
        .font(egui::TextStyle::Monospace)
        .desired_rows(rows)
        .code_editor()
        .layouter(&mut layouter)
        .show(ui);
    if navigate_to_span {
        if let Some(span) = selected_span.filter(|span| {
            span.end <= text.len()
                && text.is_char_boundary(span.start)
                && text.is_char_boundary(span.end)
        }) {
            let start = text[..span.start].chars().count();
            let end = text[..span.end].chars().count();
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(start),
                    egui::text::CCursor::new(end),
                )));
            output.state.clone().store(ui.ctx(), output.response.id);
            ui.memory_mut(|memory| memory.request_focus(output.response.id));
        }
    }
    output
}

fn derivation_tree_rows(
    tree: &DerivTree,
    expanded: &std::collections::HashSet<usize>,
) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    let mut pending: Vec<_> = tree
        .roots
        .iter()
        .rev()
        .map(|root| (*root, 0usize))
        .collect();
    while let Some((node, depth)) = pending.pop() {
        rows.push((node, depth));
        let Some(node_data) = tree.nodes.get(node) else {
            continue;
        };
        if expanded.contains(&node) {
            pending.extend(
                node_data
                    .children
                    .iter()
                    .rev()
                    .map(|child| (*child, depth + 1)),
            );
        }
    }
    rows
}

/// Renders the flattened, virtualized outline of the event-derived component
/// forest. Rows retain exact links to the reduction/token events that created
/// their nodes; no source-occurrence structure is implied.
fn show_derivation_tree(
    ui: &mut egui::Ui,
    analysis: &Analysis,
    selected_node: Option<usize>,
    expanded_nodes: &mut std::collections::HashSet<usize>,
) -> Option<usize> {
    let Some(tree) = analysis.tree.as_ref() else {
        ui.label("No terminal or component-reduction observations are available for this input.");
        return None;
    };
    if tree.complete {
        ui.colored_label(
            egui::Color32::LIGHT_GREEN,
            "Accepted component-event tree. This is not a complete source-occurrence tree.",
        );
    } else if tree.accepted {
        ui.colored_label(egui::Color32::YELLOW, "The parser accepted, but the recorded events do not prove one complete tree; the displayed roots are a partial forest.");
    } else {
        ui.colored_label(
            egui::Color32::YELLOW,
            "Partial observed prefix from a failed parse; this is not a recovery tree.",
        );
    }
    if tree.truncated {
        ui.colored_label(egui::Color32::YELLOW, format!("Observer retention stopped at {MAX_VISIBLE_EVENTS} events; later structure is missing."));
    }
    if let Some((event, arity, available)) = tree.arity_error {
        ui.colored_label(egui::Color32::LIGHT_RED, format!("Cannot reconstruct reduction event {event}: it reports arity {arity}, but only {available} child nodes were observed."));
    }
    ui.label("Internal nodes come from component reductions and their reported arities; leaves are observed terminals. A component byte range is only the hull of descendant token spans, not a parser-provided occurrence span. Empty nodes or missing locations have no input link.");
    let rows = derivation_tree_rows(tree, expanded_nodes);
    if rows.is_empty() {
        ui.label("No reconstructible nodes were recorded.");
        return None;
    }
    let row_height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    let mut selected = None;
    egui::ScrollArea::vertical()
        .id_salt("component-derivation-tree")
        .show_rows(ui, row_height, rows.len(), |ui, visible_rows| {
            for row in visible_rows {
                let Some((node_index, depth)) = rows.get(row).copied() else {
                    continue;
                };
                let Some(node) = tree.nodes.get(node_index) else {
                    continue;
                };
                ui.push_id(("derivation-node", node_index), |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space((depth.min(24) as f32) * 14.0);
                        if node.children.is_empty() {
                            ui.add_space(24.0);
                        } else {
                            let label = if expanded_nodes.contains(&node_index) {
                                "-"
                            } else {
                                "+"
                            };
                            if ui.small_button(label).clicked()
                                && !expanded_nodes.remove(&node_index)
                            {
                                expanded_nodes.insert(node_index);
                            }
                        }
                        let label = match node.kind {
                            DerivNodeKind::Terminal => format!("terminal {}", node.name),
                            DerivNodeKind::Component => {
                                format!("component {} (arity {})", node.name, node.arity)
                            }
                        };
                        let location = node.span.map_or_else(
                            || {
                                if node.kind == DerivNodeKind::Component && node.arity == 0 {
                                    " | empty, no observed bytes".to_owned()
                                } else {
                                    " | span unavailable".to_owned()
                                }
                            },
                            |span| format!(" | token-span hull {}..{}", span.start, span.end),
                        );
                        let event = node
                            .event_index
                            .map_or_else(String::new, |event| format!(" | event {event}"));
                        if ui
                            .selectable_label(
                                selected_node == Some(node_index),
                                format!("{label}{location}{event}"),
                            )
                            .clicked()
                        {
                            selected = Some(node_index);
                        }
                    });
                });
            }
        });
    selected
}

const MAX_VISIBLE_STATES: usize = 64;
const MAX_VISIBLE_TRANSITIONS: usize = 2_000;
const MAX_VISIBLE_CANDIDATES: usize = 500;
const MAX_VISIBLE_OUTGOING: usize = 500;

fn inspected_lookahead_label(lookahead: &InspectedLookahead) -> String {
    match lookahead {
        InspectedLookahead::Terminal(name) => name.clone(),
        InspectedLookahead::EndOfInput => "<end-of-input>".into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PilotGraphQuery {
    revision: u64,
    page: usize,
    filter: String,
    focus: bool,
    focus_root: Option<usize>,
    focus_radius: usize,
}

struct CachedPilotMatches {
    key: PilotGraphMatchKey,
    state_ids: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PilotGraphMatchKey {
    revision: u64,
    filter: String,
    focus: bool,
    focus_root: Option<usize>,
    focus_radius: usize,
}

impl From<&PilotGraphQuery> for PilotGraphMatchKey {
    fn from(query: &PilotGraphQuery) -> Self {
        Self {
            revision: query.revision,
            filter: query.filter.clone(),
            focus: query.focus,
            focus_root: query.focus_root,
            focus_radius: query.focus_radius,
        }
    }
}

struct VisiblePilotGraph {
    query: PilotGraphQuery,
    state_ids: Vec<usize>,
    transition_ids: Vec<usize>,
    omitted_transitions: usize,
    graph: egui_graphs::Graph<usize, String>,
}

fn pilot_graph_layout_id(query: &PilotGraphQuery) -> String {
    format!(
        "pilot-{}-{}-{}-focus:{}-root:{:?}-hops:{}",
        query.revision, query.page, query.filter, query.focus, query.focus_root, query.focus_radius
    )
}

fn matching_state_ids(inspection: &ParserInspection, query: &PilotGraphQuery) -> Vec<usize> {
    let filter = query.filter.trim().to_lowercase();
    let mut symbol_states = std::collections::HashSet::new();
    if !filter.is_empty() {
        for transition in &inspection.transitions {
            if transition.symbol.to_lowercase().contains(&filter) {
                symbol_states.insert(transition.from);
                symbol_states.insert(transition.to);
            }
        }
    }
    let focus_root = query.focus_root.unwrap_or(inspection.start_state);
    let distances = if query.focus {
        let mut adjacency: std::collections::HashMap<usize, Vec<usize>> =
            std::collections::HashMap::new();
        for transition in &inspection.transitions {
            adjacency
                .entry(transition.from)
                .or_default()
                .push(transition.to);
            adjacency
                .entry(transition.to)
                .or_default()
                .push(transition.from);
        }
        let mut distances = std::collections::HashMap::from([(focus_root, 0usize)]);
        let mut frontier = std::collections::VecDeque::from([focus_root]);
        while let Some(state) = frontier.pop_front() {
            let distance = distances[&state];
            if distance == query.focus_radius {
                continue;
            }
            for neighbor in adjacency.get(&state).into_iter().flatten() {
                if !distances.contains_key(neighbor) {
                    distances.insert(*neighbor, distance + 1);
                    frontier.push_back(*neighbor);
                }
            }
        }
        Some(distances)
    } else {
        None
    };
    let mut matching: Vec<_> = inspection
        .states
        .iter()
        .filter(|state| {
            let matches_text = filter.is_empty()
                || state.index.to_string().contains(&filter)
                || state.candidates.iter().any(|candidate| {
                    candidate.component.to_lowercase().contains(&filter)
                        || candidate.lookahead.iter().any(|lookahead| {
                            inspected_lookahead_label(lookahead)
                                .to_lowercase()
                                .contains(&filter)
                        })
                })
                || symbol_states.contains(&state.index);
            matches_text
                && distances
                    .as_ref()
                    .is_none_or(|distances| distances.contains_key(&state.index))
        })
        .map(|state| state.index)
        .collect();
    if let Some(distances) = distances {
        matching.sort_by_key(|state| (distances.get(state).copied().unwrap_or(usize::MAX), *state));
    }
    matching
}

fn build_visible_pilot_graph(
    inspection: &ParserInspection,
    query: PilotGraphQuery,
    matching: &[usize],
) -> VisiblePilotGraph {
    let begin = query.page * MAX_VISIBLE_STATES;
    let state_ids = matching[begin..(begin + MAX_VISIBLE_STATES).min(matching.len())].to_vec();
    let visible_states: std::collections::HashMap<_, _> = inspection
        .states
        .iter()
        .filter(|state| state_ids.contains(&state.index))
        .map(|state| (state.index, state))
        .collect();
    let mut graph: egui_graphs::Graph<usize, String> = egui_graphs::Graph::new();
    let mut nodes = std::collections::HashMap::new();
    for state_id in &state_ids {
        let state = visible_states[state_id];
        let id = graph.add_node_with_label(state.index, format!("m{}", state.index));
        if let Some(node) = graph.node_mut(id) {
            node.display_mut().radius = 16.0;
            node.set_color(if state.index == inspection.start_state {
                egui::Color32::from_rgb(218, 164, 71)
            } else {
                egui::Color32::from_rgb(54, 117, 129)
            });
        }
        nodes.insert(state.index, id);
    }
    let symbol_filter_active = !query.filter.is_empty()
        && inspection
            .transitions
            .iter()
            .any(|transition| transition.symbol.to_lowercase().contains(&query.filter));
    let mut transition_ids = Vec::new();
    let mut transitions_added = 0;
    let mut omitted_transitions = 0;
    for (transition_index, transition) in inspection.transitions.iter().enumerate() {
        if symbol_filter_active && !transition.symbol.to_lowercase().contains(&query.filter) {
            continue;
        }
        let (Some(&from), Some(&to)) = (nodes.get(&transition.from), nodes.get(&transition.to))
        else {
            continue;
        };
        if transitions_added < MAX_VISIBLE_TRANSITIONS {
            let label = format!(
                "{} {}",
                if transition.terminal { "T" } else { "N" },
                transition.symbol
            );
            graph.add_edge_with_label(from, to, label.clone(), label);
            transition_ids.push(transition_index);
            transitions_added += 1;
        } else {
            omitted_transitions += 1;
        }
    }
    VisiblePilotGraph {
        query,
        state_ids,
        transition_ids,
        omitted_transitions,
        graph,
    }
}

struct PilotGraphControls<'a> {
    revision: u64,
    filter: &'a str,
    focus_neighborhood: &'a mut bool,
    neighborhood_radius: &'a mut usize,
    neighborhood_root: &'a mut Option<usize>,
    selected_state: &'a mut Option<usize>,
    page: &'a mut usize,
    visible_graph: &'a mut Option<VisiblePilotGraph>,
    pilot_matches: &'a mut Option<CachedPilotMatches>,
    show_all_labels: &'a mut bool,
    selected_transition: &'a mut Option<usize>,
}

/// The graph widget supplies interactive navigation and routes parallel edges and loops;
/// displayed states and transitions remain a bounded projection of Pyglot's inspection.
fn show_pilot_graph(
    ui: &mut egui::Ui,
    inspection: Option<&ParserInspection>,
    controls: PilotGraphControls<'_>,
) {
    let Some(inspection) = inspection else {
        ui.label("No pilot inspection available for this definition.");
        return;
    };
    let PilotGraphControls {
        revision,
        filter,
        focus_neighborhood,
        neighborhood_radius,
        neighborhood_root,
        selected_state,
        page,
        visible_graph,
        pilot_matches,
        show_all_labels,
        selected_transition,
    } = controls;
    ui.horizontal_wrapped(|ui| {
        let changed = ui
            .checkbox(focus_neighborhood, "Focused neighborhood")
            .changed();
        if changed {
            *neighborhood_root =
                (*focus_neighborhood).then(|| selected_state.unwrap_or(inspection.start_state));
        }
        if *focus_neighborhood {
            ui.add(egui::Slider::new(neighborhood_radius, 1..=4).text("hops"));
        }
        ui.checkbox(show_all_labels, "Show all graph labels");
    });
    let focus_root =
        (*neighborhood_root).unwrap_or(selected_state.unwrap_or(inspection.start_state));
    let mut query = PilotGraphQuery {
        revision,
        page: *page,
        filter: filter.trim().to_lowercase(),
        focus: *focus_neighborhood,
        focus_root: (*focus_neighborhood).then_some(focus_root),
        focus_radius: *neighborhood_radius,
    };
    let match_key = PilotGraphMatchKey::from(&query);
    if pilot_matches
        .as_ref()
        .is_none_or(|cached| cached.key != match_key)
    {
        *pilot_matches = Some(CachedPilotMatches {
            key: match_key,
            state_ids: matching_state_ids(inspection, &query),
        });
    }
    let matching = &pilot_matches
        .as_ref()
        .expect("pilot state matches were cached")
        .state_ids;
    let page_count = matching.len().div_ceil(MAX_VISIBLE_STATES).max(1);
    *page = (*page).min(page_count - 1);

    ui.horizontal(|ui| {
        if ui
            .add_enabled(*page > 0, egui::Button::new("Previous states"))
            .clicked()
        {
            *page -= 1;
        }
        ui.label(format!(
            "Page {} / {} | {} matching states",
            *page + 1,
            page_count,
            matching.len()
        ));
        if ui
            .add_enabled(*page + 1 < page_count, egui::Button::new("Next states"))
            .clicked()
        {
            *page += 1;
        }
        if ui.button("Start state").clicked() {
            *selected_state = Some(inspection.start_state);
            if *focus_neighborhood {
                *neighborhood_root = Some(inspection.start_state);
            }
        }
    });
    *page = (*page).min(page_count - 1);
    query.page = *page;
    let needs_rebuild = visible_graph
        .as_ref()
        .is_none_or(|cached| cached.query != query);
    if needs_rebuild {
        *visible_graph = Some(build_visible_pilot_graph(inspection, query, matching));
    }
    let graph = visible_graph.as_mut().expect("visible graph was built");
    if graph.omitted_transitions > 0 {
        ui.colored_label(
            egui::Color32::YELLOW,
            format!(
                "{} additional transitions on this page are omitted by the display limit; filter by symbol or narrow the state set.",
                graph.omitted_transitions
            ),
        );
    }
    if graph.state_ids.is_empty() {
        ui.label("No pilot states match this filter and neighborhood.");
        return;
    }
    if !graph
        .state_ids
        .contains(&selected_state.unwrap_or(usize::MAX))
    {
        *selected_state = graph.state_ids.first().copied();
    }
    let selected_node = graph
        .graph
        .nodes_iter()
        .find(|(_, node)| Some(*node.payload()) == *selected_state)
        .map(|(index, _)| index);
    graph
        .graph
        .set_selected_nodes(selected_node.into_iter().collect());
    let selected_edge = (*selected_transition)
        .and_then(|selected| graph.transition_ids.iter().position(|id| *id == selected))
        .and_then(|selected_index| {
            graph
                .graph
                .edges_iter()
                .nth(selected_index)
                .map(|(edge, _)| edge)
        });
    if (*selected_transition).is_some() && selected_edge.is_none() {
        *selected_transition = None;
    }
    graph
        .graph
        .set_selected_edges(selected_edge.into_iter().collect());
    let graph_height = (ui.available_height() * 0.72).clamp(280.0, 620.0);
    let layout_id = pilot_graph_layout_id(&graph.query);
    egui::ScrollArea::both()
        .id_salt(("pilot-graph-scroll", layout_id.clone()))
        .max_height(graph_height)
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2(ui.available_width().max(480.0), graph_height));
            let id = pilot_graph_layout_id(&graph.query);
            let mut layout: egui_graphs::LayoutStateHierarchical =
                egui_graphs::get_layout_state(ui, Some(id.clone()));
            layout.orientation = egui_graphs::LayoutHierarchicalOrientation::LeftRight;
            layout.row_dist = 150.0;
            layout.col_dist = 100.0;
            egui_graphs::set_layout_state(ui, layout, Some(id.clone()));
            let navigation = egui_graphs::SettingsNavigation::new()
                .with_fit_to_screen_enabled(false)
                .with_zoom_and_pan_enabled(true);
            let styles = egui_graphs::SettingsStyle::new().with_labels_always(*show_all_labels);
            let interactions = egui_graphs::SettingsInteraction::new()
                .with_node_selection_enabled(true)
                .with_edge_selection_enabled(true);
            let response = egui_graphs::GraphView::<
                egui_graphs::LayoutStateHierarchical,
                egui_graphs::LayoutHierarchical,
            >::new()
            .with_id(Some(id))
            .with_navigations(&navigation)
            .with_interactions(&interactions)
            .with_styles(&styles)
            .show(ui, &mut graph.graph);
            for change in response.changes {
                match change {
                    egui_graphs::GraphChange::NodeClicked { node } => {
                        if let Some(state) = graph.state_ids.get(node.index()).copied() {
                            *selected_state = Some(state);
                            *selected_transition = None;
                            if *focus_neighborhood {
                                *neighborhood_root = Some(state);
                            }
                        }
                    }
                    egui_graphs::GraphChange::EdgeClicked { edge } => {
                        *selected_transition = graph.transition_ids.get(edge.index()).copied();
                    }
                    _ => {}
                }
            }
        });
    ui.label("Ctrl+wheel zoom | drag empty space to pan | drag nodes to reposition. Hover nodes for IDs; click nodes to inspect and edges to reveal labels. T/N mark terminal/nonterminal arrows. Positions are layout-only.");
    if let Some(transition) =
        (*selected_transition).and_then(|index| inspection.transitions.get(index))
    {
        ui.label(format!(
            "Selected transition: m{} -> m{} | {} {}",
            transition.from,
            transition.to,
            if transition.terminal { "T" } else { "N" },
            transition.symbol
        ));
    }
    if let Some(state) = selected_state.and_then(|selected| {
        inspection
            .states
            .iter()
            .find(|state| state.index == selected)
    }) {
        ui.heading(format!("m{} candidates", state.index));
        egui::ScrollArea::vertical()
            .id_salt(("pilot-state-details", revision, state.index))
            .max_height(190.0)
            .show(ui, |ui| {
                if state.candidates.len() > MAX_VISIBLE_CANDIDATES {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        format!("Showing the first {MAX_VISIBLE_CANDIDATES} candidates."),
                    );
                }
                for candidate in state.candidates.iter().take(MAX_VISIBLE_CANDIDATES) {
                    let pi = candidate
                        .lookahead
                        .iter()
                        .map(inspected_lookahead_label)
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.label(format!(
                        "{} | machine pos {} | {} | {} | pi {{{pi}}}",
                        candidate.component,
                        candidate.machine_position,
                        if candidate.base { "base" } else { "closure" },
                        if candidate.reducible {
                            "final"
                        } else {
                            "not final"
                        }
                    ));
                }
                let outgoing: Vec<_> = inspection
                    .transitions
                    .iter()
                    .filter(|edge| edge.from == state.index)
                    .collect();
                if outgoing.len() > MAX_VISIBLE_OUTGOING {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        format!("Showing the first {MAX_VISIBLE_OUTGOING} outgoing transitions."),
                    );
                }
                for transition in outgoing.iter().take(MAX_VISIBLE_OUTGOING) {
                    ui.label(format!(
                        "to m{} on {}{}",
                        transition.to,
                        if transition.terminal {
                            "terminal "
                        } else {
                            "nonterminal "
                        },
                        transition.symbol
                    ));
                }
            });
    }
}

impl eframe::App for Workbench {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.collect_analysis();
        if self.pending {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        ui.horizontal(|ui| {
            ui.heading("Pyglot - Visual Parser Workbench");
            ui.separator();
            ui.label("generated scanner | ELR(1) | source-facing observations");
            if ui.button("Regenerate + replay").clicked() {
                self.regenerate();
            }
        });
        ui.separator();
        egui::Panel::left("grammar-and-input")
            .resizable(true)
            .default_size(430.0)
            .min_size(320.0)
            .max_size(720.0)
            .show(ui, |ui| {
                ui.heading("Grammar & input");
                ui.label("Authored grammar");
                let g = code_editor(
                    ui,
                    &mut self.grammar,
                    SourceSyntax::Grammar,
                    self.definition_highlight,
                    7,
                    self.definition_navigation_pending,
                );
                self.definition_navigation_pending = false;
                ui.add_space(6.0);
                ui.label("Lexical rules");
                let l = code_editor(ui, &mut self.lexer, SourceSyntax::Lexer, None, 5, false);
                ui.add_space(6.0);
                ui.label("Target input | selected byte spans highlighted");
                let i = code_editor(
                    ui,
                    &mut self.input,
                    SourceSyntax::Input,
                    self.selected_span,
                    3,
                    false,
                );
                if g.response.changed() || l.response.changed() || i.response.changed() {
                    self.regenerate();
                }
                if let Some(span) = self.selected_span {
                    ui.small(format!(
                        "Selected target bytes {}..{}",
                        span.start, span.end
                    ));
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Nested example").clicked() {
                        self.grammar = GRAMMAR.into();
                        self.lexer = LEXER.into();
                        self.input = "(()())".into();
                        self.regenerate();
                    }
                    if ui.button("Unicode span test").clicked() {
                        self.grammar = GRAMMAR.into();
                        self.lexer = "LEFT = \"λ(\" -> LEFT\nRIGHT = \")\" -> RIGHT\n".into();
                        self.input = "λ()".into();
                        self.regenerate();
                    }
                });
                ui.add_space(8.0);
                ui.label(format!(
                    "definition revision {} | {}",
                    self.revision,
                    if self.pending {
                        "generation in progress"
                    } else {
                        "analysis current"
                    }
                ));
            });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.pane, Pane::Pilot, "Canonical ELR pilot");
                ui.selectable_value(&mut self.pane, Pane::Tokens, "Tokens");
                ui.selectable_value(&mut self.pane, Pane::Derivation, "Observer events");
                ui.selectable_value(&mut self.pane, Pane::Tree, "Component tree");
                ui.separator();
                ui.label(format!("{} tokens | {} observations", self.analysis.tokens.len(), self.analysis.events.len()));
                ui.add_sized(
                    [220.0, 24.0],
                    egui::TextEdit::singleline(&mut self.filter)
                        .char_limit(128)
                        .hint_text("Filter states, symbols, tokens, events"),
                )
                .on_hover_text("Filter components, symbols, lookahead and timeline labels");
            });
            ui.separator();
            if self.pending {
                ui.colored_label(egui::Color32::YELLOW, "Generating current revision; previous results are not attributed to this definition.");
            } else if let Some(diagnostic) = &self.analysis.diagnostic {
                let (message, span) = match diagnostic {
                    Diagnostic::Grammar(message) | Diagnostic::Limit(message) => (message.clone(), None),
                    Diagnostic::Lexical(span) => ("Lexical failure".to_owned(), Some(*span)),
                    Diagnostic::Parse(failure) => (format!("Parse failure: {:?}; expected {}", failure.kind, failure.expected.join(", ")), failure.span),
                };
                ui.colored_label(egui::Color32::LIGHT_RED, format!("{message}{}", span.map(|s| format!(" at bytes {}..{}", s.start, s.end)).unwrap_or_default()));
                if let Some(span) = span {
                    if ui.button("Select failure span").clicked() {
                        if let Some(token_index) = self
                            .analysis
                            .tokens
                            .iter()
                            .position(|token| token.span == span)
                        {
                            self.select_token(token_index);
                        } else {
                            self.selected_span = Some(span);
                            self.selected_token = None;
                            self.tree_selection = None;
                            self.selected_event = None;
                        }
                    }
                }
            } else {
                ui.colored_label(egui::Color32::LIGHT_GREEN, "Accepted complete input");
            }
            match self.pane {
                Pane::Pilot => {
                    ui.heading("Canonical ELR(1) pilot - generated artifact");
                    ui.label("Each candidate retains static pi lookahead. The current ELR(1) parser exposes no step-by-step runtime rho trace.");
                    let previous_transition = self.selected_transition;
                    let controls = PilotGraphControls {
                        revision: self.analyzed_revision,
                        filter: &self.filter,
                        focus_neighborhood: &mut self.focus_neighborhood,
                        neighborhood_radius: &mut self.neighborhood_radius,
                        neighborhood_root: &mut self.neighborhood_root,
                        selected_state: &mut self.selected_state,
                        page: &mut self.state_page,
                        visible_graph: &mut self.visible_graph,
                        pilot_matches: &mut self.pilot_matches,
                        show_all_labels: &mut self.show_all_labels,
                        selected_transition: &mut self.selected_transition,
                    };
                    show_pilot_graph(ui, self.analysis.inspection.as_ref(), controls);
                    if self.selected_transition != previous_transition {
                        if let Some((terminal, symbol)) = self
                            .selected_transition
                            .and_then(|index| self.analysis.inspection.as_ref()?.transitions.get(index))
                            .map(|transition| (transition.terminal, transition.symbol.clone()))
                        {
                            if terminal {
                                self.highlight_terminal_declaration(&symbol);
                            } else {
                                self.highlight_component_declaration(&symbol);
                            }
                        } else {
                            self.definition_highlight = None;
                        }
                    }
                }
                Pane::Tokens => {
                    ui.heading("Scanner output");
                    ui.label("Token identities and UTF-8 byte spans are from GlobalScanner; skipped whitespace is not emitted. Component selection highlights the token-span hull.");
                    let mut selected = None;
                    egui::ScrollArea::vertical()
                        .id_salt("scanner-token-list")
                        .show(ui, |ui| {
                            for (index, token) in self.analysis.tokens.iter().enumerate() {
                                if !token.terminal.to_lowercase().contains(&self.filter.to_lowercase()) {
                                    continue;
                                }
                                let selected_by_span = self.selected_span.is_some_and(|span| {
                                    span.start <= token.span.start && token.span.end <= span.end
                                });
                                let label = format!("{}   bytes {}..{}   {:?}", token.terminal, token.span.start, token.span.end, token.lexeme);
                                if ui.selectable_label(self.selected_token == Some(index) || selected_by_span, label).clicked() {
                                    selected = Some(index);
                                }
                            }
                        });
                    if let Some(index) = selected {
                        self.select_token(index);
                    }
                }
                Pane::Derivation => {
                    ui.heading("Actual observer/reduction timeline");
                    ui.label("Postorder source events, not parser shift/reduce steps or a complete source-occurrence tree. Component reductions expose arity, not child occurrence identity.");
                    if self.analysis.events_truncated {
                        ui.colored_label(egui::Color32::YELLOW, format!("Observer display capped at {MAX_VISIBLE_EVENTS} events; later observations are omitted."));
                    }
                    let mut selected = None;
                    egui::ScrollArea::vertical()
                        .id_salt("observer-event-list")
                        .show(ui, |ui| {
                        for (index, event) in self.analysis.events.iter().enumerate() {
                            let text = match event {
                                Event::Token { terminal, span: Some(span) } => format!("{index:03}  read {terminal}   bytes {}..{}", span.start, span.end),
                                Event::Token { terminal, span: None } => format!("{index:03}  read {terminal}   span unavailable"),
                                Event::Reduction { component, arity } => format!("{index:03}  reduce {component}   arity {arity}"),
                                Event::Accepted => format!("{index:03}  accepted at EOF"),
                            };
                            if !text.to_lowercase().contains(&self.filter.to_lowercase()) { continue; }
                            if ui.selectable_label(self.selected_event == Some(index), text).clicked() { selected = Some(index); }
                        }
                    });
                    if let Some(index) = selected { self.select_event(index); }
                }
                Pane::Tree => {
                    ui.heading("Observed component derivation tree");
                    if let Some(node) = show_derivation_tree(
                        ui,
                        &self.analysis,
                        self.tree_selection,
                        &mut self.expanded_tree_nodes,
                    ) {
                        self.select_tree_node(node);
                    }
                }
            }
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Pyglot — Visual Parser Workbench",
        options,
        Box::new(|creation| {
            let theme = creation.egui_ctx.theme();
            let mut style = (*creation.egui_ctx.style_of(theme)).clone();
            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style
                .text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
            style
                .text_styles
                .insert(egui::TextStyle::Heading, egui::FontId::proportional(22.0));
            style
                .text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
            style
                .text_styles
                .insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
            style
                .text_styles
                .insert(egui::TextStyle::Monospace, egui::FontId::monospace(14.0));
            creation.egui_ctx.set_style_of(theme, style);
            Ok(Box::<Workbench>::default())
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyglot::parser::ParserBuildError;

    #[test]
    fn real_parentheses_run_emits_spanned_tokens_and_postorder_reductions() {
        let analysis = analyze(GRAMMAR, LEXER, "(())");
        assert_eq!(analysis.diagnostic, None);
        let pilot = analysis
            .inspection
            .as_ref()
            .expect("generated parser pilot is inspectable");
        assert!(!pilot.states.is_empty());
        assert!(!pilot.transitions.is_empty());
        assert_eq!(
            analysis.tokens.iter().map(|t| t.span).collect::<Vec<_>>(),
            vec![
                TargetSpan { start: 0, end: 1 },
                TargetSpan { start: 1, end: 2 },
                TargetSpan { start: 2, end: 3 },
                TargetSpan { start: 3, end: 4 }
            ]
        );
        assert!(analysis
            .events
            .iter()
            .any(|e| matches!(e, Event::Reduction { component, .. } if component == "Group")));
        assert_eq!(analysis.events.last(), Some(&Event::Accepted));
        let tree = analysis
            .tree
            .as_ref()
            .expect("observer events reconstruct a component tree");
        assert!(tree.complete);
        assert_eq!(tree.roots.len(), 1);
        let root = &tree.nodes[tree.roots[0]];
        assert_eq!(root.kind, DerivNodeKind::Component);
        assert_eq!(root.name, "Document");
        assert_eq!(root.span, Some(TargetSpan { start: 0, end: 4 }));
        assert_eq!(root.event_index, analysis.events.len().checked_sub(2));
    }

    #[test]
    fn nullable_nodes_have_no_fabricated_span_and_parent_hulls_real_tokens() {
        let token = Token {
            terminal: "VALUE".into(),
            span: TargetSpan { start: 5, end: 6 },
            lexeme: "x".into(),
        };
        let events = vec![
            Event::Reduction {
                component: "Empty".into(),
                arity: 0,
            },
            Event::Token {
                terminal: "VALUE".into(),
                span: Some(token.span),
            },
            Event::Reduction {
                component: "Pair".into(),
                arity: 2,
            },
            Event::Accepted,
        ];
        let tree = build_derivation_tree(&events, &[token], false).unwrap();
        assert!(tree.complete);
        let empty = &tree.nodes[0];
        assert_eq!(empty.span, None);
        assert!(empty.span_complete);
        let parent = &tree.nodes[2];
        assert_eq!(parent.children, vec![0, 1]);
        assert_eq!(parent.span, Some(TargetSpan { start: 5, end: 6 }));
    }

    #[test]
    fn tree_reconstruction_does_not_invent_missing_children_or_ignore_truncation() {
        let token = Token {
            terminal: "VALUE".into(),
            span: TargetSpan { start: 0, end: 1 },
            lexeme: "x".into(),
        };
        let malformed = vec![
            Event::Token {
                terminal: "VALUE".into(),
                span: Some(token.span),
            },
            Event::Reduction {
                component: "Pair".into(),
                arity: 2,
            },
            Event::Accepted,
        ];
        let tree = build_derivation_tree(&malformed, std::slice::from_ref(&token), false).unwrap();
        assert_eq!(tree.arity_error, Some((1, 2, 1)));
        assert!(!tree.complete);
        assert_eq!(tree.roots, vec![0]);
        let truncated = build_derivation_tree(&malformed[..1], &[token], true).unwrap();
        assert!(truncated.truncated);
        assert!(!truncated.complete);
    }

    #[test]
    fn grammar_navigation_resolves_declaration_heads_not_uses() {
        let grammar = "axiom Expr\nterminal NUMBER\nExpr = Term\nTerm = NUMBER\n";
        assert_eq!(
            component_declaration_span(grammar, "Expr"),
            Some(TargetSpan { start: 27, end: 31 })
        );
        assert_eq!(
            terminal_declaration_span(grammar, "NUMBER"),
            Some(TargetSpan { start: 20, end: 26 })
        );
        assert_eq!(component_declaration_span(grammar, "Missing"), None);
    }

    #[test]
    fn invalid_definition_and_invalid_input_are_not_misattributed() {
        assert!(matches!(
            analyze("axiom Missing", LEXER, "()").diagnostic,
            Some(Diagnostic::Grammar(_))
        ));
        assert!(matches!(
            analyze(GRAMMAR, LEXER, "(").diagnostic,
            Some(Diagnostic::Parse(_))
        ));
        assert!(matches!(
            analyze(GRAMMAR, LEXER, "(x)").diagnostic,
            Some(Diagnostic::Lexical(_))
        ));
    }

    #[test]
    fn selected_token_span_is_exact_even_for_multibyte_input() {
        let lex = "LEFT = \"λ(\" -> LEFT\nRIGHT = \")\" -> RIGHT\n";
        let analysis = analyze(GRAMMAR, lex, "λ()");
        assert_eq!(analysis.tokens[0].span, TargetSpan { start: 0, end: 3 });
        assert_eq!(analysis.tokens[1].span, TargetSpan { start: 3, end: 4 });
    }

    #[test]
    fn event_observer_retention_is_bounded() {
        let mut log = EventLog::default();
        for _ in 0..=MAX_VISIBLE_EVENTS {
            log.on_event(SourceParseEvent::Accepted);
        }
        assert_eq!(log.events.len(), MAX_VISIBLE_EVENTS);
        assert!(log.truncated);
    }

    #[test]
    fn stale_async_results_are_rejected_after_definition_changes() {
        assert!(!result_matches_revision(4, 5));
        assert!(result_matches_revision(5, 5));
    }

    #[test]
    fn input_size_limit_prevents_unbounded_token_and_trace_retention() {
        let analysis = analyze(GRAMMAR, LEXER, &"x".repeat(MAX_INPUT_BYTES + 1));
        assert!(matches!(analysis.diagnostic, Some(Diagnostic::Limit(_))));
        assert!(analysis.tokens.is_empty());
    }

    #[test]
    fn oversized_definitions_are_rejected_before_plan_generation() {
        let analysis = analyze(&" ".repeat(MAX_DEFINITION_BYTES + 1), LEXER, "()");
        assert!(matches!(analysis.diagnostic, Some(Diagnostic::Limit(_))));
        assert!(analysis.inspection.is_none());
    }

    #[test]
    fn graph_projection_retains_directed_parallel_and_loop_transitions() {
        let candidate = || pyglot::parser::InspectedCandidate {
            component: "Expr".into(),
            machine_position: 0,
            reducible: false,
            base: true,
            lookahead: vec![InspectedLookahead::Terminal("VALUE".into())],
        };
        let inspection = ParserInspection {
            start_state: 0,
            states: vec![
                pyglot::parser::InspectedPilotState {
                    index: 0,
                    candidates: vec![candidate()],
                },
                pyglot::parser::InspectedPilotState {
                    index: 1,
                    candidates: vec![candidate()],
                },
            ],
            transitions: vec![
                pyglot::parser::InspectedPilotTransition {
                    from: 0,
                    to: 0,
                    symbol: "LOOP".into(),
                    terminal: true,
                },
                pyglot::parser::InspectedPilotTransition {
                    from: 0,
                    to: 1,
                    symbol: "CALL".into(),
                    terminal: false,
                },
                pyglot::parser::InspectedPilotTransition {
                    from: 0,
                    to: 1,
                    symbol: "PLUS".into(),
                    terminal: true,
                },
                pyglot::parser::InspectedPilotTransition {
                    from: 1,
                    to: 0,
                    symbol: "RETURN".into(),
                    terminal: false,
                },
            ],
        };
        let query = PilotGraphQuery {
            revision: 7,
            page: 0,
            filter: String::new(),
            focus: false,
            focus_root: None,
            focus_radius: 2,
        };
        let graph = build_visible_pilot_graph(&inspection, query, &[0, 1]);
        assert_eq!(graph.graph.node_count(), 2);
        assert_eq!(graph.graph.edge_count(), 4);
        let endpoints: Vec<_> = graph
            .graph
            .edges_iter()
            .map(|(edge, data)| {
                let (from, to) = graph.graph.edge_endpoints(edge).unwrap();
                (from.index(), to.index(), data.props().label.clone())
            })
            .collect();
        assert!(endpoints.contains(&(0, 0, "T LOOP".into())));
        assert!(endpoints.contains(&(0, 1, "N CALL".into())));
        assert!(endpoints.contains(&(0, 1, "T PLUS".into())));
        assert!(endpoints.contains(&(1, 0, "N RETURN".into())));
        let mut symbol_query = graph.query.clone();
        symbol_query.filter = "plus".into();
        let symbol_matching = matching_state_ids(&inspection, &symbol_query);
        let symbol_graph = build_visible_pilot_graph(&inspection, symbol_query, &symbol_matching);
        assert_eq!(symbol_graph.graph.edge_count(), 1);
        assert!(symbol_graph
            .graph
            .edges_iter()
            .any(|(_, edge)| edge.props().label == "T PLUS"));
        let mut component_query = graph.query.clone();
        component_query.filter = "Expr".into();
        let component_matching = matching_state_ids(&inspection, &component_query);
        let component_graph =
            build_visible_pilot_graph(&inspection, component_query, &component_matching);
        assert_eq!(component_graph.graph.edge_count(), 4);
        let mut focus_query = PilotGraphQuery {
            revision: 7,
            page: 0,
            filter: String::new(),
            focus: true,
            focus_root: Some(0),
            focus_radius: 0,
        };
        assert_eq!(matching_state_ids(&inspection, &focus_query), vec![0]);
        focus_query.focus_radius = 1;
        assert_eq!(matching_state_ids(&inspection, &focus_query), vec![0, 1]);
        focus_query.focus = false;
        focus_query.focus_root = None;
        focus_query.filter = "PLUS".into();
        assert_eq!(matching_state_ids(&inspection, &focus_query), vec![0, 1]);
    }

    #[test]
    fn graph_paging_bounds_large_pilots_without_relabeling_state_ids() {
        let inspection = ParserInspection {
            start_state: 0,
            states: (0..130)
                .map(|index| pyglot::parser::InspectedPilotState {
                    index,
                    candidates: Vec::new(),
                })
                .collect(),
            transitions: Vec::new(),
        };
        let query = PilotGraphQuery {
            revision: 1,
            page: 1,
            filter: String::new(),
            focus: false,
            focus_root: None,
            focus_radius: 2,
        };
        let matching: Vec<_> = (0..130).collect();
        let graph = build_visible_pilot_graph(&inspection, query, &matching);
        assert_eq!(graph.state_ids.len(), MAX_VISIBLE_STATES);
        assert_eq!(graph.state_ids.first(), Some(&64));
        assert_eq!(graph.state_ids.last(), Some(&127));
        assert_eq!(graph.graph.node_count(), MAX_VISIBLE_STATES);
    }

    #[test]
    fn graph_edge_cap_reports_omitted_parallel_transitions() {
        let transition = pyglot::parser::InspectedPilotTransition {
            from: 0,
            to: 1,
            symbol: "VALUE".into(),
            terminal: true,
        };
        let inspection = ParserInspection {
            start_state: 0,
            states: (0..2)
                .map(|index| pyglot::parser::InspectedPilotState {
                    index,
                    candidates: Vec::new(),
                })
                .collect(),
            transitions: vec![transition; MAX_VISIBLE_TRANSITIONS + 2],
        };
        let query = PilotGraphQuery {
            revision: 1,
            page: 0,
            filter: String::new(),
            focus: false,
            focus_root: None,
            focus_radius: 1,
        };
        let graph = build_visible_pilot_graph(&inspection, query, &[0, 1]);
        assert_eq!(graph.graph.edge_count(), MAX_VISIBLE_TRANSITIONS);
        assert_eq!(graph.omitted_transitions, 2);
    }

    #[test]
    fn graph_layout_identity_distinguishes_focused_node_sets() {
        let mut query = PilotGraphQuery {
            revision: 3,
            page: 0,
            filter: String::new(),
            focus: false,
            focus_root: None,
            focus_radius: 2,
        };
        let overview = pilot_graph_layout_id(&query);
        query.focus = true;
        query.focus_root = Some(7);
        let focused = pilot_graph_layout_id(&query);
        assert_ne!(overview, focused);
        query.focus_root = Some(8);
        assert_ne!(focused, pilot_graph_layout_id(&query));
        query.focus_root = Some(7);
        query.focus_radius = 3;
        assert_ne!(focused, pilot_graph_layout_id(&query));
        assert_eq!(
            PilotGraphMatchKey::from(&query),
            PilotGraphMatchKey::from(&PilotGraphQuery {
                page: 1,
                ..query.clone()
            })
        );
    }

    #[test]
    fn syntax_layout_highlights_utf8_byte_selection_without_losing_source() {
        let source = "λ(())";
        let span = TargetSpan {
            start: 0,
            end: "λ".len(),
        };
        let job = syntax_layout(source, SourceSyntax::Input, Some(span));
        assert_eq!(job.text, source);
        assert!(job
            .sections
            .iter()
            .any(|section| { section.format.background == egui::Color32::from_rgb(245, 184, 82) }));
    }

    #[test]
    fn conflict_is_reported_as_generation_failure_not_ambiguity_claim() {
        let result =
            ParserPlan::build("axiom Expr\nterminal N\nterminal PLUS\nExpr = Expr PLUS Expr | N\n");
        assert!(matches!(result, Err(ParserBuildError::Conflict { .. })));
    }
}
