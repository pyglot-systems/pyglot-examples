//! Shows the parser boundary without a scanner at all.
//!
//! A `TokenSource` is the narrowest contract the parser needs: it can be asked
//! what terminal comes next and told that one was consumed. This example's
//! `PairTokens` supplies only terminal identities; it leaves the trait's optional
//! token spans and EOF location absent and uses the default end-of-input cause.
//! Other token sources can provide locations and distinguish lexical failure from
//! genuine EOF, so a consumer's location needs depend on its chosen implementation.

use std::process::ExitCode;

use pyglot::parser::ParserPlan;
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::TokenSource;

const GRAMMAR: &str = "axiom Pair\nterminal LEFT\nterminal RIGHT\nPair = LEFT RIGHT\n";

/// Minimal parser input that owns terminal identities but no source locations.
struct PairTokens {
    tokens: [TerminalSymbol; 2],
    cursor: usize,
}

impl PairTokens {
    fn new() -> Self {
        Self {
            tokens: [
                TerminalSymbol::terminal("LEFT"),
                TerminalSymbol::terminal("RIGHT"),
            ],
            cursor: 0,
        }
    }
}

impl TokenSource for PairTokens {
    /// `None` is the end of the stream, not an error: EOF is a normal input
    /// condition the parser reasons about, and a required-but-missing terminal
    /// becomes a parse failure rather than an indexing panic.
    fn peek(&self) -> Option<TerminalSymbol> {
        self.tokens.get(self.cursor).cloned()
    }

    /// Advancing at the end stays put instead of running off the sequence, so a
    /// cursor can never enter a state the parser could misread as another token.
    fn bump(&mut self) {
        if self.cursor < self.tokens.len() {
            self.cursor += 1;
        }
    }
}

fn main() -> ExitCode {
    let parser = match ParserPlan::build(GRAMMAR) {
        Ok(parser) => parser,
        Err(error) => {
            eprintln!("could not build parser: {error:?}");
            return ExitCode::FAILURE;
        }
    };
    match parser.parse(&mut PairTokens::new()) {
        Ok(()) => {
            println!("accepted two caller-provided terminals");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("token stream rejected: {error:?}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PairTokens, ParserPlan, TokenSource, GRAMMAR};

    #[test]
    fn caller_supplies_parser_terminals_without_scanner_or_spans() {
        let parser = ParserPlan::build(GRAMMAR).unwrap();
        let mut tokens = PairTokens::new();
        assert_eq!(tokens.peek().unwrap().name(), "LEFT");
        parser.parse(&mut tokens).unwrap();
        assert!(tokens.peek().is_none());
    }
}
