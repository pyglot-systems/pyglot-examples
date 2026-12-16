//! Quickstart step 2: query the same accepted parse for structure.
//!
//! The grammar, lexer and plans are the ones from `scan_and_parse.rs`; only the
//! structural section is new, which is the point: an ordinary `parse` call is
//! unchanged and the structural view is opt-in.
//!
//! `StructuralPlan` derives the component/terminal schema from the parser plan
//! once. `StructuralDocument::parse` recognizes the input and folds the
//! observation into a tree that keeps its exact input snapshot, so a capture's
//! text is resolved against the buffer that produced it and never against a
//! caller-supplied guess.
//!
//! The projection is deliberately coarse: component and terminal kinds, observed
//! child order and supplied token spans. It is not a lossless CST — no trivia, no
//! authored EBNF occurrence path — and the example language has no comments, so
//! this file's own `WS` rule is a skip rule whose spans are simply absent here.

use pyglot::lexer::GlobalScannerPlan;
use pyglot::parser::ParserPlan;
use pyglot::structural::{query, StructuralDocument, StructuralPlan};
use pyglot::syntax::lexer as lexer_source;

fn main() {
    let grammar = r#"
    axiom Document
    terminal STRING
    terminal NUMBER
    terminal LBRACE
    terminal RBRACE
    terminal COLON
    terminal COMMA

    Document = LBRACE Members? RBRACE
    Members = Member (COMMA Member)*
    Member = STRING COLON Value
    Value = NUMBER
    "#;

    let lexer = r#"
    STRING = "\"" ([^\" \\] | "\\" [^\n])* "\""
    NUMBER = [0-9]+
    LBRACE = "{"
    RBRACE = "}"
    COLON = ":"
    COMMA = ","
    WS = [" " \t \r \n]+ -> skip
    "#;

    let parser = ParserPlan::build(grammar).expect("grammar compiles");

    let spec = lexer_source::parse(lexer).expect("lexer source compiles");
    let scanner = GlobalScannerPlan::build_default(&spec).expect("scanner compiles");

    let structural = StructuralPlan::new(&parser);
    let document =
        StructuralDocument::parse(&structural, &scanner, r#"{"x": 1}"#).expect("input parses");
    let member_query = structural
        .compile_query(
            "(component:Member (terminal:STRING) @key (component:Value (terminal:NUMBER)) @value)",
        )
        .expect("query compiles against this grammar");
    let matches =
        query(document.tree(), &member_query).expect("query completes within its budgets");
    for matched in &matches {
        for (name, node) in &matched.captures {
            println!(
                "{name}: {}",
                document.text(*node).unwrap_or("<span unavailable>")
            );
        }
    }
}
