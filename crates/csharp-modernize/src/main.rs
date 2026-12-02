use std::{
    env, fs,
    io::{self, Read},
    process::ExitCode,
};

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("Usage: csharp-modernize FILE|-\nPass '-' explicitly to read source from stdin.");
        return ExitCode::FAILURE;
    };
    if args.next().is_some() {
        eprintln!("Usage: csharp-modernize FILE|-");
        return ExitCode::FAILURE;
    }
    let source = if path == "-" {
        let mut source = String::new();
        if let Err(error) = io::stdin().read_to_string(&mut source) {
            eprintln!("could not read stdin: {error}");
            return ExitCode::FAILURE;
        }
        source
    } else {
        match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("could not read {path:?}: {error}");
                return ExitCode::FAILURE;
            }
        }
    };
    match csharp_modernize::modernize(&source) {
        Ok(result) => {
            print!("{}", result.source);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("modernization failed: {error}");
            ExitCode::FAILURE
        }
    }
}
