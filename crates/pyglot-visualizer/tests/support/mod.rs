//! Test-only runner for the built visualizer binary, shared by the crate's
//! integration targets (`startup_cli.rs`, `startup_demo_cli.rs`) so the invocation
//! boilerplate lives once. `CARGO_BIN_EXE_pyglot-visualizer` is set by cargo for
//! integration tests of a bin package; every helper here returns the finished
//! `Output` and never waits on the GUI: paths that would open a window are either
//! refused before window creation by the startup contract, or are gated by the
//! caller on `headless`, which no test may skip past.
#![allow(dead_code)] // each target uses the part of this module it needs

use std::ffi::OsStr;
use std::process::Command;

/// Every message the binary writes outside `--help` starts with this prefix,
/// warnings included (`pyglot-visualizer: warning: …`), so a test can tell the
/// binary's own lines from the windowing layer's.
pub const PREFIX: &str = "pyglot-visualizer: ";

/// The windowing layer's own refusal when no display server is reachable. A
/// startup whose options were fully accepted reaches exactly this line headless;
/// finding it is the proof that argument parsing, file reading and state judging
/// all passed, without a window ever existing.
pub const WINDOWING_LINE: &str = "neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set.";

/// Whether this process is in the headless environment the windowing refusal
/// proves. A test that runs the binary past option acceptance must return early
/// when this is false: on a machine with a display the same invocation opens the
/// GUI, which no test may do.
pub fn headless() -> bool {
    ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .iter()
        .all(|variable| std::env::var_os(variable).is_none())
}

pub fn run(arguments: &[&OsStr]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pyglot-visualizer"))
        .args(arguments)
        .output()
        .expect("the visualizer binary runs")
}

pub fn owned<'a>(arguments: &[&'a str]) -> Vec<&'a OsStr> {
    arguments
        .iter()
        .map(|argument| OsStr::new(*argument))
        .collect()
}

pub fn stderr(output: &std::process::Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("every stderr message of the binary is UTF-8")
}
