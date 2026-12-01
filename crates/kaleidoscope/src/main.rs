use std::{collections::HashMap, env, process::ExitCode};

use pyglot::{
    lex::{GlobalScanner, GlobalScannerPlan},
    lexer_source,
    parser::{ParserPlan, SourceParseEvent, SourceParseObserver},
};

const GRAMMAR: &str = include_str!("../grammar.pyglot");
const LEXER: &str = include_str!("../tokens.lex");

#[derive(Clone, Debug, PartialEq)]
enum Item {
    Number(f64),
    Name(String),
    Op(char),
    Node(Expr),
    Punct(&'static str),
}
#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Number(f64),
    Variable(String),
    Unary(Box<Expr>),
    Binary(char, Box<Expr>, Box<Expr>),
}

struct AstBuilder<'a> {
    source: &'a str,
    stack: Vec<Item>,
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
        if self.stack.len() < arity {
            self.fail(format!("{component}: reduction underflow"));
            return;
        }
        let children = self.stack.split_off(self.stack.len() - arity);
        let result = match component {
            "Expr" | "Term" => fold_binary(children),
            "Factor" => primary(children),
            other => Err(format!("unknown authored component {other}")),
        };
        match result {
            Ok(value) => self.stack.push(value),
            Err(error) => self.fail(error),
        }
    }
    fn finish(self) -> Result<Expr, String> {
        if let Some(error) = self.error {
            return Err(error);
        }
        match self.stack.as_slice() {
            [Item::Node(expr)] => Ok(expr.clone()),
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
                self.stack.push(item);
            }
            SourceParseEvent::ComponentReduced { component, arity } => {
                self.reduce(component, arity)
            }
            SourceParseEvent::Accepted | SourceParseEvent::Failed { .. } => {}
        }
    }
}

fn fold_binary(children: Vec<Item>) -> Result<Item, String> {
    let mut it = children.into_iter();
    let mut lhs = match it.next() {
        Some(Item::Node(x)) => x,
        _ => return Err("binary expression must start with an expression".into()),
    };
    loop {
        match (it.next(), it.next()) {
            (None, None) => break,
            (Some(Item::Op(op)), Some(Item::Node(rhs))) => {
                lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs))
            }
            _ => return Err("binary production must alternate operator and expression".into()),
        }
    }
    Ok(Item::Node(lhs))
}
fn primary(children: Vec<Item>) -> Result<Item, String> {
    match children.as_slice() {
        [Item::Number(n)] => Ok(Item::Node(Expr::Number(*n))),
        [Item::Name(name)] => Ok(Item::Node(Expr::Variable(name.clone()))),
        [Item::Op('-'), Item::Node(value)] => Ok(Item::Node(Expr::Unary(Box::new(value.clone())))),
        [Item::Punct("("), Item::Node(value), Item::Punct(")")] => Ok(Item::Node(value.clone())),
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
    match expr {
        Expr::Number(n) => Ok(*n),
        Expr::Variable(name) => env
            .get(name)
            .copied()
            .ok_or_else(|| format!("unknown variable {name:?}")),
        Expr::Unary(value) => Ok(-eval(value, env)?),
        Expr::Binary(op, lhs, rhs) => {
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
            match expr {
                Expr::Number(value) => {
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
                Expr::Variable(name) => Err(format!("IR emission needs a bound variable {name:?}")),
                Expr::Unary(value) => {
                    let operand = self.expression(value)?;
                    let name = self.name();
                    self.body
                        .push_str(&format!("  {name} = fsub double 0.0, {operand}\n"));
                    Ok(name)
                }
                Expr::Binary(operator, lhs, rhs) => {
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

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| "run".into());
    let source = match args.next() {
        Some(s) => s,
        None => {
            eprintln!("usage: kaleidoscope [run|ast|ir] '<expression>'");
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
        _ => {
            eprintln!("unknown mode {mode:?}; use run, ast, or ir");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
