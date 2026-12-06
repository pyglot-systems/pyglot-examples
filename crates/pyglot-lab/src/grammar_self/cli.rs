//! Thin filesystem adapter for the preview-only grammar-self rename API.

use std::fs;
use std::process::ExitCode;
use std::sync::Arc;

use super::{GrammarRenameError, GrammarSelfSession};
use crate::recipe::RecipeDocumentSnapshot;

const USAGE: &str = "Usage:\n  pyglot-lab grammar-self rename GRAMMAR.pyglot LEXER.lex OLD_NAME NEW_NAME [--preview]\n\nThe command always prints a checked preview to stdout and never writes either input file.\n";

/// Run the `grammar-self` subcommand; all semantic decisions live in the public API.
pub fn run(arguments: &[String]) -> ExitCode {
    if arguments.is_empty() || arguments == ["--help"] || arguments == ["-h"] {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run_rename(arguments) {
        Ok(preview) => {
            print!("{preview}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("pyglot-lab grammar-self: {error}");
            ExitCode::from(2)
        }
    }
}

fn run_rename(arguments: &[String]) -> Result<String, String> {
    // `--preview` is accepted for explicitness, but every rename is preview-only.
    let arguments = if arguments.last().map(String::as_str) == Some("--preview") {
        &arguments[..arguments.len() - 1]
    } else {
        arguments
    };
    if arguments.len() != 5 || arguments[0] != "rename" {
        return Err(USAGE.trim_end().to_owned());
    }
    let grammar_path = &arguments[1];
    let lexer_path = &arguments[2];
    let grammar_source = fs::read_to_string(grammar_path)
        .map_err(|error| format!("cannot read grammar {}: {error}", grammar_path))?;
    let lexer_source = fs::read_to_string(lexer_path)
        .map_err(|error| format!("cannot read lexer {}: {error}", lexer_path))?;
    let grammar_snapshot =
        RecipeDocumentSnapshot::new(grammar_path.clone(), 0, Arc::<str>::from(grammar_source));
    let lexer_snapshot =
        RecipeDocumentSnapshot::new(lexer_path.clone(), 0, Arc::<str>::from(lexer_source));
    let mut session =
        GrammarSelfSession::new(grammar_snapshot, lexer_snapshot).map_err(format_rename_error)?;
    let preview = session
        .rename_nonterminal(&arguments[3], &arguments[4])
        .map_err(format_rename_error)?;
    Ok(preview.preview_source().to_owned())
}

fn format_rename_error(error: GrammarRenameError) -> String {
    format!("{}: {}", error.code(), error.message())
}
