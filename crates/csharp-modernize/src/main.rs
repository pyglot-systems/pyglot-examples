use std::{
    env, fs,
    io::{self, Read},
    process::ExitCode,
};

use csharp_modernize::{
    CSharpFrontend, LexReport, ParseReport, ParseStatus, SyntaxElement, SyntaxNode,
};

const USAGE: &str = "Usage:\n  csharp-modernize [rewrite] FILE|-\n  csharp-modernize lex FILE|-\n  csharp-modernize parse FILE|-\n  csharp-modernize inspect FILE|-\n\nThe historical one-file rewrite mode is still the default. Pass '-' explicitly to read stdin.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Rewrite,
    Lex,
    Parse,
    Inspect,
}

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let Some((mode, path)) = parse_args(&args) else {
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
            eprintln!("could not build authored C# plans: {error}");
            return ExitCode::FAILURE;
        }
    };

    match mode {
        Mode::Rewrite => {
            print!("{}", frontend.modernize(&source).source);
            ExitCode::SUCCESS
        }
        Mode::Lex => {
            let report = frontend.lex(&source);
            print_lex(&report);
            if report.status == csharp_modernize::LexStatus::Complete {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Mode::Parse => {
            let report = frontend.parse(&source);
            print_parse(&report);
            if report.status == ParseStatus::AcceptedSubset {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Mode::Inspect => {
            let report = frontend.parse(&source);
            print_parse(&report);
            for symbol in frontend.outline_symbols(&report) {
                println!(
                    "symbol {:?} {:?} name={}..{} node={}..{}",
                    symbol.kind,
                    symbol.name,
                    symbol.name_span.start,
                    symbol.name_span.end,
                    symbol.span.start,
                    symbol.span.end
                );
            }
            for range in frontend.folding_ranges(&report) {
                println!(
                    "fold {} {}..{}",
                    range.kind, range.span.start, range.span.end
                );
            }
            for candidate in frontend.modernization_candidates(&report) {
                println!(
                    "candidate {} finding={}..{} edit={}..{} -> {:?} ({})",
                    candidate.code,
                    candidate.finding_span.start,
                    candidate.finding_span.end,
                    candidate.edit.start,
                    candidate.edit.end,
                    candidate.edit.replacement,
                    candidate.rationale
                );
                for capture in candidate.captures {
                    println!(
                        "  capture {} {}..{}",
                        capture.name, capture.span.start, capture.span.end
                    );
                }
            }
            if report.status == ParseStatus::AcceptedSubset {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

fn parse_args(args: &[String]) -> Option<(Mode, &str)> {
    match args {
        [path] if path != "--help" && path != "-h" => Some((Mode::Rewrite, path)),
        [command, path] => {
            let mode = match command.as_str() {
                "rewrite" => Mode::Rewrite,
                "lex" => Mode::Lex,
                "parse" => Mode::Parse,
                "inspect" => Mode::Inspect,
                _ => return None,
            };
            Some((mode, path))
        }
        _ => None,
    }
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

fn print_lex(report: &LexReport<'_>) {
    println!("lex-status: {:?}", report.status);
    for token in &report.tokens {
        println!(
            "token {:<27} {:>6}..{:<6} {:?} {:?}",
            token.terminal, token.span.start, token.span.end, token.class, token.lexeme
        );
    }
    for issue in &report.coverage_issues {
        println!(
            "coverage {} {:?} {:?}",
            issue.code.as_str(),
            issue.kind,
            issue.span
        );
    }
    for diagnostic in &report.diagnostics {
        println!(
            "diagnostic {} {:?} {:?} {:?}",
            diagnostic.code.as_str(),
            diagnostic.outcome,
            diagnostic.span,
            diagnostic.message
        );
    }
}

fn print_parse(report: &ParseReport<'_>) {
    println!("parse-status: {:?}", report.status);
    if let Some(root) = &report.root {
        print_node(report, root, 0);
    }
    for issue in &report.coverage_issues {
        println!(
            "coverage {} {:?} {:?}",
            issue.code.as_str(),
            issue.kind,
            issue.span
        );
    }
    for diagnostic in &report.diagnostics {
        println!(
            "diagnostic {} {:?} {:?} expected={:?}: {}",
            diagnostic.code.as_str(),
            diagnostic.outcome,
            diagnostic.span,
            diagnostic.expected_terminals,
            diagnostic.message
        );
    }
}

fn print_node(report: &ParseReport<'_>, node: &SyntaxNode, depth: usize) {
    let indent = "  ".repeat(depth);
    println!("{indent}component {} {:?}", node.kind, node.span);
    for child in &node.children {
        match child {
            SyntaxElement::Node(child) => print_node(report, child, depth + 1),
            SyntaxElement::Token(index) => {
                if let Some(token) = report.lex.tokens.get(*index) {
                    println!(
                        "{}  token {} {:?} {:?}",
                        indent, token.terminal, token.span, token.lexeme
                    );
                }
            }
        }
    }
}
