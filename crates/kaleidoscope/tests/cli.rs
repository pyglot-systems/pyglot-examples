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

#[cfg(not(feature = "llvm"))]
#[test]
fn jit_mode_is_explicitly_unavailable_without_llvm_feature() {
    let output = run(&["jit", "2 + 3"]);
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("requires the optional 'llvm' feature"));
}

#[cfg(feature = "llvm")]
#[test]
fn jit_command_executes_emitted_ir() {
    let output = run(&["jit", "2 + 3 * 4"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "14");
}

#[cfg(feature = "llvm")]
#[test]
fn jit_does_not_bypass_language_division_by_zero_error() {
    let output = run(&["jit", "1 / 0"]);
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("division by zero"));
}
