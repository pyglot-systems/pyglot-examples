use std::{collections::HashMap, env, process::ExitCode};

use pyglot::{
    lex::{GlobalScanner, GlobalScannerPlan},
    lexer_source,
    parser::{ParserPlan, SourceParseEvent, SourceParseObserver},
};

const GRAMMAR: &str = include_str!("../grammar.pyglot");
const LEXER: &str = include_str!("../tokens.lex");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SourceRange {
    start: usize,
    end: usize,
}

#[derive(Clone, Debug, PartialEq)]
enum Item {
    Number(f64),
    Name(String),
    Op(char),
    Node(Expr),
    Punct(&'static str),
}
#[derive(Clone, Debug, PartialEq)]
struct LocatedItem {
    item: Item,
    range: SourceRange,
}
#[derive(Clone, Debug, PartialEq)]
struct Expr {
    kind: ExprKind,
    range: SourceRange,
}
#[derive(Clone, Debug, PartialEq)]
enum ExprKind {
    Number(f64),
    Variable(String),
    Unary(Box<Expr>),
    Binary(char, Box<Expr>, Box<Expr>),
    Group(Box<Expr>),
}

struct AstBuilder<'a> {
    source: &'a str,
    stack: Vec<LocatedItem>,
    error: Option<String>,
}
impl<'a> AstBuilder<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            stack: vec![],
            error: None,
        }
    }
    fn fail(&mut self, message: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(message.into());
        }
    }
    fn reduce(&mut self, component: &str, arity: usize) {
        if self.error.is_some() {
            return;
        }
        if arity == 0 || self.stack.len() < arity {
            self.fail(format!("{component}: reduction underflow"));
            return;
        }
        let children = self.stack.split_off(self.stack.len() - arity);
        let range = SourceRange {
            start: children.first().unwrap().range.start,
            end: children.last().unwrap().range.end,
        };
        let result = match component {
            "Expr" | "Term" => fold_binary(children),
            "Factor" => primary(children),
            other => Err(format!("unknown authored component {other}")),
        };
        match result {
            Ok(item) => {
                let range = match &item {
                    Item::Node(expr) => expr.range,
                    _ => range,
                };
                self.stack.push(LocatedItem { item, range });
            }
            Err(error) => self.fail(error),
        }
    }
    fn finish(self) -> Result<Expr, String> {
        if let Some(error) = self.error {
            return Err(error);
        }
        match self.stack.as_slice() {
            [LocatedItem {
                item: Item::Node(expr),
                ..
            }] => Ok(expr.clone()),
            _ => Err(format!(
                "expected one expression AST, got {} semantic item(s)",
                self.stack.len()
            )),
        }
    }
}
impl SourceParseObserver for AstBuilder<'_> {
    fn on_event(&mut self, event: SourceParseEvent<'_>) {
        match event {
            SourceParseEvent::TerminalRead { terminal, span } => {
                let Some(span) = span else {
                    self.fail("scanner provided no token span");
                    return;
                };
                let Some(text) = self.source.get(span.start..span.end) else {
                    self.fail("scanner span is not a UTF-8 source range");
                    return;
                };
                let item = match terminal {
                    "NUMBER" => text
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                        .map(Item::Number)
                        .unwrap_or_else(|| {
                            self.fail(format!("number {text:?} is not a finite f64"));
                            Item::Punct("")
                        }),
                    "IDENT" => Item::Name(text.to_owned()),
                    "PLUS" => Item::Op('+'),
                    "MINUS" => Item::Op('-'),
                    "STAR" => Item::Op('*'),
                    "SLASH" => Item::Op('/'),
                    "LPAREN" => Item::Punct("("),
                    "RPAREN" => Item::Punct(")"),
                    other => {
                        self.fail(format!("unexpected terminal {other}"));
                        return;
                    }
                };
                self.stack.push(LocatedItem {
                    item,
                    range: SourceRange {
                        start: span.start,
                        end: span.end,
                    },
                });
            }
            SourceParseEvent::ComponentReduced { component, arity } => {
                self.reduce(component, arity)
            }
            SourceParseEvent::Accepted | SourceParseEvent::Failed { .. } => {}
        }
    }
}

