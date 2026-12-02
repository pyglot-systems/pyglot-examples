use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn fixture(relative: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(relative)
        .to_string_lossy()
        .into_owned()
}

fn run(arguments: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_state-machine-dsl"))
        .args(arguments)
        .output()
        .expect("run state-machine-dsl CLI")
}

struct TempOutput(PathBuf);

impl TempOutput {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("state-machine-dsl-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).expect("create unique test output directory");
        Self(path)
    }
}

impl Drop for TempOutput {
    fn drop(&mut self) {
        // This path is created exclusively by this test helper under the system
        // temporary directory; removing it cannot affect repository fixtures.
        fs::remove_dir_all(&self.0).expect("remove test-owned output directory");
    }
}

#[test]
fn validate_and_simulate_use_the_initial_state_and_ordered_events() {
    let input = fixture("valid/turnstile.sm");
    let validated = run(&["validate".into(), input.clone()]);
    assert!(
        validated.status.success(),
        "{}",
        String::from_utf8_lossy(&validated.stderr)
    );
    assert_eq!(
        String::from_utf8(validated.stdout).unwrap(),
        "valid machine \"turnstile\": 2 states, 2 transitions; initial \"locked\"\n"
    );

    let simulated = run(&[
        "simulate".into(),
        input,
        "--event".into(),
        "coin".into(),
        "--event".into(),
        "push".into(),
    ]);
    assert!(
        simulated.status.success(),
        "{}",
        String::from_utf8_lossy(&simulated.stderr)
    );
    assert_eq!(
        String::from_utf8(simulated.stdout).unwrap(),
        "start: locked\ncoin -> unlocked\npush -> locked\n"
    );
}

#[test]
fn unsupported_simulation_tokens_report_state_step_and_expected_events() {
    let output = run(&[
        "simulate".into(),
        fixture("valid/turnstile.sm"),
        "--event".into(),
        "push".into(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr
        .contains("unsupported token \"push\" from state \"locked\" at step 1; supported: [coin]"));
}

#[test]
fn each_invalid_fixture_has_a_layer_specific_diagnostic() {
    let cases = [
        ("duplicate-state.sm", "duplicate state \"idle\""),
        (
            "duplicate-transition.sm",
            "duplicate transition \"locked\" --coin--> \"unlocked\"",
        ),
        (
            "conflicting-transition.sm",
            "targets both \"unlocked\" and \"locked\"",
        ),
        ("unknown-source.sm", "transition source state \"ghost\""),
        ("unknown-target.sm", "transition target state \"missing\""),
        (
            "unknown-initial.sm",
            "initial state \"ghost\" is not declared",
        ),
        (
            "missing-initial.sm",
            "machine must declare one initial state",
        ),
        ("multiple-initial.sm", "machine declares 2 initial states"),
        ("invalid-syntax.sm", "syntax error"),
        ("unsupported-token.sm", "unsupported token \"@\" at bytes"),
    ];

    for (name, expected) in cases {
        let output = run(&["validate".into(), fixture(&format!("invalid/{name}"))]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "fixture {name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "fixture {name} did not report {expected:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn graph_command_writes_deterministic_dot_and_mermaid_goldens() {
    let output_dir = TempOutput::new();
    let output = run(&[
        "graph".into(),
        fixture("valid/turnstile.sm"),
        "--out-dir".into(),
        output_dir.0.to_string_lossy().into_owned(),
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let dot = fs::read_to_string(output_dir.0.join("state-machine.dot")).unwrap();
    let mermaid = fs::read_to_string(output_dir.0.join("state-machine.mmd")).unwrap();
    assert_eq!(dot, include_str!("../fixtures/golden/turnstile.dot"));
    assert_eq!(mermaid, include_str!("../fixtures/golden/turnstile.mmd"));
}
