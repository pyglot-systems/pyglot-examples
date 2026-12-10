//! Executable evidence for the startup demonstrations in
//! `crates/pyglot-visualizer/README.md`: the state numbers the README names for the
//! `--state` demos, and the ranges it prints in its refusals, are pinned here against
//! the same checked-in grammar the demos pass on the command line.
//!
//! The shape test is a property of the pilot this grammar generates at the pinned
//! Pyglot revision, not of any demo fixture: the README quotes numbers it cannot
//! verify on every reader's machine, so the test makes "the README says" mean
//! "the pinned pilot measures" for exactly this checkout. When the grammar text or
//! the dependency pin moves, this test is the failure that tells the reader which
//! README sentence has to move with it.

mod support;

use pyglot::parser::ParserPlan;
use support::{headless, owned, run, stderr, WINDOWING_LINE};

/// The very grammar the README's `--state` demos pass to `--grammar`, by absolute
/// path so the run does not depend on the working directory cargo starts tests in,
/// and as text so the shape test judges the same bytes the binary reads.
const JSON_GRAMMAR_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../pyglot-lab/grammars/json.pyglot"
);
const JSON_GRAMMAR: &str = include_str!("../../pyglot-lab/grammars/json.pyglot");

/// The ranges the README states in prose — `m0 to m48` for the JSON demo grammar,
/// `m0 to m8` for the default parentheses grammar — are the ranges the binary
/// itself reports for a state outside them. These refusals end the process before
/// the windowing layer, so the case is safe on any machine.
#[test]
fn the_documented_state_ranges_are_the_ranges_the_binary_reports() {
    let json = run(&owned(&["--state", "49", "--grammar", JSON_GRAMMAR_PATH]));
    assert_eq!(json.status.code(), Some(1));
    assert!(
        stderr(&json).starts_with(
            "pyglot-visualizer: --state 49 is not a pilot state; the states this definition generates are m0 to m48\n"
        ),
        "{}",
        stderr(&json)
    );
    let parentheses = run(&owned(&["--state", "9"]));
    assert_eq!(parentheses.status.code(), Some(1));
    assert!(
        stderr(&parentheses).starts_with(
            "pyglot-visualizer: --state 9 is not a pilot state; the states this definition generates are m0 to m8\n"
        ),
        "{}",
        stderr(&parentheses)
    );
}

/// The README's two `--state` demo numbers are inside those ranges: an accepted
/// state produces no message of the binary's own and reaches the windowing layer,
/// which is the farthest a headless run can go and still prove the number was
/// judged and applied. Gated on the headless environment because the same
/// invocation opens the GUI on a machine with a display.
#[test]
fn the_documented_states_are_accepted_and_reach_the_window_layer() {
    if !headless() {
        return;
    }
    for state in ["14", "34", "4"] {
        let output = run(&owned(&["--state", state, "--grammar", JSON_GRAMMAR_PATH]));
        assert_eq!(output.status.code(), Some(1), "state {state}");
        assert!(output.stdout.is_empty(), "state {state}");
        let errors = stderr(&output);
        assert!(errors.contains(WINDOWING_LINE), "state {state}: {errors}");
        // The windowing refusal is printed with the binary's own prefix, so the
        // prefix cannot distinguish a complaint from the reached window; what proves
        // the state was accepted is the absence of a warning and of any refusal.
        // (The winit line carries an absolute registry path, so it is not pinned.)
        assert!(
            !errors.contains("warning:") && !errors.contains("is not a pilot state"),
            "an accepted state must neither warn nor be refused, got: {errors}"
        );
    }
}

/// The claim behind the README's `--state 14` demo, measured from the pinned
/// grammar rather than asserted in prose: 49 states `m0` to `m48`; by π entries
/// across a state's candidates, `m14` and `m34` are exactly the widest at nine,
/// each carrying five candidates; by candidates alone the maximum is five, shared
/// with `m4`, which carries only eight π entries. Those two readings are why the
/// README spells its units out instead of saying "widest" bare.
#[test]
fn the_demo_state_carries_the_documented_shape() {
    let plan = ParserPlan::build(JSON_GRAMMAR).expect("the README's grammar builds");
    let inspection = plan.inspect();
    let states = &inspection.states;
    assert_eq!(states.len(), 49, "the JSON pilot's state count moved");
    let candidates_of = |index: usize| -> usize {
        states
            .iter()
            .find(|state| state.index == index)
            .unwrap_or_else(|| panic!("the pilot contains m{index}"))
            .candidates
            .len()
    };
    let entries_of = |index: usize| -> usize {
        states
            .iter()
            .find(|state| state.index == index)
            .unwrap_or_else(|| panic!("the pilot contains m{index}"))
            .candidates
            .iter()
            .map(|candidate| candidate.lookahead.len())
            .sum()
    };
    let widest_by_entries: Vec<usize> = (0..49).filter(|index| entries_of(*index) == 9).collect();
    let widest_by_candidates: Vec<usize> =
        (0..49).filter(|index| candidates_of(*index) == 5).collect();
    assert_eq!(widest_by_entries, vec![14, 34]);
    assert_eq!(widest_by_candidates, vec![4, 14, 34]);
    assert_eq!(candidates_of(14), 5);
    assert_eq!(
        entries_of(4),
        8,
        "m4 ties the candidate maximum but not the π one"
    );
}