fn fold_binary(children: Vec<LocatedItem>) -> Result<Item, String> {
    let mut it = children.into_iter();
    let mut lhs = match it.next() {
        Some(LocatedItem {
            item: Item::Node(expr),
            ..
        }) => expr,
        _ => return Err("binary expression must start with an expression".into()),
    };
    loop {
        match (it.next(), it.next()) {
            (None, None) => break,
            (
                Some(LocatedItem {
                    item: Item::Op(op), ..
                }),
                Some(LocatedItem {
                    item: Item::Node(rhs),
                    ..
                }),
            ) => {
                let range = SourceRange {
                    start: lhs.range.start,
                    end: rhs.range.end,
                };
                lhs = Expr {
                    kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                    range,
                };
            }
            _ => return Err("binary production must alternate operator and expression".into()),
        }
    }
    Ok(Item::Node(lhs))
}
fn primary(children: Vec<LocatedItem>) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Number(n),
            range,
        }] => Ok(Item::Node(Expr {
            kind: ExprKind::Number(*n),
            range: *range,
        })),
        [LocatedItem {
            item: Item::Name(name),
            range,
        }] => Ok(Item::Node(Expr {
            kind: ExprKind::Variable(name.clone()),
            range: *range,
        })),
        [LocatedItem {
            item: Item::Op('-'),
            range: minus,
        }, LocatedItem {
            item: Item::Node(value),
            ..
        }] => {
            let range = SourceRange {
                start: minus.start,
                end: value.range.end,
            };
            Ok(Item::Node(Expr {
                kind: ExprKind::Unary(Box::new(value.clone())),
                range,
            }))
        }
        [LocatedItem {
            item: Item::Punct("("),
            range: open,
        }, LocatedItem {
            item: Item::Node(value),
            ..
        }, LocatedItem {
            item: Item::Punct(")"),
            range: close,
        }] => {
            let range = SourceRange {
                start: open.start,
                end: close.end,
            };
            Ok(Item::Node(Expr {
                kind: ExprKind::Group(Box::new(value.clone())),
                range,
            }))
        }
        _ => Err(format!(
            "unsupported primary reduction of {} children: {children:?}",
            children.len()
        )),
    }
}
fn parse(source: &str) -> Result<Expr, String> {
    let spec = lexer_source::parse(LEXER).map_err(|e| format!("lexer description: {e:?}"))?;
    let scanner_plan = GlobalScannerPlan::build_default(&spec)
        .map_err(|e| format!("scanner generation: {e:?}"))?;
    let parser = ParserPlan::build(GRAMMAR).map_err(|e| format!("grammar generation: {e:?}"))?;
    let mut scanner = GlobalScanner::new(source, &scanner_plan);
    let mut builder = AstBuilder::new(source);
    parser
        .parse_observed(&mut scanner, &mut builder)
        .map_err(|e| format!("syntax: {e:?}"))?;
    builder.finish()
}

fn eval(expr: &Expr, env: &mut HashMap<String, f64>) -> Result<f64, String> {
    match &expr.kind {
        ExprKind::Number(n) => Ok(*n),
        ExprKind::Variable(name) => env
            .get(name)
            .copied()
            .ok_or_else(|| format!("unknown variable {name:?}")),
        ExprKind::Unary(value) => Ok(-eval(value, env)?),
        ExprKind::Group(value) => eval(value, env),
        ExprKind::Binary(op, lhs, rhs) => {
            let a = eval(lhs, env)?;
            let b = eval(rhs, env)?;
            match op {
                '+' => Ok(a + b),
                '-' => Ok(a - b),
                '*' => Ok(a * b),
                '/' if b != 0.0 => Ok(a / b),
                '/' => Err("division by zero".into()),
                _ => Err(format!("unknown operator {op}")),
            }
        }
    }
}

fn emit_ir(expr: &Expr) -> Result<String, String> {
    struct Emitter {
        body: String,
        next: usize,
    }
    impl Emitter {
        fn expression(&mut self, expr: &Expr) -> Result<String, String> {
            match &expr.kind {
                ExprKind::Number(value) => {
                    let rendered = value.to_string();
                    Ok(
                        if rendered.contains('.')
                            || rendered.contains('e')
                            || rendered.contains('E')
                        {
                            rendered
                        } else {
                            format!("{rendered}.0")
                        },
                    )
                }
                ExprKind::Variable(name) => {
                    Err(format!("IR emission needs a bound variable {name:?}"))
                }
                ExprKind::Group(value) => self.expression(value),
                ExprKind::Unary(value) => {
                    let operand = self.expression(value)?;
                    let name = self.name();
                    self.body
                        .push_str(&format!("  {name} = fsub double 0.0, {operand}\n"));
                    Ok(name)
                }
                ExprKind::Binary(operator, lhs, rhs) => {
                    let left = self.expression(lhs)?;
                    let right = self.expression(rhs)?;
                    let instruction = match operator {
                        '+' => "fadd",
                        '-' => "fsub",
                        '*' => "fmul",
                        '/' => "fdiv",
                        _ => return Err(format!("unsupported operator {operator}")),
                    };
                    let name = self.name();
                    self.body.push_str(&format!(
                        "  {name} = {instruction} double {left}, {right}\n"
                    ));
                    Ok(name)
                }
            }
        }
        fn name(&mut self) -> String {
            let name = format!("%v{}", self.next);
            self.next += 1;
            name
        }
    }
    let mut emitter = Emitter {
        body: String::new(),
        next: 0,
    };
    let result = emitter.expression(expr)?;
    emitter.body.push_str(&format!("  ret double {result}\n"));
    Ok(format!(
        "define double @main() {{\nentry:\n{}}}\n",
        emitter.body
    ))
}

