//! Smallest Pyglot example: recognition belongs to Pyglot, arithmetic to the
//! application.
//!
//! There is deliberately no CST or AST here. The application folds values while
//! the parser reports bottom-up reductions, so precedence and associativity are
//! decided once by the authored grammar and never re-derived from tokens. That
//! is what makes the evaluator small: it only has to interpret the children of
//! one reduction, in the order the reduction names them.
//!
//! Two boundaries are kept explicit because they are easy to collapse:
//! `DemoError::Parse` means the input was not a member of the expression
//! language (including a lexical failure), while `DemoError::Evaluation` means
//! a well-formed expression whose arithmetic the domain refuses, such as
//! division by zero. Numeric policy is `f64`, so results are floating-point and
//! rounding-prone; exact arithmetic would be a different example, not a flag.

use std::fmt;
use std::io::{self, Read};
use std::process::ExitCode;

use pyglot::lex::{GlobalScanner, GlobalScannerPlan};
use pyglot::lexer_source;
use pyglot::parser::{ParseFailure, ParserPlan, SourceParseEvent, SourceParseObserver};

const GRAMMAR: &str = include_str!("../grammars/calculator.pyglot");
const LEXER: &str = include_str!("../grammars/tokens.lex");

#[derive(Debug)]
enum DemoError {
    /// Grammar or lexer text could not be prepared, so no input was analyzed.
    Setup(String),
    /// The input is not a member of the authored expression language.
    Parse(ParseFailure),
    /// The input parsed, but the domain refuses its arithmetic result.
    Evaluation(String),
}

impl fmt::Display for DemoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(message) | Self::Evaluation(message) => f.write_str(message),
            Self::Parse(failure) => match failure.span {
                Some(span) => write!(
                    f,
                    "{:?} at bytes {}..{}; expected {:?}",
                    failure.kind, span.start, span.end, failure.expected
                ),
                None => write!(f, "{:?}; expected {:?}", failure.kind, failure.expected),
            },
        }
    }
}

/// One entry on the evaluator's working stack.
///
/// Values and operators stay heterogeneous because a reduction arrives with a
/// flat, ordered child sequence rather than a typed tree: the only way to
/// interpret `Expr`/`Term` is to pair an operator with the value that follows
/// it. Parentheses are kept as their own entries so `Factor` can consume the
/// exact three-child shape the grammar authored, instead of the evaluator
/// guessing which values were grouped.
enum SemanticItem {
    Value(f64),
    Operator(char),
    LeftParen,
    RightParen,
}

/// Folds bottom-up reductions into a single value without building a tree.
///
/// The stack holds only what an enclosing reduction still needs; every
/// `ComponentReduced` event collapses its children into one value. Keeping the
/// first error is intentional: later reductions over a poisoned stack would
/// report cascading nonsense instead of the original cause.
struct Evaluator<'source> {
    source: &'source str,
    stack: Vec<SemanticItem>,
    error: Option<String>,
}

impl<'source> Evaluator<'source> {
    fn new(source: &'source str) -> Self {
        Self {
            source,
            stack: Vec::new(),
            error: None,
        }
    }

    fn fail(&mut self, message: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(message.into());
        }
    }

    /// Collapses the trailing `arity` stack entries into one value.
    ///
    /// Arity comes from the parser's own reduction event, never from the
    /// application guessing how many children a component should have; the stack
    /// is trusted to hold exactly the children of the component being reduced,
    /// because reductions arrive in the order recognition completed them.
    fn reduce(&mut self, component: &str, arity: usize) {
        if self.error.is_some() {
            return;
        }
        if self.stack.len() < arity {
            self.fail(format!("{component} reduction underflow: arity {arity}"));
            return;
        }
        let first_child = self.stack.len() - arity;
        let children = self.stack.split_off(first_child);
        let value = match component {
            "Expr" | "Term" => reduce_sum_or_product(&children),
            "Factor" => reduce_factor(&children),
            // Spelling out the failure keeps the application honest if the
            // authored grammar grows a component this evaluator has not been
            // taught to fold: an unknown name is never treated as a no-op that
            // would silently drop operands.
            _ => Err(format!("unexpected grammar component {component:?}")),
        };
        match value {
            Ok(value) => self.stack.push(SemanticItem::Value(value)),
            Err(message) => self.fail(message),
        }
    }

    /// The parse finished, so the authored root reduction must have collapsed
    /// the whole input into exactly one value. Anything left over (an operator,
    /// an unbalanced parenthesis, or nothing at all) means the fold never saw
    /// the shape the grammar promises, which is reported instead of being
    /// guessed at by taking the first item.
    fn result(self) -> Result<f64, DemoError> {
        if let Some(message) = self.error {
            return Err(DemoError::Evaluation(message));
        }
        match self.stack.as_slice() {
            [SemanticItem::Value(value)] => Ok(*value),
            items => Err(DemoError::Evaluation(format!(
                "expected one final value, found {} semantic item(s)",
                items.len()
            ))),
        }
    }
}

