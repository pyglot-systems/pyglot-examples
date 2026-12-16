//! Quickstart step 3: author the language in files, keep the same program shape.
//!
//! The two blocks from `scan_and_parse.rs` move into `language/json-like.pyglot`
//! and `language/json-like.lex`. Nothing else about the workflow changes:
//! `include_str!` yields the same authored text, so the same frontends, the same
//! lowering and the same validated plans result. `include_str!` is a compile-time
//! *text* inclusion — it is not a precompiled artifact, and this binary still
//! generates at application startup. The generator-free deployment route is a
//! separate concern: the core repository's `examples/runtime-artifact` pair
//! measures a build-time producer against a consumer that links only the runtime.
//!
//! Building the plans once and scanning many inputs is the point of this step:
//! plan generation is the expensive phase, and nothing about it depends on the
//! input. Each rejected input is reported with the failure category, the UTF-8
//! byte span the scanner located, and the terminals the parser was prepared to
//! accept there. `ParseFailure` carries no `Display` implementation, so the
//! application formats the fields it actually wants to show. Two of the inputs
//! differ only in whether their key is ASCII, which locates the same offending
//! token at byte offsets one apart: the byte-offset contract is pinned by the
//! asserted stdout, not by prose.

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan};
use pyglot::parser::{ParseFailure, ParserPlan};
use pyglot::syntax::lexer as lexer_source;

const GRAMMAR: &str = include_str!("../../language/json-like.pyglot");
const LEXER: &str = include_str!("../../language/json-like.lex");

/// Reports one input as accepted, or as a rejection with its located evidence.
fn report(parser: &ParserPlan, scanner: &GlobalScannerPlan, input: &str) {
    let mut tokens = GlobalScanner::new(input, scanner);
    match parser.parse(&mut tokens) {
        Ok(()) => println!("accepted {input}"),
        Err(failure) => println!("rejected {input}: {}", describe(&failure)),
    }
}

fn describe(failure: &ParseFailure) -> String {
    match failure.span {
        Some(span) => format!(
            "{:?} at bytes {}..{}; expected {:?}",
            failure.kind, span.start, span.end, failure.expected
        ),
        None => format!("{:?}; expected {:?}", failure.kind, failure.expected),
    }
}

fn main() {
    let parser = ParserPlan::build(GRAMMAR).expect("grammar compiles");
    let spec = lexer_source::parse(LEXER).expect("lexer source compiles");
    let scanner = GlobalScannerPlan::build_default(&spec).expect("scanner compiles");

    for input in [
        r#"{"a": 1, "b": 2}"#,
        r#"{}"#,
        // The next two inputs differ only in the key's encoding, which is what
        // makes them a pair: `ä` occupies two UTF-8 bytes, so the offending `}`
        // sits at bytes 7..8 here and at 6..7 above. Spans are byte offsets, not
        // character counts, and these two lines are the executable form of that
        // claim.
        r#"{"a": }"#,
        r#"{"ä": }"#,
        r#"{"a": 1,, "b": 2}"#,
        r#"{"ä": 1}"#,
        r#"{"a": 1} @ trailing"#,
    ] {
        report(&parser, &scanner, input);
    }
}
