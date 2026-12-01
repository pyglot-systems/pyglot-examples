use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kaleidoscope"))
        .args(args)
        .output()
        .expect("run kaleidoscope CLI")
}

#[test]
fn documented_run_command_prints_the_interpreted_result() {
    let output = run(&["run", "2 + 3 * 4"]);
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "14");
}

#[test]
fn semantic_failures_return_nonzero_and_explain_the_name() {
    let output = run(&["run", "missing"]);
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("unknown variable"));
}
