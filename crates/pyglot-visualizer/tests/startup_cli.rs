//! Executable evidence for the visualizer's startup contract at the process
//! boundary, in the `crates/quickstart/tests/quickstart_cli.rs` idiom: drive the
//! built binary and assert its exact output.
//!
//! The workbench's own tests drive `parse_args` as a function. These tests pin what
//! the binary itself owes a caller: usage on stdout with exit 0, exactly one
//! `pyglot-visualizer: `-prefixed line on stderr with exit 1 for every startup
//! error, and never a panic — including for an argument the process cannot decode
//! as UTF-8, which `std::env::args` would turn into a panic and exit 101 before
//! `parse_args` ever runs. Every invocation here either ends before the windowing
//! layer or is gated on a headless environment, so no test can open the GUI.

use std::ffi::OsStr;
use std::process::Command;

/// The compiled-in usage text, taken from its owner rather than restated.
/// `USAGE` is a plain multiline literal with no escape sequences and no quotation
/// marks, so the source slice between its delimiters is the string's value; the
/// test asserts exactly that extraction.
const MAIN_SOURCE: &str = include_str!("../src/main.rs");
const USAGE_MARKER: &str = "const USAGE: &str = \"";
const PREFIX: &str = "pyglot-visualizer: ";

fn usage() -> String {
    let start = MAIN_SOURCE
        .find(USAGE_MARKER)
        .expect("main.rs defines the USAGE constant");
    let body = &MAIN_SOURCE[start + USAGE_MARKER.len()..];
    let end = body
        .find("\n\";\n")
        .expect("the USAGE constant is terminated");
    // The literal's last line ends the usage text with its own newline, which the
    // closing delimiter follows; the value keeps that newline.
    let text = &body[..=end];
    assert!(
        !text.contains('\\') && !text.contains('"'),
        "the USAGE extraction assumes a literal without escapes or quotes"
    );
    text.to_owned()
}

fn run(arguments: &[&OsStr]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pyglot-visualizer"))
        .args(arguments)
        .output()
        .expect("the visualizer binary runs")
}

fn owned<'a>(arguments: &[&'a str]) -> Vec<&'a OsStr> {
    arguments
        .iter()
        .map(|argument| OsStr::new(*argument))
        .collect()
}

#[test]
fn help_prints_the_usage_text_on_stdout_and_exits_zero() {
    let output = run(&owned(&["--help"]));
    assert!(
        output.status.success(),
        "--help exited with {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).expect("--help is UTF-8"),
        usage()
    );
    assert!(output.stderr.is_empty(), "--help writes nothing to stderr");
}

#[test]
fn startup_errors_are_one_prefixed_line_on_stderr_and_exit_one() {
    for arguments in [
        &["--nope"][..],
        &["--grammar"][..],
        &["--state", "m3"][..],
        &["--state", "999999"][..],
        &["--size", "1600X900"][..],
    ] {
        let output = run(&owned(arguments));
        assert_eq!(output.status.code(), Some(1), "{arguments:?}");
        assert!(
            output.stdout.is_empty(),
            "{arguments:?} prints usage only for --help"
        );
        let stderr = String::from_utf8(output.stderr.clone()).expect("errors are UTF-8");
        let expected = match arguments {
            ["--nope"] => "unknown option \"--nope\"".to_owned(),
            ["--grammar"] => "missing value for --grammar".to_owned(),
            ["--state", "m3"] => {
                "--state expects a non-negative pilot state number, for example --state 14"
                    .to_owned()
            }
            ["--state", "999999"] => concat!(
                "--state 999999 is not a pilot state; the states this definition ",
                "generates are m0 to m8"
            )
            .to_owned(),
            ["--size", "1600X900"] => {
                "--size expects WxH with positive integers, for example --size 1600x900".to_owned()
            }
            _ => unreachable!("the loop lists every case"),
        };
        assert_eq!(stderr, format!("{PREFIX}{expected}\n"), "{arguments:?}");
    }
}

/// A non-UTF-8 argument is an ordinary startup error, not a panic: the contract is
/// exit 1 with one prefixed line, where `std::env::args` would have given exit 101
/// with a panic backtrace note. The rendering keeps the argument findable by
/// replacing the invalid byte with the Unicode replacement character.
#[cfg(unix)]
#[test]
fn a_non_utf8_argument_is_an_error_rather_than_a_panic() {
    use std::os::unix::ffi::OsStrExt;
    let raw = OsStr::from_bytes(b"bad\xffname.pyglot");
    let output = run(&[OsStr::new("--grammar"), raw]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr.clone()).expect("errors are UTF-8");
    assert_eq!(
        stderr,
        format!(
            "{PREFIX}arguments must be valid UTF-8; {} is not\n",
            String::from_utf8_lossy(raw.as_bytes())
        )
    );
}

/// An option this startup cannot use reports itself on stderr, and the exit status
/// stays whatever the run itself earned — here the headless windowing failure, the
/// proof that parsing succeeded and only the window layer was reached. On a machine
/// with a display this invocation would open the GUI, which a test must never do,
/// so the case is gated on the environment; the warning text itself is asserted
/// unit-level in `main.rs`.
#[test]
fn an_ignored_state_warns_once_on_stderr_before_the_window_layer() {
    if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return;
    }
    let output = run(&owned(&["--pane", "tokens", "--state", "4000"]));
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr.clone()).expect("warnings are UTF-8");
    let warning = format!(
        "{PREFIX}warning: --state 4000 was ignored: a startup that opens the tokens pane selects no pilot state\n"
    );
    assert!(
        stderr.starts_with(&warning) && stderr.len() > warning.len(),
        "expected exactly the warning line followed by the windowing layer's own error, got: {stderr}"
    );
    assert_eq!(stderr.matches("warning:").count(), 1, "{stderr}");
}
