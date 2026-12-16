use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kaleidoscope"))
        .args(args)
        .output()
        .expect("run kaleidoscope CLI")
}

fn run_stdin_mode(mode: &str, input: &str) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kaleidoscope"))
        .arg(mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start Kaleidoscope session");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(input.as_bytes())
        .expect("write session input");
    child
        .wait_with_output()
        .expect("wait for Kaleidoscope session")
}

fn run_repl(input: &str) -> std::process::Output {
    run_stdin_mode("repl", input)
}

#[cfg(feature = "llvm")]
fn run_jit_repl(input: &str) -> std::process::Output {
    run_stdin_mode("jit-repl", input)
}

#[test]
fn documented_run_command_prints_the_interpreted_result() {
    let output = run(&["run", "2 + 3 * 4"]);
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "14");
}

#[test]
fn control_flow_expression_runs_through_the_generated_frontend() {
    let output = run(&["run", "if 0 then 1 else 2"]);
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "2");
}

#[test]
fn repl_retains_definitions_and_executes_declared_host_externals() {
    let output = run_repl("def add(lhs, rhs) lhs + rhs\nadd(2, 3 * 4)\nextern sin(x)\nsin(0)\n");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "defined function \"add\"\n14\ndeclared external \"sin\"\n0\n"
    );
}

#[test]
fn repl_executes_for_loops_with_default_explicit_and_shadowed_indices() {
    let output = run_repl(
        "extern putchard(x)\nfor i = 0, i < 0 in putchard(49)\nfor i = 0, i < 3 in putchard(48 + i)\nfor i = 0, i < 5, 2 in putchard(48 + i)\nfor i = 3, 0 < i, -1 in putchard(48 + i)\nfor i = 0, i < 2 in for i = 0, i < 2 in putchard(48 + i)\ndef emit(n) for i = 0, i < n in putchard(48 + i)\nemit(3)\n",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "declared external \"putchard\"\n10\n0120\n0240\n3210\n01010\ndefined function \"emit\"\n0120\n"
    );
}

#[test]
fn repl_supports_scoped_variables_and_mutable_function_parameters() {
    let output = run_repl(
        "def bump(n) n = n + 1\nbump(4)\nvar x = 0, y = 0 in (x = y = 5) + x + y\nvar x, y = x + 2 in x + y\nvar x = 1 in (var x = 2 in x) + x\nvar i = 9 in for i = 0, i < 2 in i = i + 1\n",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "defined function \"bump\"\n5\n15\n2\n3\n0\n"
    );
}

#[test]
fn repl_rejects_unknown_assignment_target_before_rhs_side_effects() {
    let output = run_repl("extern putchard(x)\nmissing = putchard(65)\n");
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("unknown variable \"missing\""));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "declared external \"putchard\"\n"
    );
}

#[test]
fn repl_scoped_variables_do_not_persist_between_top_level_items() {
    let output = run_repl("var local = 7 in local\nlocal\n");
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("unknown variable \"local\""));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "7\n");
}

#[test]
fn repl_rejects_invalid_putchard_calls_without_output() {
    let output = run_repl(
        "extern putchard(x)\nputchard(65, 66)\nputchard(65.5)\nputchard(128)\nputchard(1e308 * 1e308 - 1e308 * 1e308)\nputchard(65)\n",
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("expects 1 argument(s), got 2"));
    assert_eq!(
        stderr
            .matches("putchard expects an ASCII integer code")
            .count(),
        3
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "declared external \"putchard\"\nA0\n"
    );
}

#[test]
fn repl_ignores_blank_and_comment_only_lines() {
    let output = run_repl("# comment\n  # indented comment\n\n2 + 3 # trailing comment\n");
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "5\n");
    assert!(String::from_utf8(output.stderr).unwrap().is_empty());
}

#[test]
fn repl_reports_syntax_errors_and_continues_the_session() {
    let output = run_repl("2 +\n3 + 4\n");
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr).unwrap().contains("syntax"));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "7\n");
}

#[test]
fn repl_reports_bad_calls_and_continues_the_session() {
    let output = run_repl("def add(x, y) x + y\nadd(1)\nadd(2, 3)\n");
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("expects 2 argument(s), got 1"));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "defined function \"add\"\n5\n"
    );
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
fn compiled_modes_are_explicitly_unavailable_without_llvm_feature() {
    let output = run(&["jit", "2 + 3"]);
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("requires the optional 'llvm' feature"));

    let repl = run(&["jit-repl"]);
    assert!(!repl.status.success());
    assert!(String::from_utf8(repl.stderr)
        .unwrap()
        .contains("compiled REPL requires the optional 'llvm' feature"));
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
fn jit_repl_compiles_user_functions_calls_recursion_and_control_flow() {
    let output = run_jit_repl(
        "def alpha(x) zeta(x)\ndef factorial(n) if n < 2 then 1 else n * factorial(n - 1)\ndef repeat(n) for i = 0, i < n in alpha(i)\ndef zeta(x) if x < 0 then -x else x + 1\nalpha(-3)\nfactorial(6)\nrepeat(3)\n",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "defined function \"alpha\"\ndefined function \"factorial\"\ndefined function \"repeat\"\ndefined function \"zeta\"\n3\n720\n0\n"
    );
}

#[cfg(feature = "llvm")]
#[test]
fn jit_repl_checks_semantics_before_execution_and_keeps_session_live() {
    let output = run_jit_repl(
        "def add(x, y) x + y\nadd(1)\nmissing(1 / 0)\nextern putchard(x)\nputchard(65)\n5\n",
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("expects 2 argument(s), got 1"), "{stderr}");
    assert!(stderr.contains("unknown function \"missing\""), "{stderr}");
    assert!(
        stderr.contains("external function \"putchard\" has no LLVM binding"),
        "{stderr}"
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "defined function \"add\"\ndeclared external \"putchard\"\n5\n"
    );
}

#[cfg(feature = "llvm")]
#[test]
fn jit_executes_post_test_for_loops() {
    let output = run(&["jit", "for i = 0, i < 3 in i"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "0");
}

#[cfg(feature = "llvm")]
#[test]
fn jit_rejects_mutable_variables_before_reference_evaluation() {
    let output = run(&["jit", "var x = 0 in x = 1 / 0"]);
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("LLVM lowering for var/in is not implemented"));
}

#[cfg(feature = "llvm")]
#[test]
fn jit_executes_only_the_selected_conditional_branch() {
    let output = run(&["jit", "if 1 then 5 else 1 / 0"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "5");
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
