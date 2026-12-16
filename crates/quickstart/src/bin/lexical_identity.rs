//! Quickstart step 4: rule identity, emitted terminal, and skip are three things.
//!
//! A lexical rule names the *pattern language* it recognizes and separately
//! states what happens to the match. Three authored rules can therefore share one
//! parser terminal while remaining three distinct rules, and a rule can consume
//! input without producing a token at all:
//!
//! ```text
//! IDENT   = ALPHA ALNUM*                  # rule IDENT, terminal IDENT (name sugar)
//! DECIMAL = [0-9]+              -> NUMBER # rule DECIMAL, terminal NUMBER
//! HEX     = "0x" [0-9a-fA-F]+   -> NUMBER # rule HEX,     terminal NUMBER
//! WS      = [" " \t \r \n]+     -> skip   # no token at all
//! ```
//!
//! Omitting the arrow means the rule's own name is the terminal it emits, which is
//! why `IDENT` above needs no disposition while `DECIMAL` does.
//!
//! Dominance is declared between *rule* identities (`KEYWORD > IDENT`), never
//! between terminal names, and it is directed and non-transitive. It decides only
//! the case maximal munch cannot: two rules that both match the same length.
//! `KEYWORD`/`IDENT` both match all five bytes of `value`, so without the
//! declaration the scanner reports unresolved lexical competition instead of
//! guessing; `tests/quickstart_cli.rs` keeps that negative result true by removing
//! the dominance line from `language/lexical-identity.lex`, the same text this
//! binary scans with, and requiring the conflict anyway.
//! Declaration order is never a priority.
//!
//! A `fragment` is a fourth thing again: a reusable named sub-expression, in its
//! own namespace, referenced by name from other expressions and never itself a
//! scanner competitor. `ALPHA` and `ALNUM` below are therefore never tokens even
//! though `x1` matches both of them; `KEYWORD` is a plain literal for contrast.
//!
//! This example scans only. A scanner plan does not know or need a grammar: its
//! output is a stream of terminal names that any compatible token consumer can
//! accept.

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan};
use pyglot::syntax::lexer as lexer_source;
// `peek`/`bump` come from the token-source interface the scanner implements, so
// a program that walks tokens itself imports the trait rather than a scanner type.
use pyglot::pilot::types::TokenSource;

const LEXER: &str = include_str!("../../language/lexical-identity.lex");

const INPUT: &str = "value x1 42 0x1f # trailing note";

fn main() {
    let spec = lexer_source::parse(LEXER).expect("lexer source compiles");
    let scanner = GlobalScannerPlan::build_default(&spec).expect("scanner compiles");

    let mut tokens = GlobalScanner::new(INPUT, &scanner);
    while let Some(terminal) = tokens.peek() {
        let lexeme = tokens
            .current_lexeme()
            .expect("a peeked token has a lexeme");
        let rule = tokens
            .current_rule()
            .and_then(|id| spec.rule(id))
            .and_then(|rule| rule.provenance.as_deref())
            .expect("authored rules retain their authored name");
        println!(
            "{:<8} rule {:<8} -> terminal {}",
            format!("{lexeme:?}"),
            rule,
            terminal.name()
        );
        tokens.bump();
    }
}