impl SourceParseObserver for Evaluator<'_> {
    fn on_event(&mut self, event: SourceParseEvent<'_>) {
        match event {
            SourceParseEvent::TerminalRead { terminal, span } => {
                // Numbers are read back out of the original input rather than
                // reconstructed from token metadata, so a span is load-bearing:
                // without it there is no honest way to recover the lexeme a
                // user actually typed. This is a source-fidelity requirement,
                // not a convenience.
                let Some(span) = span else {
                    self.fail("the calculator requires source spans from its token source");
                    return;
                };
                let Some(lexeme) = self.source.get(span.start..span.end) else {
                    self.fail("token source returned a span outside the calculator input");
                    return;
                };
                let item = match terminal {
                    "NUMBER" => match lexeme.parse::<f64>() {
                        Ok(number) => SemanticItem::Value(number),
                        Err(error) => {
                            self.fail(format!(
                                "could not convert numeric lexeme {lexeme:?}: {error}"
                            ));
                            return;
                        }
                    },
                    "PLUS" => SemanticItem::Operator('+'),
                    "MINUS" => SemanticItem::Operator('-'),
                    "TIMES" => SemanticItem::Operator('*'),
                    "DIVIDE" => SemanticItem::Operator('/'),
                    "LEFT_PAREN" => SemanticItem::LeftParen,
                    "RIGHT_PAREN" => SemanticItem::RightParen,
                    other => {
                        self.fail(format!("unexpected terminal {other:?}"));
                        return;
                    }
                };
                self.stack.push(item);
            }
            SourceParseEvent::ComponentReduced { component, arity } => {
                self.reduce(component, arity);
            }
            // Recognition already succeeded or failed by the time these arrive;
            // the value pipeline reports the former through `result` and the
            // latter through the returned `ParseFailure`, so there is nothing
            // to reconcile here.
            SourceParseEvent::Accepted | SourceParseEvent::Failed { .. } => {}
        }
    }
}

/// Folds one `Expr` or `Term` reduction: `value (operator value)*`.
///
/// The odd-length requirement is the grammar's shape expressed as an invariant:
/// a leading value followed by operator/value pairs. Reading strictly left to
/// right is what makes the authored grammar's left associativity observable
/// here; the evaluator does not re-implement precedence, and if the child order
/// ever stopped matching the authored rule, this shape check fails closed rather
/// than silently producing a different result.
fn reduce_sum_or_product(children: &[SemanticItem]) -> Result<f64, String> {
    if children.is_empty() || children.len() % 2 == 0 {
        return Err(format!(
            "unexpected arithmetic reduction shape: {} children",
            children.len()
        ));
    }
    let SemanticItem::Value(initial) = &children[0] else {
        return Err("arithmetic reduction did not start with a value".into());
    };
    let mut value = *initial;
    for pair in children[1..].chunks_exact(2) {
        let (SemanticItem::Operator(operator), SemanticItem::Value(right)) = (&pair[0], &pair[1])
        else {
            return Err("arithmetic reduction expected an operator followed by a value".into());
        };
        value = match *operator {
            '+' => value + *right,
            '-' => value - *right,
            '*' => value * *right,
            '/' if *right != 0.0 => value / *right,
            '/' => return Err("division by zero".into()),
            other => return Err(format!("unexpected binary operator {other:?}")),
        };
    }
    Ok(value)
}

