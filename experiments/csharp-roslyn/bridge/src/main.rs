use std::{
    env, fs,
    io::{self, Read},
    process::ExitCode,
};

use csharp_modernize::{CSharpFrontend, RoslynAdapter};

const USAGE: &str = "Usage: csharp-roslyn-bridge FILE|-";

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let Some(path) = args.first().filter(|_| args.len() == 1) else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    let source = match read_source(path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let frontend = match CSharpFrontend::new() {
        Ok(frontend) => frontend,
        Err(error) => {
            eprintln!("could not build the shared C# frontend: {error}");
            return ExitCode::FAILURE;
        }
    };
    let report = frontend.parse(&source);
    let input = match RoslynAdapter::from_report(&report) {
        Ok(input) => input,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    println!("{}", input.to_json());
    ExitCode::SUCCESS
}

fn read_source(path: &str) -> Result<String, String> {
    if path == "-" {
        let mut source = String::new();
        io::stdin()
            .read_to_string(&mut source)
            .map_err(|error| format!("could not read stdin: {error}"))?;
        Ok(source)
    } else {
        fs::read_to_string(path).map_err(|error| format!("could not read {path:?}: {error}"))
    }
}
