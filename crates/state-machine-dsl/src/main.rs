use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use state_machine_dsl::{parse_source, render_dot, render_mermaid, validate, StateMachine};

const USAGE: &str = "Usage:\n  state-machine-dsl validate FILE\n  state-machine-dsl simulate FILE [--event TOKEN]...\n  state-machine-dsl graph FILE --out-dir DIRECTORY\n";

#[derive(Debug)]
struct CliError {
    code: u8,
    message: String,
}

impl CliError {
    // Exit status separates "invoked wrong" from "the input is wrong" so a
    // script wrapping this tool can tell a broken pipeline from a broken file.
    fn usage(message: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: format!("{}\n{USAGE}", message.into()),
        }
    }

    fn input(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
        }
    }
}

// All three commands load through here, so validate, simulate and graph can
// never disagree about what counts as a valid machine: a file that renders also
// passed the same structural extraction and semantic validation.
fn load_machine(path: &str) -> Result<StateMachine, CliError> {
    let source = fs::read_to_string(path)
        .map_err(|error| CliError::input(format!("{path}: cannot read UTF-8 input: {error}")))?;
    let spec =
        parse_source(&source).map_err(|error| CliError::input(format!("{path}: {error}")))?;
    validate(&spec).map_err(|issues| {
        let details = issues
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        CliError::input(format!("{path}: semantic validation failed:\n{details}"))
    })
}

fn run() -> Result<(), CliError> {
    let mut args = env::args().skip(1);
    let Some(command) = args.next() else {
        return Err(CliError::usage("missing command"));
    };
    let Some(path) = args.next() else {
        return Err(CliError::usage("missing input file"));
    };

    match command.as_str() {
        "validate" => {
            if args.next().is_some() {
                return Err(CliError::usage("validate accepts exactly one input file"));
            }
            let machine = load_machine(&path)?;
            println!(
                "valid machine {:?}: {} states, {} transitions; initial {:?}",
                machine.name(),
                machine.states().len(),
                machine.transitions().len(),
                machine.initial()
            );
        }
        "simulate" => {
            let mut events = Vec::new();
            while let Some(argument) = args.next() {
                if argument != "--event" {
                    return Err(CliError::usage(format!(
                        "unexpected simulation argument {argument:?}"
                    )));
                }
                let Some(event) = args.next() else {
                    return Err(CliError::usage("--event requires a token"));
                };
                events.push(event);
            }

            let machine = load_machine(&path)?;
            let path = machine
                .simulate(&events)
                .map_err(|error| CliError::input(error.to_string()))?;
            // A simulated path always starts with the initial state, even for an
            // empty event list, so the head is safe to read and pairs with the
            // events by offset rather than by lookup.
            println!("start: {}", path[0]);
            for (event, state) in events.iter().zip(path.iter().skip(1)) {
                println!("{event} -> {state}");
            }
        }
        "graph" => {
            let Some(flag) = args.next() else {
                return Err(CliError::usage("graph requires --out-dir DIRECTORY"));
            };
            if flag != "--out-dir" {
                return Err(CliError::usage(format!(
                    "unexpected graph argument {flag:?}"
                )));
            }
            let Some(directory) = args.next() else {
                return Err(CliError::usage("--out-dir requires a directory"));
            };
            if args.next().is_some() {
                return Err(CliError::usage("graph accepts one output directory"));
            }

            let machine = load_machine(&path)?;
            let directory = PathBuf::from(directory);
            fs::create_dir_all(&directory).map_err(|error| {
                CliError::input(format!(
                    "{}: cannot create output directory: {error}",
                    directory.display()
                ))
            })?;
            let dot_path = directory.join("state-machine.dot");
            let mermaid_path = directory.join("state-machine.mmd");
            fs::write(&dot_path, render_dot(&machine)).map_err(|error| {
                CliError::input(format!(
                    "{}: cannot write DOT output: {error}",
                    dot_path.display()
                ))
            })?;
            fs::write(&mermaid_path, render_mermaid(&machine)).map_err(|error| {
                CliError::input(format!(
                    "{}: cannot write Mermaid output: {error}",
                    mermaid_path.display()
                ))
            })?;
            println!("wrote {}", dot_path.display());
            println!("wrote {}", mermaid_path.display());
        }
        _ => return Err(CliError::usage(format!("unknown command {command:?}"))),
    }

    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {}", error.message);
            ExitCode::from(error.code)
        }
    }
}
