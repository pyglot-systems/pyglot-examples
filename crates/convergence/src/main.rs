//! Reports whether a public EBNF source can be turned into a deterministic
//! ELR(1) plan, without evaluating any input.
//!
//! The distinction that matters for users of this tool is that a reported
//! conflict is a *completed* analysis: generation proved the authored grammar
//! ambiguous for the parser class and handed back diagnostics naming the
//! offending lookahead. A non-zero exit then means "this grammar is not
//! accepted by the generator", not "the check broke". Anything else is a genuine
//! preparation failure and is reported separately.

use std::fs;
use std::io::{self, Read};
use std::process::ExitCode;

use pyglot::parser::{ParserBuildError, ParserConflict, ParserConflictKind, ParserPlan};

fn read_grammar() -> Result<String, String> {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    match arguments.as_slice() {
        [] => {
            let mut source = String::new();
            io::stdin()
                .read_to_string(&mut source)
                .map_err(|error| format!("could not read grammar from stdin: {error}"))?;
            Ok(source)
        }
        [path] => fs::read_to_string(path)
            .map_err(|error| format!("could not read grammar file {path:?}: {error}")),
        _ => Err("usage: convergence [GRAMMAR_FILE] (or provide grammar text on stdin)".into()),
    }
}

/// Renders one conflict in the words an author can act on.
///
/// The participating symbol is optional because not every conflict class is
/// attributable to a single lookahead symbol; printing a placeholder instead of
/// omitting the field keeps each line comparable while making clear that the
/// absence is a limitation of the report, not a claim that no symbol is
/// involved.
fn describe_conflict(conflict: &ParserConflict) -> String {
    let category = match conflict.kind {
        ParserConflictKind::ShiftReduce => "shift/reduce",
        ParserConflictKind::ReduceReduce => "reduce/reduce",
        ParserConflictKind::Convergence => "convergence",
    };
    let symbol = conflict
        .symbol
        .as_deref()
        .map(|name| format!("{name:?}"))
        .unwrap_or_else(|| "(not exposed)".to_owned());
    format!(
        "{category}: lookahead {:?}, symbol {symbol}, {} participant(s)",
        conflict.lookahead, conflict.participant_count
    )
}

/// Reports whether public EBNF source can produce a deterministic ELR(1) plan.
/// A diagnosed conflict is a completed check, but the grammar itself is rejected.
fn check_grammar(source: &str) -> Result<bool, String> {
    match ParserPlan::build(source) {
        Ok(_) => {
            println!("ELR(1) parser generation: ready");
            Ok(true)
        }
        Err(ParserBuildError::Conflict { diagnostics }) => {
            println!(
                "ELR(1) parser generation: rejected with {} conflict diagnostic(s)",
                diagnostics.len()
            );
            for diagnostic in &diagnostics {
                println!("  {}", describe_conflict(diagnostic));
            }
            Ok(false)
        }
        Err(error) => Err(format!("grammar could not be compiled: {error:?}")),
    }
}

fn main() -> ExitCode {
    let source = match read_grammar() {
        Ok(source) => source,
        Err(error) => {
            eprintln!("convergence: {error}");
            return ExitCode::FAILURE;
        }
    };
    match check_grammar(&source) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("convergence: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use pyglot::parser::ParserPlan;

    #[test]
    fn checked_in_assignment_grammar_builds() {
        let source = include_str!("../fixtures/assignment.pyglot");
        assert!(ParserPlan::build(source).is_ok());
    }
}