/// Folds a `Factor` reduction: a plain value, a negated value, or a
/// parenthesized value.
///
/// The parentheses are consumed here and deliberately not re-emitted as a node:
/// grouping has already done its job by forcing this reduction order, and this
/// example has nothing else to remember about it. Keeping the three authored
/// alternatives as three explicit shapes also means an unexpected arity is a
/// reported structural mismatch rather than a wrong number.
fn reduce_factor(children: &[SemanticItem]) -> Result<f64, String> {
    match children {
        [SemanticItem::Value(value)] => Ok(*value),
        [SemanticItem::Operator('-'), SemanticItem::Value(value)] => Ok(-value),
        [SemanticItem::LeftParen, SemanticItem::Value(value), SemanticItem::RightParen] => {
            Ok(*value)
        }
        _ => Err(format!(
            "unexpected factor reduction shape: {} children",
            children.len()
        )),
    }
}

/// Prepares plans, recognizes one expression, and folds it to a value.
///
/// The scanner and parser plans are rebuilt on every call. That is a real cost
/// and a deliberate simplification of this teaching example: a long-lived
/// consumer should build each plan once and reuse it across many inputs, which
/// is exactly what the structural/search consumers do. Preparation failures are
/// reported as `Setup` so they can never be mistaken for a complaint about the
/// user's expression.
///
/// `parse_observed` is the only observation path used here. There is no second
/// pass over a tree and no separate token loop, so recognition and evaluation
/// cannot disagree about what the input meant.
fn evaluate(source: &str) -> Result<f64, DemoError> {
    let lexical_spec = lexer_source::parse(LEXER)
        .map_err(|error| DemoError::Setup(format!("lexer source: {error:?}")))?;
    let scanner_plan = GlobalScannerPlan::build_default(&lexical_spec)
        .map_err(|error| DemoError::Setup(format!("scanner plan: {error:?}")))?;
    let parser = ParserPlan::build(GRAMMAR)
        .map_err(|error| DemoError::Setup(format!("parser plan: {error:?}")))?;

    let mut scanner = GlobalScanner::new(source, &scanner_plan);
    let mut evaluator = Evaluator::new(source);
    parser
        .parse_observed(&mut scanner, &mut evaluator)
        .map_err(DemoError::Parse)?;
    evaluator.result()
}

fn read_input() -> Result<String, String> {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if !arguments.is_empty() {
        return Ok(arguments.join(" "));
    }
    let mut source = String::new();
    io::stdin()
        .read_to_string(&mut source)
        .map_err(|error| format!("could not read expression from stdin: {error}"))?;
    Ok(source)
}

fn main() -> ExitCode {
    let source = match read_input() {
        Ok(source) => source,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    match evaluate(&source) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("calculator: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{evaluate, DemoError};
    use pyglot::parser::ParseFailureKind;

    #[test]
    fn precedence_and_parentheses_are_evaluated_from_reduction_events() {
        assert_eq!(evaluate("2 + 3 * 4").unwrap(), 14.0);
        assert_eq!(evaluate("(2 + 3) * 4").unwrap(), 20.0);
        assert_eq!(evaluate("-1.5 * 2 + 1e1").unwrap(), 7.0);
    }

    #[test]
    fn invalid_character_reports_its_utf8_byte_span() {
        let error = evaluate("1 + @").unwrap_err();
        let DemoError::Parse(failure) = error else {
            panic!("expected parse failure")
        };
        assert_eq!(failure.kind, ParseFailureKind::LexicalFailure);
        let span = failure.span.expect("scanner supplies a source span");
        assert_eq!((span.start, span.end), (4, 5));
    }

    #[test]
    fn premature_end_is_not_accepted() {
        let error = evaluate("1 + ").unwrap_err();
        let DemoError::Parse(failure) = error else {
            panic!("expected parse failure")
        };
        assert_eq!(failure.kind, ParseFailureKind::EarlyEof);
    }

    #[test]
    fn semantic_division_by_zero_is_reported_after_parse() {
        let error = evaluate("1 / (2 - 2)").unwrap_err();
        assert!(matches!(error, DemoError::Evaluation(message) if message == "division by zero"));
    }
}