#[cfg(feature = "llvm")]
fn verify_ir(ir: &str) -> Result<(), String> {
    use inkwell::{context::Context, memory_buffer::MemoryBuffer};
    let context = Context::create();
    let buffer = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "kaleidoscope.ll");
    let module = context
        .create_module_from_ir(buffer)
        .map_err(|e| e.to_string())?;
    module.verify().map_err(|e| e.to_string())
}

#[cfg(feature = "llvm")]
fn execute_ir(expr: &Expr) -> Result<f64, String> {
    use inkwell::{
        context::Context,
        memory_buffer::MemoryBuffer,
        targets::{InitializationConfig, Target},
        OptimizationLevel,
    };
    let ir = emit_ir(expr)?;
    Target::initialize_native(&InitializationConfig::default()).map_err(|e| e.to_string())?;
    let context = Context::create();
    let buffer = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "kaleidoscope.ll");
    let module = context
        .create_module_from_ir(buffer)
        .map_err(|e| e.to_string())?;
    module.verify().map_err(|e| e.to_string())?;
    let function = module
        .get_function("main")
        .ok_or_else(|| "IR module has no @main function".to_owned())?;
    let engine = module
        .create_jit_execution_engine(OptimizationLevel::None)
        .map_err(|e| e.to_string())?;
    // SAFETY: `emit_ir` accepts only this grammar's AST and creates a no-argument
    // double-returning @main using numeric constants and floating-point operations;
    // this verified module contains no user-supplied IR, pointers, or external calls.
    let value = unsafe { engine.run_function(function, &[]) };
    Ok(value.as_float(&context.f64_type()))
}

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| "run".into());
    let source = match args.next() {
        Some(s) => s,
        None => {
            eprintln!("usage: kaleidoscope [run|ast|ir|jit] '<expression>'");
            return ExitCode::FAILURE;
        }
    };
    let expr = match parse(&source) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    match mode.as_str() {
        "ast" => {
            println!("{expr:#?}");
            ExitCode::SUCCESS
        }
        "run" => match eval(&expr, &mut HashMap::new()) {
            Ok(v) => {
                println!("{v}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("semantic: {e}");
                ExitCode::FAILURE
            }
        },
        "ir" => match emit_ir(&expr) {
            Ok(ir) => {
                #[cfg(feature = "llvm")]
                if let Err(e) = verify_ir(&ir) {
                    eprintln!("LLVM verification: {e}");
                    return ExitCode::FAILURE;
                }
                print!("{ir}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("IR: {e}");
                ExitCode::FAILURE
            }
        },
        "jit" => {
            #[cfg(feature = "llvm")]
            {
                // Expressions in this subset are pure, so reference evaluation
                // enforces language runtime errors before native execution.
                match eval(&expr, &mut HashMap::new()).and_then(|_| execute_ir(&expr)) {
                    Ok(value) => {
                        println!("{value}");
                        ExitCode::SUCCESS
                    }
                    Err(error) => {
                        eprintln!("semantic/JIT: {error}");
                        ExitCode::FAILURE
                    }
                }
            }
            #[cfg(not(feature = "llvm"))]
            {
                eprintln!("JIT execution requires the optional 'llvm' feature");
                ExitCode::FAILURE
            }
        }
        _ => {
            eprintln!("unknown mode {mode:?}; use run, ast, ir, or jit");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyglot::{
        parser::{ParserBuildError, ParserConflictKind},
        pilot::types::TokenSource,
    };
    #[test]
    fn recorded_function_call_grammar_candidate_has_generator_conflicts() {
        let spec = lexer_source::parse(include_str!("../fixtures/functions-calls.lex")).unwrap();
        let scanner_plan = GlobalScannerPlan::build_default(&spec).unwrap();
        let mut scanner = GlobalScanner::new("def define extern external", &scanner_plan);
        let mut tokens = Vec::new();
        while let Some(terminal) = scanner.peek() {
            tokens.push((
                terminal.name().to_owned(),
                scanner.current_lexeme().unwrap().to_owned(),
            ));
            scanner.bump();
        }
        assert_eq!(
            tokens,
            [
                ("DEF".to_owned(), "def".to_owned()),
                ("IDENT".to_owned(), "define".to_owned()),
                ("EXTERN".to_owned(), "extern".to_owned()),
                ("IDENT".to_owned(), "external".to_owned()),
            ]
        );
        let error = match ParserPlan::build(include_str!("../fixtures/functions-calls.pyglot")) {
            Ok(_) => panic!("experimental function/call grammar unexpectedly generated"),
            Err(error) => error,
        };
        let ParserBuildError::Conflict { diagnostics } = error else {
            panic!("expected a parser-generation conflict")
        };
        assert!(
            diagnostics
                .iter()
                .filter(|d| d.kind == ParserConflictKind::ShiftReduce)
                .count()
                > 1
        );
    }

    #[test]
    fn recorded_if_extension_attempt_remains_a_conflict_not_an_ambiguity_claim() {
        let error = match ParserPlan::build(include_str!(
            "../fixtures/conditional-expression-conflict.pyglot"
        )) {
            Ok(_) => panic!("experimental conditional grammar unexpectedly generated"),
            Err(error) => error,
        };
        let ParserBuildError::Conflict { diagnostics } = error else {
            panic!("expected a parser-generation conflict")
        };
        assert!(
            diagnostics
                .iter()
                .filter(|d| d.kind == ParserConflictKind::ShiftReduce)
                .count()
                > 1
        );
    }
    #[test]
    fn generated_parse_and_interpret_arithmetic() {
        let x = parse("2 + 3 * 4").unwrap();
        assert_eq!(eval(&x, &mut HashMap::new()).unwrap(), 14.0);
    }
    #[test]
    fn grouping_and_unary_preserve_precedence() {
        let x = parse("-(2 + 3) * 4").unwrap();
        assert_eq!(eval(&x, &mut HashMap::new()).unwrap(), -20.0);
    }
    #[test]
    fn ast_retains_nested_source_ranges_after_a_multibyte_comment() {
        let source = "# 🌈\n 2 + 3 * (4 - 1)";
        let expression = parse(source).unwrap();
        assert_eq!(
            &source[expression.range.start..expression.range.end],
            "2 + 3 * (4 - 1)"
        );
        let ExprKind::Binary('+', _, product) = &expression.kind else {
            panic!("expected addition root")
        };
        let ExprKind::Binary('*', _, group) = &product.kind else {
            panic!("expected multiplication")
        };
        let ExprKind::Group(inner) = &group.kind else {
            panic!("expected explicit grouping node")
        };
        assert_eq!(&source[group.range.start..group.range.end], "(4 - 1)");
        assert_eq!(&source[inner.range.start..inner.range.end], "4 - 1");
    }
    #[test]
    fn repeated_subtraction_and_division_are_left_associative() {
        assert_eq!(
            eval(&parse("10 - 3 - 2").unwrap(), &mut HashMap::new()).unwrap(),
            5.0
        );
        assert_eq!(
            eval(&parse("24 / 4 / 2").unwrap(), &mut HashMap::new()).unwrap(),
            3.0
        );
    }
    #[test]
    fn malformed_input_is_a_syntax_error_with_utf8_byte_location() {
        let error = parse("# 🌈\n 1 + @").unwrap_err();
        assert!(error.contains("syntax"));
        assert!(
            error.contains("start: 12"),
            "unexpected diagnostic: {error}"
        );
    }
    #[test]
    fn names_resolve_through_the_caller_owned_environment() {
        let expression = parse("item * 2").unwrap();
        let mut environment = HashMap::from([("item".to_owned(), 3.5)]);
        assert_eq!(eval(&expression, &mut environment).unwrap(), 7.0);
    }

    #[test]
    fn unknown_names_and_division_zero_are_semantic_errors() {
        assert!(eval(&parse("missing").unwrap(), &mut HashMap::new())
            .unwrap_err()
            .contains("unknown variable"));
        assert!(eval(&parse("1 / 0").unwrap(), &mut HashMap::new())
            .unwrap_err()
            .contains("division by zero"));
    }
    #[test]
    fn ir_contains_correct_nested_ssa_operations() {
        let ir = emit_ir(&parse("2 + 3 * 4").unwrap()).unwrap();
        assert!(ir.contains("%v0 = fmul double 3.0, 4.0"));
        assert!(ir.contains("%v1 = fadd double 2.0, %v0"));
        assert!(ir.contains("ret double %v1"));
    }
    #[cfg(feature = "llvm")]
    #[test]
    fn llvm_accepts_generated_ir() {
        verify_ir(&emit_ir(&parse("2 + 3 * 4").unwrap()).unwrap()).unwrap();
    }
    #[cfg(feature = "llvm")]
    #[test]
    fn llvm_jit_matches_the_interpreter_for_the_supported_subset() {
        for source in ["2 + 3 * 4", "-(2 + 3) * 4", "10 - 3 - 2", "24 / 4 / 2"] {
            let expression = parse(source).unwrap();
            let interpreted = eval(&expression, &mut HashMap::new()).unwrap();
            let compiled = execute_ir(&expression).unwrap();
            assert_eq!(compiled, interpreted, "source: {source}");
        }
    }
}
