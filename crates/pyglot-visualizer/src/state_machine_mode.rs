use std::collections::HashSet;

use eframe::egui;
use pyglot::pilot::token::TargetSpan;
use state_machine_dsl::{
    parse_source_with_revision, validate, SimulationTrace, SourceRevision, StateId, StateMachine,
    TransitionId,
};

pub const DEFAULT_SOURCE: &str =
    include_str!("../../state-machine-dsl/fixtures/valid/turnstile.sm");
const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_GRAPH_STATES: usize = 128;
const MAX_GRAPH_TRANSITIONS: usize = 512;

#[derive(Clone, Debug)]
pub struct Analysis {
    pub revision: u64,
    pub result: Result<StateMachine, String>,
}

/// Parse and validate the source snapshot off the UI thread's analysis worker.
pub fn analyze(source: &str, revision: u64) -> Analysis {
    let result = if source.len() > MAX_SOURCE_BYTES {
        Err(format!(
            "state-machine source is {} bytes; the workbench limit is {MAX_SOURCE_BYTES}",
            source.len()
        ))
    } else {
        parse_source_with_revision(source, SourceRevision::new(revision))
            .map_err(|error| error.to_string())
            .and_then(|spec| {
                validate(&spec).map_err(|issues| {
                    issues
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            })
    };
    Analysis { revision, result }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GraphNodeId {
    Initial(StateId),
    State(StateId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GraphEdgeId {
    Initial(StateId),
    Transition(TransitionId),
}

struct VisibleGraph {
    revision: SourceRevision,
    graph: egui_graphs::Graph<GraphNodeId, GraphEdgeId>,
    omitted_states: usize,
    omitted_transitions: usize,
}

#[derive(Debug)]
pub enum UiAction {
    SelectSource(TargetSpan),
    EditTransitionEvent {
        id: TransitionId,
        replacement: String,
    },
}

pub struct ViewState {
    event_sequence: String,
    steps_to_show: usize,
    selected_state: Option<StateId>,
    selected_transition: Option<TransitionId>,
    replacement_event: String,
    graph: Option<VisibleGraph>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            event_sequence: "coin push".into(),
            steps_to_show: usize::MAX,
            selected_state: None,
            selected_transition: None,
            replacement_event: String::new(),
            graph: None,
        }
    }
}

impl ViewState {
    pub fn reset_snapshot(&mut self) {
        self.graph = None;
        self.selected_state = None;
        self.selected_transition = None;
        self.steps_to_show = usize::MAX;
    }
}

fn build_graph(machine: &StateMachine) -> VisibleGraph {
    let revision = machine.source_revision();
    let states = machine
        .state_sources()
        .iter()
        .take(MAX_GRAPH_STATES)
        .collect::<Vec<_>>();
    let visible_state_ids = states
        .iter()
        .map(|state| state.id().clone())
        .collect::<HashSet<_>>();
    let mut graph: egui_graphs::Graph<GraphNodeId, GraphEdgeId> = egui_graphs::Graph::new();
    let start = graph.add_node_with_label(
        GraphNodeId::Initial(machine.initial_state_id().clone()),
        "start".to_owned(),
    );
    if let Some(node) = graph.node_mut(start) {
        node.display_mut().radius = 13.0;
        node.set_color(egui::Color32::from_rgb(112, 121, 127));
    }
    let mut nodes = Vec::with_capacity(states.len());
    for state in &states {
        let id = graph.add_node_with_label(
            GraphNodeId::State(state.id().clone()),
            state.name().to_owned(),
        );
        if let Some(node) = graph.node_mut(id) {
            node.display_mut().radius = 20.0;
            node.set_color(if state.id() == machine.initial_state_id() {
                egui::Color32::from_rgb(218, 164, 71)
            } else {
                egui::Color32::from_rgb(54, 117, 129)
            });
        }
        nodes.push((state.id().clone(), id));
    }
    let node_for = |state: &StateId| {
        nodes
            .iter()
            .find_map(|(id, node)| (id == state).then_some(*node))
    };
    if let Some(initial) = node_for(machine.initial_state_id()) {
        graph.add_edge_with_label(
            start,
            initial,
            GraphEdgeId::Initial(machine.initial_state_id().clone()),
            "initial".to_owned(),
        );
    }

    let mut visible_transitions = 0;
    let mut omitted_transitions = 0;
    for transition in machine.transitions() {
        if visible_transitions >= MAX_GRAPH_TRANSITIONS
            || !visible_state_ids.contains(transition.source_state_id())
            || !visible_state_ids.contains(transition.target_state_id())
        {
            omitted_transitions += 1;
            continue;
        }
        let (Some(source), Some(target)) = (
            node_for(transition.source_state_id()),
            node_for(transition.target_state_id()),
        ) else {
            omitted_transitions += 1;
            continue;
        };
        graph.add_edge_with_label(
            source,
            target,
            GraphEdgeId::Transition(transition.id().clone()),
            transition.event().to_owned(),
        );
        visible_transitions += 1;
    }

    VisibleGraph {
        revision,
        graph,
        omitted_states: machine.state_sources().len().saturating_sub(states.len()),
        omitted_transitions,
    }
}

/// Render the bounded machine projection and return source-selection actions.
pub fn show(
    ui: &mut egui::Ui,
    view: &mut ViewState,
    analysis: Option<&Analysis>,
    current_revision: u64,
) -> Option<UiAction> {
    let Some(analysis) = analysis else {
        ui.spinner();
        ui.label("Waiting for the current state-machine source snapshot.");
        return None;
    };
    if analysis.revision != current_revision {
        ui.colored_label(
            egui::Color32::YELLOW,
            "A stale graph result was withheld from the current source revision.",
        );
        return None;
    }
    let machine = match &analysis.result {
        Ok(machine) => machine,
        Err(message) => {
            ui.colored_label(egui::Color32::LIGHT_RED, message);
            return None;
        }
    };
    let revision = machine.source_revision();
    if view
        .graph
        .as_ref()
        .is_none_or(|graph| graph.revision != revision)
    {
        view.graph = Some(build_graph(machine));
        view.selected_state = None;
        view.selected_transition = None;
    }

    ui.heading(format!("State machine: {}", machine.name()));
    ui.label("Graph selection navigates to the exact declaration bytes in the source editor.");
    ui.horizontal(|ui| {
        ui.label("Events (space-separated):");
        ui.add_sized(
            [260.0, 24.0],
            egui::TextEdit::singleline(&mut view.event_sequence)
                .hint_text("coin push")
                .char_limit(1024),
        );
    });
    let events = view.event_sequence.split_whitespace().collect::<Vec<_>>();
    let trace: SimulationTrace = machine.simulate_trace(events);
    view.steps_to_show = view.steps_to_show.min(trace.steps().len());
    ui.add(
        egui::Slider::new(&mut view.steps_to_show, 0..=trace.steps().len()).text("executed steps"),
    );
    if let Some(error) = trace.failure() {
        ui.colored_label(
            egui::Color32::YELLOW,
            format!(
                "Simulation stopped after {} successful step(s): {error}",
                trace.steps().len()
            ),
        );
    } else {
        ui.label(format!(
            "Simulation executed {} step(s); the highlighted prefix is an actual simulator trace.",
            trace.steps().len()
        ));
    }

    // The per-step textual trace behind the "Simulation executed N step(s)"
    // evidence line: the graph marks the executed prefix only with node fills and
    // edge highlights, so the visited states and consumed events are listed here
    // in the machine's own names. Steps past the slider's shown prefix stay
    // visible but weak, and the prefix's current state is named explicitly, so a
    // captured frame can be read without clicking anything.
    if !trace.steps().is_empty() {
        let state_name = |id: &StateId| {
            machine
                .state_sources()
                .get(id.index())
                .map(|state| state.name().to_owned())
                .unwrap_or_else(|| format!("state {}", id.index()))
        };
        egui::ScrollArea::vertical()
            .id_salt("state-machine-trace-steps")
            .max_height(130.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, step) in trace.steps().iter().enumerate() {
                    let line = format!(
                        "step {}: {} on {} -> {}",
                        index + 1,
                        state_name(step.source_state_id()),
                        step.event(),
                        state_name(step.target_state_id()),
                    );
                    if index < view.steps_to_show {
                        ui.label(line);
                    } else {
                        ui.weak(line);
                    }
                }
                if let Some(current) = trace.state_path().get(view.steps_to_show) {
                    ui.label(format!(
                        "At {} after the shown prefix.",
                        state_name(current)
                    ));
                }
            });
    }

    let mut action = None;
    let visible = view
        .graph
        .as_mut()
        .expect("graph was built for this revision");
    let visited = trace
        .state_path()
        .iter()
        .take(view.steps_to_show + 1)
        .cloned()
        .collect::<HashSet<_>>();
    let current = trace.state_path().get(view.steps_to_show).cloned();
    let node_colors = visible
        .graph
        .nodes_iter()
        .map(|(index, node)| {
            let color = match node.payload() {
                GraphNodeId::Initial(_) => egui::Color32::from_rgb(112, 121, 127),
                GraphNodeId::State(id) if current.as_ref() == Some(id) => {
                    egui::Color32::from_rgb(236, 191, 83)
                }
                GraphNodeId::State(id) if visited.contains(id) => {
                    egui::Color32::from_rgb(89, 164, 174)
                }
                GraphNodeId::State(id) if id == machine.initial_state_id() => {
                    egui::Color32::from_rgb(218, 164, 71)
                }
                GraphNodeId::State(_) => egui::Color32::from_rgb(54, 117, 129),
            };
            (index, color)
        })
        .collect::<Vec<_>>();
    for (index, color) in node_colors {
        if let Some(node) = visible.graph.node_mut(index) {
            node.set_color(color);
        }
    }
    let active_transitions = trace
        .steps()
        .iter()
        .take(view.steps_to_show)
        .map(|step| step.transition_id().clone())
        .collect::<HashSet<_>>();
    let selected_edges = visible
        .graph
        .edges_iter()
        .filter_map(|(index, edge)| {
            matches!(edge.payload(), GraphEdgeId::Transition(id)
                if active_transitions.contains(id) || view.selected_transition.as_ref() == Some(id))
            .then_some(index)
        })
        .collect();
    visible.graph.set_selected_edges(selected_edges);

    let graph_height = (ui.available_height() * 0.72).clamp(280.0, 620.0);
    let layout_id = format!("state-machine-{}", revision.value());
    egui::ScrollArea::both()
        .id_salt(("state-machine-graph-scroll", layout_id.clone()))
        .max_height(graph_height)
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2(ui.available_width().max(480.0), graph_height));
            let mut layout: egui_graphs::LayoutStateHierarchical =
                egui_graphs::get_layout_state(ui, Some(layout_id.clone()));
            layout.orientation = egui_graphs::LayoutHierarchicalOrientation::LeftRight;
            layout.row_dist = 150.0;
            layout.col_dist = 100.0;
            egui_graphs::set_layout_state(ui, layout, Some(layout_id.clone()));
            let navigation = egui_graphs::SettingsNavigation::new()
                .with_fit_to_screen_enabled(false)
                .with_zoom_and_pan_enabled(true);
            let styles = egui_graphs::SettingsStyle::new().with_labels_always(false);
            let interactions = egui_graphs::SettingsInteraction::new()
                .with_node_selection_enabled(true)
                .with_edge_selection_enabled(true);
            let response = egui_graphs::GraphView::<
                egui_graphs::LayoutStateHierarchical,
                egui_graphs::LayoutHierarchical,
            >::new()
            .with_id(Some(layout_id))
            .with_navigations(&navigation)
            .with_interactions(&interactions)
            .with_styles(&styles)
            .show(ui, &mut visible.graph);
            for change in response.changes {
                match change {
                    egui_graphs::GraphChange::NodeClicked { node } => {
                        if let Some(graph_node) = visible.graph.node(node) {
                            match graph_node.payload() {
                                GraphNodeId::Initial(clicked_state)
                                    if clicked_state == machine.initial_state_id() =>
                                {
                                    if let Some(span) = machine.initial_declaration_span() {
                                        action = Some(UiAction::SelectSource(span));
                                    }
                                }
                                GraphNodeId::State(id) => {
                                    view.selected_state = Some(id.clone());
                                    view.selected_transition = None;
                                    if let Some(span) = machine
                                        .state_source(id)
                                        .and_then(|state| state.declaration_span())
                                    {
                                        action = Some(UiAction::SelectSource(span));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    egui_graphs::GraphChange::EdgeClicked { edge } => {
                        if let Some(graph_edge) = visible.graph.edge(edge) {
                            match graph_edge.payload() {
                                GraphEdgeId::Initial(clicked_state)
                                    if clicked_state == machine.initial_state_id() =>
                                {
                                    if let Some(span) = machine.initial_declaration_span() {
                                        view.selected_state = None;
                                        view.selected_transition = None;
                                        action = Some(UiAction::SelectSource(span));
                                    }
                                }
                                GraphEdgeId::Transition(id) => {
                                    if let Some(transition) = machine.transition(id) {
                                        view.selected_state = None;
                                        view.selected_transition = Some(id.clone());
                                        view.replacement_event = transition.event().to_owned();
                                        if let Some(span) = transition.declaration_span() {
                                            action = Some(UiAction::SelectSource(span));
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        });

    if visible.omitted_states > 0 || visible.omitted_transitions > 0 {
        ui.colored_label(
            egui::Color32::YELLOW,
            format!(
                "Bounded graph view omitted {} state(s) and {} transition(s); source validation and simulation still use the full machine.",
                visible.omitted_states, visible.omitted_transitions
            ),
        );
    }
    ui.label("Ctrl+wheel zoom | drag empty space to pan | drag nodes to reposition.");

    if let Some(id) = view.selected_state.as_ref() {
        if let Some(state) = machine.state_source(id) {
            ui.label(format!(
                "Selected state {:?} (snapshot {}, declaration bytes {:?})",
                id.index(),
                id.revision().value(),
                state.declaration_span().map(|span| (span.start, span.end))
            ));
        }
    }
    if let Some(id) = view.selected_transition.as_ref() {
        if let Some(transition) = machine.transition(id) {
            ui.label(format!(
                "Selected transition {:?} (snapshot {}, declaration bytes {:?})",
                id.index(),
                id.revision().value(),
                transition
                    .declaration_span()
                    .map(|span| (span.start, span.end))
            ));
            ui.horizontal(|ui| {
                ui.label("Rename event token in source:");
                ui.add_sized(
                    [180.0, 24.0],
                    egui::TextEdit::singleline(&mut view.replacement_event).char_limit(64),
                );
                if ui.button("Apply checked event rename").clicked() {
                    action = Some(UiAction::EditTransitionEvent {
                        id: id.clone(),
                        replacement: view.replacement_event.clone(),
                    });
                }
            });
        }
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysis_and_graph_ids_are_bound_to_the_source_revision() {
        let revision = 71;
        let analysis = analyze(DEFAULT_SOURCE, revision);
        assert_eq!(analysis.revision, revision);
        let machine = analysis.result.expect("default machine validates");
        assert_eq!(machine.source_revision(), SourceRevision::new(revision));

        let visible = build_graph(&machine);
        assert_eq!(visible.revision, SourceRevision::new(revision));
        assert_eq!(visible.graph.node_count(), machine.states().len() + 1);
        assert_eq!(visible.graph.edge_count(), machine.transitions().len() + 1);
        assert!(visible.graph.nodes_iter().any(|(_, node)| {
            matches!(node.payload(), GraphNodeId::State(id) if id == machine.state_sources()[0].id())
        }));
        assert!(visible.graph.edges_iter().any(|(_, edge)| {
            matches!(edge.payload(), GraphEdgeId::Transition(id) if id == machine.transitions()[0].id())
        }));
        assert!(visible.graph.edges_iter().any(|(_, edge)| {
            matches!(edge.payload(), GraphEdgeId::Initial(id) if id == machine.initial_state_id())
        }));
    }

    #[test]
    fn graph_projection_caps_large_snapshots_without_changing_machine_semantics() {
        let mut source = String::from("machine bounded { ");
        for index in 0..=MAX_GRAPH_STATES {
            source.push_str(&format!("state s{index}; "));
        }
        source.push_str("initial s0; }");
        let analysis = analyze(&source, 9);
        let machine = analysis.result.expect("generated machine validates");
        let visible = build_graph(&machine);

        assert_eq!(machine.states().len(), MAX_GRAPH_STATES + 1);
        assert_eq!(visible.graph.node_count(), MAX_GRAPH_STATES + 1);
        assert_eq!(visible.omitted_states, 1);
        assert_eq!(visible.graph.edge_count(), 1);
        assert_eq!(visible.omitted_transitions, 0);

        let mut transition_source =
            String::from("machine transition_bound { state s0; initial s0; ");
        for index in 0..=MAX_GRAPH_TRANSITIONS {
            transition_source.push_str(&format!("transition s0 -> s0 on event{index}; "));
        }
        transition_source.push('}');
        let transition_machine = analyze(&transition_source, 10)
            .result
            .expect("generated transition machine validates");
        let transition_graph = build_graph(&transition_machine);
        assert_eq!(
            transition_machine.transitions().len(),
            MAX_GRAPH_TRANSITIONS + 1
        );
        assert_eq!(
            transition_graph.graph.edge_count(),
            MAX_GRAPH_TRANSITIONS + 1
        );
        assert_eq!(transition_graph.omitted_states, 0);
        assert_eq!(transition_graph.omitted_transitions, 1);
    }

    #[test]
    fn invalid_source_is_not_promoted_to_a_graph_snapshot() {
        let analysis = analyze("machine broken { initial missing; }", 3);
        assert_eq!(analysis.revision, 3);
        assert!(analysis.result.is_err());
    }
}
