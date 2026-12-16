//! Quickstart step 1: two authored blocks, two generated plans, one accepted input.
//!
//! This binary takes the authored-text route: grammar and lexer remain source text
//! that `ParserPlan::build` and `lexer_source::parse` compile, which is the route a
//! language author writes by hand. `programmatic_spec.rs` builds the same lexical
//! model through `LexicalSpec::builder()` instead, the route for a specification a
//! program produces. Both are exercised on purpose, and the inline blocks below are
//! compared against `language/json-like.pyglot` and `language/json-like.lex` by
//! `tests/quickstart_cli.rs`, so the three copies of one rule set cannot drift apart.
//!
//! Scanner generation and parser generation are independent: the authored lexer
//! text lowers to a `LexicalSpec` and then to a validated scanner plan, while the
//! authored grammar text compiles to an ELR(1) parser plan. They meet only at
//! execution, where `GlobalScanner` is just one implementation of the
//! `TokenSource` interface the parser consumes.
//!
//! `parse` answers membership in the authored language and nothing else. The
//! calculator example uses `parse_observed` instead because it folds values from
//! reduction events; here there is nothing to fold.

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan};
use pyglot::parser::ParserPlan;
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

    let input = r#"{"x": 1}"#;
    let mut tokens = GlobalScanner::new(input, &scanner);

    parser.parse(&mut tokens).expect("input is accepted");
    println!("accepted {input}");
}
