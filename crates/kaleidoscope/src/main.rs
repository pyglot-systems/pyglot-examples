use std::{
    cell::Cell,
    collections::HashMap,
    env,
    io::{self, BufRead, Write},
    process::ExitCode,
};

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
    Names(Vec<String>),
    Expressions(Vec<Expr>),
    Prototype(Prototype),
    CallSuffix(Vec<Expr>),
    VarBinding(VariableBinding),
    VarBindings(Vec<VariableBinding>),
    Definition(FunctionDefinition),
    External(ExternalDeclaration),
    TopLevel(TopLevelItem),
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
struct Prototype {
    name: String,
    parameters: Vec<String>,
    range: SourceRange,
}
#[derive(Clone, Debug, PartialEq)]
struct FunctionDefinition {
    prototype: Prototype,
    body: Expr,
    range: SourceRange,
}
#[derive(Clone, Debug, PartialEq)]
struct ExternalDeclaration {
    prototype: Prototype,
    range: SourceRange,
}
#[derive(Clone, Debug, PartialEq)]
struct VariableBinding {
    name: String,
    initializer: Option<Expr>,
    range: SourceRange,
}
#[derive(Clone, Debug, PartialEq)]
enum TopLevelItem {
    Expression(Expr),
    Definition(FunctionDefinition),
    External(ExternalDeclaration),
}
#[derive(Clone, Debug, PartialEq)]
enum ExprKind {
    Number(f64),
    Variable(String),
    Unary(Box<Expr>),
    Binary(char, Box<Expr>, Box<Expr>),
    Conditional(Box<Expr>, Box<Expr>, Box<Expr>),
    For {
        variable: String,
        start: Box<Expr>,
        condition: Box<Expr>,
        step: Option<Box<Expr>>,
        body: Box<Expr>,
    },
    Assign {
        variable: String,
        value: Box<Expr>,
    },
    Var {
        bindings: Vec<VariableBinding>,
        body: Box<Expr>,
    },
    Call(String, Vec<Expr>),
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
            "TopLevel" => top_level(children),
            "Definition" => definition(children, range),
            "External" => external(children, range),
            "Prototype" => prototype(children, range),
            "Parameters" => parameters(children),
            "Arguments" => arguments(children),
            "CallSuffix" => call_suffix(children),
            "Expr" => passthrough(children),
            "Conditional" => conditional(children),
            "ForExpression" => for_expression(children, range),
            "VarExpression" => var_expression(children, range),
            "VarBindings" => variable_bindings(children),
            "VarBinding" => variable_binding(children, range),
            "Assignment" => assignment(children, range),
            "Comparison" => comparison(children),
            "Arithmetic" | "Term" => fold_binary(children),
            "Factor" => primary(children),
            other => Err(format!("unknown authored component {other}")),
        };
        match result {
            Ok(item) => {
                let range = match &item {
                    Item::Node(expr) => expr.range,
                    Item::Prototype(prototype) => prototype.range,
                    Item::Definition(definition) => definition.range,
                    Item::External(declaration) => declaration.range,
                    _ => range,
                };
                self.stack.push(LocatedItem { item, range });
            }
            Err(error) => self.fail(error),
        }
    }
    fn finish(self) -> Result<TopLevelItem, String> {
        if let Some(error) = self.error {
            return Err(error);
        }
        match self.stack.as_slice() {
            [LocatedItem {
                item: Item::TopLevel(item),
                ..
            }] => Ok(item.clone()),
            _ => Err(format!(
                "expected one top-level AST item, got {} semantic item(s)",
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
                    "DEF" => Item::Punct("def"),
                    "EXTERN" => Item::Punct("extern"),
                    "IF" => Item::Punct("if"),
                    "THEN" => Item::Punct("then"),
                    "ELSE" => Item::Punct("else"),
                    "FOR" => Item::Punct("for"),
                    "IN" => Item::Punct("in"),
                    "VAR" => Item::Punct("var"),
                    "ASSIGN" => Item::Punct("="),
                    "LT" => Item::Op('<'),
                    "PLUS" => Item::Op('+'),
                    "MINUS" => Item::Op('-'),
                    "STAR" => Item::Op('*'),
                    "SLASH" => Item::Op('/'),
                    "LPAREN" => Item::Punct("("),
                    "RPAREN" => Item::Punct(")"),
                    "COMMA" => Item::Punct(","),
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
fn passthrough(children: Vec<LocatedItem>) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Node(expr),
            ..
        }] => Ok(Item::Node(expr.clone())),
        _ => Err(format!(
            "single-alternative component must contain one expression: {children:?}"
        )),
    }
}
fn top_level(children: Vec<LocatedItem>) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Node(expression),
            ..
        }] => Ok(Item::TopLevel(TopLevelItem::Expression(expression.clone()))),
        [LocatedItem {
            item: Item::Definition(definition),
            ..
        }] => Ok(Item::TopLevel(TopLevelItem::Definition(definition.clone()))),
        [LocatedItem {
            item: Item::External(declaration),
            ..
        }] => Ok(Item::TopLevel(TopLevelItem::External(declaration.clone()))),
        _ => Err(format!(
            "top-level production has unexpected children: {children:?}"
        )),
    }
}
fn definition(children: Vec<LocatedItem>, range: SourceRange) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Punct("def"),
            ..
        }, LocatedItem {
            item: Item::Prototype(prototype),
            ..
        }, LocatedItem {
            item: Item::Node(body),
            ..
        }] => Ok(Item::Definition(FunctionDefinition {
            prototype: prototype.clone(),
            body: body.clone(),
            range,
        })),
        _ => Err(format!("definition has unexpected children: {children:?}")),
    }
}
fn external(children: Vec<LocatedItem>, range: SourceRange) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Punct("extern"),
            ..
        }, LocatedItem {
            item: Item::Prototype(prototype),
            ..
        }] => Ok(Item::External(ExternalDeclaration {
            prototype: prototype.clone(),
            range,
        })),
        _ => Err(format!(
            "extern declaration has unexpected children: {children:?}"
        )),
    }
}
fn prototype(children: Vec<LocatedItem>, range: SourceRange) -> Result<Item, String> {
    let (name, parameters) = match children.as_slice() {
        [LocatedItem {
            item: Item::Name(name),
            ..
        }, LocatedItem {
            item: Item::Punct("("),
            ..
        }, LocatedItem {
            item: Item::Names(parameters),
            ..
        }, LocatedItem {
            item: Item::Punct(")"),
            ..
        }] => (name.clone(), parameters.clone()),
        [LocatedItem {
            item: Item::Name(name),
            ..
        }, LocatedItem {
            item: Item::Punct("("),
            ..
        }, LocatedItem {
            item: Item::Punct(")"),
            ..
        }] => (name.clone(), Vec::new()),
        _ => return Err(format!("prototype has unexpected children: {children:?}")),
    };
    Ok(Item::Prototype(Prototype {
        name,
        parameters,
        range,
    }))
}
fn parameters(children: Vec<LocatedItem>) -> Result<Item, String> {
    if children.is_empty() || children.len() % 2 == 0 {
        return Err(format!(
            "parameter list has unexpected children: {children:?}"
        ));
    }
    let mut names = Vec::with_capacity(children.len().div_ceil(2));
    for (index, child) in children.into_iter().enumerate() {
        match (index % 2, child.item) {
            (0, Item::Name(name)) => names.push(name),
            (1, Item::Punct(",")) => {}
            _ => return Err("parameter list must alternate names and commas".into()),
        }
    }
    Ok(Item::Names(names))
}
fn arguments(children: Vec<LocatedItem>) -> Result<Item, String> {
    if children.is_empty() || children.len() % 2 == 0 {
        return Err(format!(
            "argument list has unexpected children: {children:?}"
        ));
    }
    let mut expressions = Vec::with_capacity(children.len().div_ceil(2));
    for (index, child) in children.into_iter().enumerate() {
        match (index % 2, child.item) {
            (0, Item::Node(expression)) => expressions.push(expression),
            (1, Item::Punct(",")) => {}
            _ => return Err("argument list must alternate expressions and commas".into()),
        }
    }
    Ok(Item::Expressions(expressions))
}
fn call_suffix(children: Vec<LocatedItem>) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Punct("("),
            ..
        }, LocatedItem {
            item: Item::Expressions(arguments),
            ..
        }, LocatedItem {
            item: Item::Punct(")"),
            ..
        }] => Ok(Item::CallSuffix(arguments.clone())),
        [LocatedItem {
            item: Item::Punct("("),
            ..
        }, LocatedItem {
            item: Item::Punct(")"),
            ..
        }] => Ok(Item::CallSuffix(Vec::new())),
        _ => Err(format!("call suffix has unexpected children: {children:?}")),
    }
}
fn conditional(children: Vec<LocatedItem>) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Punct("if"),
            range: start,
        }, LocatedItem {
            item: Item::Node(condition),
            ..
        }, LocatedItem {
            item: Item::Punct("then"),
            ..
        }, LocatedItem {
            item: Item::Node(then_branch),
            ..
        }, LocatedItem {
            item: Item::Punct("else"),
            ..
        }, LocatedItem {
            item: Item::Node(else_branch),
            range: end,
        }] => Ok(Item::Node(Expr {
            kind: ExprKind::Conditional(
                Box::new(condition.clone()),
                Box::new(then_branch.clone()),
                Box::new(else_branch.clone()),
            ),
            range: SourceRange {
                start: start.start,
                end: end.end,
            },
        })),
        _ => Err(format!(
            "conditional production has unexpected children: {children:?}"
        )),
    }
}
fn comparison(children: Vec<LocatedItem>) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Node(expression),
            ..
        }] => Ok(Item::Node(expression.clone())),
        [LocatedItem {
            item: Item::Node(lhs),
            ..
        }, LocatedItem {
            item: Item::Op('<'),
            ..
        }, LocatedItem {
            item: Item::Node(rhs),
            ..
        }] => Ok(Item::Node(Expr {
            kind: ExprKind::Binary('<', Box::new(lhs.clone()), Box::new(rhs.clone())),
            range: SourceRange {
                start: lhs.range.start,
                end: rhs.range.end,
            },
        })),
        _ => Err(format!("comparison has unexpected children: {children:?}")),
    }
}
fn for_expression(children: Vec<LocatedItem>, range: SourceRange) -> Result<Item, String> {
    let (variable, start, condition, step, body) = match children.as_slice() {
        [LocatedItem {
            item: Item::Punct("for"),
            ..
        }, LocatedItem {
            item: Item::Name(variable),
            ..
        }, LocatedItem {
            item: Item::Punct("="),
            ..
        }, LocatedItem {
            item: Item::Node(start),
            ..
        }, LocatedItem {
            item: Item::Punct(","),
            ..
        }, LocatedItem {
            item: Item::Node(condition),
            ..
        }, LocatedItem {
            item: Item::Punct("in"),
            ..
        }, LocatedItem {
            item: Item::Node(body),
            ..
        }] => (variable, start, condition, None, body),
        [LocatedItem {
            item: Item::Punct("for"),
            ..
        }, LocatedItem {
            item: Item::Name(variable),
            ..
        }, LocatedItem {
            item: Item::Punct("="),
            ..
        }, LocatedItem {
            item: Item::Node(start),
            ..
        }, LocatedItem {
            item: Item::Punct(","),
            ..
        }, LocatedItem {
            item: Item::Node(condition),
            ..
        }, LocatedItem {
            item: Item::Punct(","),
            ..
        }, LocatedItem {
            item: Item::Node(step),
            ..
        }, LocatedItem {
            item: Item::Punct("in"),
            ..
        }, LocatedItem {
            item: Item::Node(body),
            ..
        }] => (variable, start, condition, Some(step), body),
        _ => {
            return Err(format!(
                "for expression has unexpected children: {children:?}"
            ))
        }
    };
    Ok(Item::Node(Expr {
        kind: ExprKind::For {
            variable: variable.clone(),
            start: Box::new(start.clone()),
            condition: Box::new(condition.clone()),
            step: step.map(|step| Box::new(step.clone())),
            body: Box::new(body.clone()),
        },
        range,
    }))
}
fn assignment(children: Vec<LocatedItem>, range: SourceRange) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Name(variable),
            ..
        }, LocatedItem {
            item: Item::Punct("="),
            ..
        }, LocatedItem {
            item: Item::Node(value),
            ..
        }] => Ok(Item::Node(Expr {
            kind: ExprKind::Assign {
                variable: variable.clone(),
                value: Box::new(value.clone()),
            },
            range,
        })),
        _ => Err(format!("assignment has unexpected children: {children:?}")),
    }
}
fn variable_binding(children: Vec<LocatedItem>, range: SourceRange) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Name(name),
            ..
        }] => Ok(Item::VarBinding(VariableBinding {
            name: name.clone(),
            initializer: None,
            range,
        })),
        [LocatedItem {
            item: Item::Name(name),
            ..
        }, LocatedItem {
            item: Item::Punct("="),
            ..
        }, LocatedItem {
            item: Item::Node(initializer),
            ..
        }] => Ok(Item::VarBinding(VariableBinding {
            name: name.clone(),
            initializer: Some(initializer.clone()),
            range,
        })),
        _ => Err(format!(
            "variable binding has unexpected children: {children:?}"
        )),
    }
}
fn variable_bindings(children: Vec<LocatedItem>) -> Result<Item, String> {
    if children.is_empty() || children.len() % 2 == 0 {
        return Err(format!(
            "variable binding list has unexpected children: {children:?}"
        ));
    }
    let mut bindings = Vec::with_capacity(children.len().div_ceil(2));
    for (index, child) in children.into_iter().enumerate() {
        match (index % 2, child.item) {
            (0, Item::VarBinding(binding)) => bindings.push(binding),
            (1, Item::Punct(",")) => {}
            _ => return Err("variable bindings must alternate bindings and commas".into()),
        }
    }
    Ok(Item::VarBindings(bindings))
}
fn var_expression(children: Vec<LocatedItem>, range: SourceRange) -> Result<Item, String> {
    match children.as_slice() {
        [LocatedItem {
            item: Item::Punct("var"),
            ..
        }, LocatedItem {
            item: Item::VarBindings(bindings),
            ..
        }, LocatedItem {
            item: Item::Punct("in"),
            ..
        }, LocatedItem {
            item: Item::Node(body),
            ..
        }] => Ok(Item::Node(Expr {
            kind: ExprKind::Var {
                bindings: bindings.clone(),
                body: Box::new(body.clone()),
            },
            range,
        })),
        _ => Err(format!(
            "var expression has unexpected children: {children:?}"
        )),
    }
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
            range: name_range,
        }, LocatedItem {
            item: Item::CallSuffix(arguments),
            range: suffix_range,
        }] => Ok(Item::Node(Expr {
            kind: ExprKind::Call(name.clone(), arguments.clone()),
            range: SourceRange {
                start: name_range.start,
                end: suffix_range.end,
            },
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
fn parse_item(source: &str) -> Result<TopLevelItem, String> {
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
#[cfg(test)]
fn parse(source: &str) -> Result<Expr, String> {
    match parse_item(source)? {
        TopLevelItem::Expression(expression) => Ok(expression),
        TopLevelItem::Definition(_) => Err("expected expression, got a function definition".into()),
        TopLevelItem::External(_) => Err("expected expression, got an extern declaration".into()),
    }
}

type NativeFunction = fn(&[f64]) -> Result<f64, String>;
#[derive(Clone, Copy)]
struct HostFunction {
    arity: usize,
    call: NativeFunction,
}
const MAX_CALL_DEPTH: usize = 512;
// A shared per-expression budget also caps work from nested loops and recursive calls.
const MAX_TOTAL_LOOP_ITERATIONS: usize = 100_000;

struct Runtime {
    functions: HashMap<String, FunctionDefinition>,
    externals: HashMap<String, Prototype>,
    native_functions: HashMap<String, HostFunction>,
    loop_budget: Cell<usize>,
}
impl Default for Runtime {
    fn default() -> Self {
        Self {
            functions: HashMap::new(),
            externals: HashMap::new(),
            native_functions: HashMap::from([
                (
                    "sin".to_owned(),
                    HostFunction {
                        arity: 1,
                        call: native_sin,
                    },
                ),
                (
                    "cos".to_owned(),
                    HostFunction {
                        arity: 1,
                        call: native_cos,
                    },
                ),
                (
                    "sqrt".to_owned(),
                    HostFunction {
                        arity: 1,
                        call: native_sqrt,
                    },
                ),
                (
                    "putchard".to_owned(),
                    HostFunction {
                        arity: 1,
                        call: native_putchard,
                    },
                ),
            ]),
            loop_budget: Cell::new(MAX_TOTAL_LOOP_ITERATIONS),
        }
    }
}
fn native_sin(arguments: &[f64]) -> Result<f64, String> {
    Ok(arguments[0].sin())
}
fn native_cos(arguments: &[f64]) -> Result<f64, String> {
    Ok(arguments[0].cos())
}
fn native_sqrt(arguments: &[f64]) -> Result<f64, String> {
    Ok(arguments[0].sqrt())
}
fn native_putchard(arguments: &[f64]) -> Result<f64, String> {
    let value = arguments[0];
    if !value.is_finite() || value.fract() != 0.0 || !(0.0..=127.0).contains(&value) {
        return Err(format!(
            "putchard expects an ASCII integer code in 0..=127, got {value}"
        ));
    }
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(&[value as u8])
        .map_err(|error| error.to_string())?;
    Ok(0.0)
}
impl Runtime {
    fn define(&mut self, definition: FunctionDefinition) -> Result<(), String> {
        validate_prototype(&definition.prototype)?;
        let name = &definition.prototype.name;
        if self.functions.contains_key(name) {
            return Err(format!("function {name:?} is already defined"));
        }
        if let Some(external) = self.externals.get(name) {
            if external.parameters.len() != definition.prototype.parameters.len() {
                return Err(format!(
                    "definition of {name:?} disagrees with its extern arity"
                ));
            }
        }
        self.functions.insert(name.clone(), definition);
        Ok(())
    }

    fn declare_external(&mut self, declaration: ExternalDeclaration) -> Result<(), String> {
        validate_prototype(&declaration.prototype)?;
        let name = &declaration.prototype.name;
        if self.externals.contains_key(name) {
            return Err(format!("external function {name:?} is already declared"));
        }
        if let Some(definition) = self.functions.get(name) {
            if definition.prototype.parameters.len() != declaration.prototype.parameters.len() {
                return Err(format!(
                    "extern declaration of {name:?} disagrees with its definition arity"
                ));
            }
        }
        if let Some(binding) = self.native_functions.get(name) {
            if binding.arity != declaration.prototype.parameters.len() {
                return Err(format!(
                    "extern declaration of {name:?} has {} parameter(s), but its host binding accepts {}",
                    declaration.prototype.parameters.len(),
                    binding.arity
                ));
            }
        }
        self.externals.insert(name.clone(), declaration.prototype);
        Ok(())
    }

    #[cfg(test)]
    fn bind_external(
        &mut self,
        name: &str,
        arity: usize,
        function: NativeFunction,
    ) -> Result<(), String> {
        let prototype = self
            .externals
            .get(name)
            .ok_or_else(|| format!("cannot bind undeclared external function {name:?}"))?;
        if prototype.parameters.len() != arity {
            return Err(format!(
                "host binding for {name:?} has arity {arity}, but its extern declares {}",
                prototype.parameters.len()
            ));
        }
        if self.functions.contains_key(name) {
            return Err(format!("function {name:?} is defined in Kaleidoscope"));
        }
        if self.native_functions.contains_key(name) {
            return Err(format!(
                "external function {name:?} already has a host binding"
            ));
        }
        self.native_functions.insert(
            name.to_owned(),
            HostFunction {
                arity,
                call: function,
            },
        );
        Ok(())
    }

    fn evaluate(&self, expression: &Expr) -> Result<f64, String> {
        self.loop_budget.set(MAX_TOTAL_LOOP_ITERATIONS);
        let result = eval_with_runtime(expression, &mut HashMap::new(), self, 0);
        self.loop_budget.set(MAX_TOTAL_LOOP_ITERATIONS);
        result
    }

    fn consume_loop_iteration(&self) -> Result<(), String> {
        let remaining = self.loop_budget.get();
        if remaining == 0 {
            return Err(format!(
                "evaluation exceeded the total loop budget of {MAX_TOTAL_LOOP_ITERATIONS} iterations"
            ));
        }
        self.loop_budget.set(remaining - 1);
        Ok(())
    }

    fn execute_item(&mut self, item: &TopLevelItem) -> Result<Option<f64>, String> {
        match item {
            TopLevelItem::Expression(expression) => self.evaluate(expression).map(Some),
            TopLevelItem::Definition(definition) => {
                self.define(definition.clone())?;
                Ok(None)
            }
            TopLevelItem::External(declaration) => {
                self.declare_external(declaration.clone())?;
                Ok(None)
            }
        }
    }

    fn invoke(
        &self,
        name: &str,
        arguments: &[Expr],
        caller_environment: &mut HashMap<String, f64>,
        call_depth: usize,
    ) -> Result<f64, String> {
        if call_depth >= MAX_CALL_DEPTH {
            return Err(format!("maximum call depth {MAX_CALL_DEPTH} exceeded"));
        }
        let definition = self.functions.get(name).cloned();
        let prototype = definition
            .as_ref()
            .map(|definition| definition.prototype.clone())
            .or_else(|| self.externals.get(name).cloned())
            .ok_or_else(|| format!("unknown function {name:?}"))?;
        if arguments.len() != prototype.parameters.len() {
            return Err(format!(
                "function {name:?} expects {} argument(s), got {}",
                prototype.parameters.len(),
                arguments.len()
            ));
        }
        let values = arguments
            .iter()
            .map(|argument| eval_with_runtime(argument, caller_environment, self, call_depth))
            .collect::<Result<Vec<_>, _>>()?;

        if let Some(definition) = definition {
            let mut local_environment = prototype.parameters.into_iter().zip(values).collect();
            eval_with_runtime(
                &definition.body,
                &mut local_environment,
                self,
                call_depth + 1,
            )
        } else if let Some(binding) = self.native_functions.get(name) {
            if binding.arity != values.len() {
                return Err(format!(
                    "host binding for {name:?} expects {} argument(s), got {}",
                    binding.arity,
                    values.len()
                ));
            }
            (binding.call)(&values)
        } else {
            Err(format!("external function {name:?} has no host binding"))
        }
    }
}

fn validate_prototype(prototype: &Prototype) -> Result<(), String> {
    for (index, parameter) in prototype.parameters.iter().enumerate() {
        if prototype.parameters[..index].contains(parameter) {
            return Err(format!(
                "function {:?} has duplicate parameter {parameter:?}",
                prototype.name
            ));
        }
    }
    Ok(())
}

#[cfg(any(test, feature = "llvm"))]
fn eval(expr: &Expr, env: &mut HashMap<String, f64>) -> Result<f64, String> {
    eval_with_runtime(expr, env, &Runtime::default(), 0)
}
/// Kaleidoscope conditions use ordered nonzero truth: both zero and NaN are false.
fn condition_is_true(value: f64) -> bool {
    !value.is_nan() && value != 0.0
}

fn eval_for(
    variable: &str,
    start: &Expr,
    condition: &Expr,
    step: Option<&Expr>,
    body: &Expr,
    environment: &mut HashMap<String, f64>,
    runtime: &Runtime,
    call_depth: usize,
) -> Result<f64, String> {
    let initial = eval_with_runtime(start, environment, runtime, call_depth)?;
    let previous_binding = environment.insert(variable.to_owned(), initial);
    let result = (|| loop {
        runtime.consume_loop_iteration()?;
        eval_with_runtime(body, environment, runtime, call_depth)?;
        let step_value = match step {
            Some(step) => eval_with_runtime(step, environment, runtime, call_depth)?,
            None => 1.0,
        };
        let current = environment
            .get(variable)
            .copied()
            .ok_or_else(|| format!("for loop variable {variable:?} disappeared"))?;
        let next = current + step_value;
        environment.insert(variable.to_owned(), next);
        let test = eval_with_runtime(condition, environment, runtime, call_depth)?;
        if !condition_is_true(test) {
            return Ok(0.0);
        }
        if step_value.is_nan() || next == current || (next.is_nan() && current.is_nan()) {
            return Err(format!("for loop variable {variable:?} did not advance"));
        }
    })();
    // Restore only the induction binding; completed mutations to other names persist on errors.
    if let Some(previous) = previous_binding {
        environment.insert(variable.to_owned(), previous);
    } else {
        environment.remove(variable);
    }
    result
}

fn eval_var(
    bindings: &[VariableBinding],
    body: &Expr,
    environment: &mut HashMap<String, f64>,
    runtime: &Runtime,
    call_depth: usize,
) -> Result<f64, String> {
    let mut previous_bindings = Vec::with_capacity(bindings.len());
    let result = (|| {
        for binding in bindings {
            // Initializers see the surrounding scope and earlier declarations, not this new name.
            let value = match &binding.initializer {
                Some(initializer) => {
                    eval_with_runtime(initializer, environment, runtime, call_depth).map_err(
                        |error| {
                            format!(
                                "{error} in initializer for {:?} at bytes {}..{}",
                                binding.name, binding.range.start, binding.range.end
                            )
                        },
                    )?
                }
                None => 0.0,
            };
            let previous = environment.insert(binding.name.clone(), value);
            previous_bindings.push((binding.name.clone(), previous));
        }
        eval_with_runtime(body, environment, runtime, call_depth)
    })();
    // Reverse restoration handles repeated names; writes to unrelated bindings are not rolled back.
    for (name, previous) in previous_bindings.into_iter().rev() {
        if let Some(previous) = previous {
            environment.insert(name, previous);
        } else {
            environment.remove(&name);
        }
    }
    result
}

fn eval_with_runtime(
    expr: &Expr,
    env: &mut HashMap<String, f64>,
    runtime: &Runtime,
    call_depth: usize,
) -> Result<f64, String> {
    match &expr.kind {
        ExprKind::Number(n) => Ok(*n),
        ExprKind::Variable(name) => env
            .get(name)
            .copied()
            .ok_or_else(|| format!("unknown variable {name:?}")),
        ExprKind::Unary(value) => Ok(-eval_with_runtime(value, env, runtime, call_depth)?),
        ExprKind::Group(value) => eval_with_runtime(value, env, runtime, call_depth),
        ExprKind::Conditional(condition, then_branch, else_branch) => {
            let condition = eval_with_runtime(condition, env, runtime, call_depth)?;
            if condition_is_true(condition) {
                eval_with_runtime(then_branch, env, runtime, call_depth)
            } else {
                eval_with_runtime(else_branch, env, runtime, call_depth)
            }
        }
        ExprKind::For {
            variable,
            start,
            condition,
            step,
            body,
        } => eval_for(
            variable,
            start,
            condition,
            step.as_deref(),
            body,
            env,
            runtime,
            call_depth,
        ),
        ExprKind::Assign { variable, value } => {
            if !env.contains_key(variable) {
                return Err(format!("unknown variable {variable:?}"));
            }
            let value = eval_with_runtime(value, env, runtime, call_depth)?;
            env.insert(variable.clone(), value);
            Ok(value)
        }
        ExprKind::Var { bindings, body } => eval_var(bindings, body, env, runtime, call_depth),
        ExprKind::Call(name, arguments) => runtime.invoke(name, arguments, env, call_depth),
        ExprKind::Binary(op, lhs, rhs) => {
            let a = eval_with_runtime(lhs, env, runtime, call_depth)?;
            let b = eval_with_runtime(rhs, env, runtime, call_depth)?;
            match op {
                '+' => Ok(a + b),
                '-' => Ok(a - b),
                '*' => Ok(a * b),
                '<' => Ok(if a < b { 1.0 } else { 0.0 }),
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
        next_block: usize,
        current_block: String,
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
                ExprKind::Call(name, _) => Err(format!(
                    "IR emission for function calls is not implemented ({name:?})"
                )),
                ExprKind::For { .. } => {
                    Err("IR emission for for/in loops is not implemented".into())
                }
                ExprKind::Assign { .. } => {
                    Err("IR emission for assignment is not implemented".into())
                }
                ExprKind::Var { .. } => Err("IR emission for var/in is not implemented".into()),
                ExprKind::Conditional(condition, then_branch, else_branch) => {
                    self.conditional(condition, then_branch, else_branch)
                }
                ExprKind::Unary(value) => {
                    let operand = self.expression(value)?;
                    let name = self.name();
                    // `fneg` preserves IEEE sign-bit behavior for unary `-0.0`.
                    self.body
                        .push_str(&format!("  {name} = fneg double {operand}\n"));
                    Ok(name)
                }
                ExprKind::Binary(operator, lhs, rhs) => {
                    let left = self.expression(lhs)?;
                    let right = self.expression(rhs)?;
                    if *operator == '<' {
                        let comparison = self.name();
                        self.body.push_str(&format!(
                            "  {comparison} = fcmp olt double {left}, {right}\n"
                        ));
                        let result = self.name();
                        self.body
                            .push_str(&format!("  {result} = uitofp i1 {comparison} to double\n"));
                        return Ok(result);
                    }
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
        fn conditional(
            &mut self,
            condition: &Expr,
            then_branch: &Expr,
            else_branch: &Expr,
        ) -> Result<String, String> {
            let condition_value = self.expression(condition)?;
            let predicate = self.name();
            self.body.push_str(&format!(
                "  {predicate} = fcmp one double {condition_value}, 0.0\n"
            ));
            let then_label = self.block("if.then");
            let else_label = self.block("if.else");
            let merge_label = self.block("if.end");
            self.body.push_str(&format!(
                "  br i1 {predicate}, label %{then_label}, label %{else_label}\n"
            ));

            self.body.push_str(&format!("{then_label}:\n"));
            self.current_block = then_label;
            let then_value = self.expression(then_branch)?;
            // Nested conditionals may end in their own merge block; phi inputs
            // must name the actual predecessor, not the arm's entry label.
            let then_end = self.current_block.clone();
            self.body.push_str(&format!("  br label %{merge_label}\n"));

            self.body.push_str(&format!("{else_label}:\n"));
            self.current_block = else_label;
            let else_value = self.expression(else_branch)?;
            let else_end = self.current_block.clone();
            self.body.push_str(&format!("  br label %{merge_label}\n"));

            self.body.push_str(&format!("{merge_label}:\n"));
            self.current_block = merge_label;
            let result = self.name();
            self.body.push_str(&format!(
                "  {result} = phi double [{then_value}, %{then_end}], [{else_value}, %{else_end}]\n"
            ));
            Ok(result)
        }
        fn block(&mut self, prefix: &str) -> String {
            let name = format!("{prefix}{}", self.next_block);
            self.next_block += 1;
            name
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
        next_block: 0,
        current_block: "entry".into(),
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
    // SAFETY: `emit_ir` accepts only this compiler's expression AST and creates
    // the no-argument, double-returning @main signature used below. LLVM verifies
    // its generated arithmetic, comparisons, branches, and phi nodes; the module
    // contains no user-supplied IR, pointers, or external calls.
    let value = unsafe { engine.run_function(function, &[]) };
    Ok(value.as_float(&context.f64_type()))
}

fn run_repl() -> ExitCode {
    let stdin = io::stdin();
    let mut runtime = Runtime::default();
    let mut had_error = false;
    for line in stdin.lock().lines() {
        let source = match line {
            Ok(source) => source,
            Err(error) => {
                eprintln!("input: {error}");
                return ExitCode::FAILURE;
            }
        };
        // Standalone comments produce no parse events; treat them like blank REPL lines.
        if source.trim().is_empty() || source.trim_start().starts_with('#') {
            continue;
        }
        let item = match parse_item(&source) {
            Ok(item) => item,
            Err(error) => {
                eprintln!("{error}");
                had_error = true;
                continue;
            }
        };
        match runtime.execute_item(&item) {
            Ok(Some(value)) => println!("{value}"),
            Ok(None) => match &item {
                TopLevelItem::Definition(definition) => {
                    println!("defined function {:?}", definition.prototype.name)
                }
                TopLevelItem::External(declaration) => {
                    println!("declared external {:?}", declaration.prototype.name)
                }
                TopLevelItem::Expression(_) => unreachable!("expressions return a value"),
            },
            Err(error) => {
                eprintln!("semantic: {error}");
                had_error = true;
            }
        }
    }
    if had_error {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| "run".into());
    if mode == "repl" {
        return run_repl();
    }
    let source = match args.next() {
        Some(source) => source,
        None => {
            eprintln!(
                "usage: kaleidoscope [run|ast|ir|jit] '<top-level item>' | kaleidoscope repl"
            );
            return ExitCode::FAILURE;
        }
    };
    let item = match parse_item(&source) {
        Ok(item) => item,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    match mode.as_str() {
        "ast" => {
            println!("{item:#?}");
            ExitCode::SUCCESS
        }
        "run" => {
            let mut runtime = Runtime::default();
            match runtime.execute_item(&item) {
                Ok(Some(value)) => {
                    println!("{value}");
                    ExitCode::SUCCESS
                }
                Ok(None) => match &item {
                    TopLevelItem::Definition(definition) => {
                        println!("defined function {:?}", definition.prototype.name);
                        ExitCode::SUCCESS
                    }
                    TopLevelItem::External(declaration) => {
                        println!("declared external {:?}", declaration.prototype.name);
                        ExitCode::SUCCESS
                    }
                    TopLevelItem::Expression(_) => unreachable!("expressions return a value"),
                },
                Err(error) => {
                    eprintln!("semantic: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        "ir" => match item {
            TopLevelItem::Expression(expression) => match emit_ir(&expression) {
                Ok(ir) => {
                    #[cfg(feature = "llvm")]
                    if let Err(error) = verify_ir(&ir) {
                        eprintln!("LLVM verification: {error}");
                        return ExitCode::FAILURE;
                    }
                    print!("{ir}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("IR: {error}");
                    ExitCode::FAILURE
                }
            },
            _ => {
                eprintln!("IR mode currently accepts expression items only");
                ExitCode::FAILURE
            }
        },
        "jit" => match item {
            TopLevelItem::Expression(expression) => {
                #[cfg(feature = "llvm")]
                {
                    // Reject unsupported constructs before reference evaluation can run them.
                    match emit_ir(&expression)
                        .and_then(|_| eval(&expression, &mut HashMap::new()))
                        .and_then(|_| execute_ir(&expression))
                    {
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
                    let _ = expression;
                    eprintln!("JIT execution requires the optional 'llvm' feature");
                    ExitCode::FAILURE
                }
            }
            _ => {
                eprintln!("JIT mode currently accepts expression items only");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("unknown mode {mode:?}; use run, ast, ir, jit, or repl");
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

    fn shift_reduce_conflicts(grammar: &str) -> usize {
        let error = match ParserPlan::build(grammar) {
            Ok(_) => panic!("expected a parser-generation conflict"),
            Err(error) => error,
        };
        let ParserBuildError::Conflict { diagnostics } = error else {
            panic!("expected ParserBuildError::Conflict, got {error:?}")
        };
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind == ParserConflictKind::ShiftReduce)
            .count()
    }

    fn assert_generator_ready(name: &str, grammar: &str) {
        if let Err(error) = ParserPlan::build(grammar) {
            panic!("{name} should generate: {error:?}");
        }
    }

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
        assert!(shift_reduce_conflicts(include_str!("../fixtures/functions-calls.pyglot")) > 1);
        assert!(
            shift_reduce_conflicts(include_str!(
                "../fixtures/functions-unseparated-body-minimal.pyglot"
            )) > 0
        );
    }

    #[test]
    fn top_level_functions_calls_and_low_precedence_conditional_are_generated() {
        assert_generator_ready(
            "single-item functions/calls",
            include_str!("../fixtures/functions-calls-top-level.pyglot"),
        );
        assert_generator_ready(
            "low-precedence conditional",
            include_str!("../fixtures/conditional-low-precedence.pyglot"),
        );
        assert_generator_ready(
            "combined single-item functions/calls/conditional",
            include_str!("../fixtures/functions-conditional-top-level.pyglot"),
        );
    }

    #[test]
    fn factor_level_conditional_reports_conflict_and_minimal_witness() {
        assert!(
            shift_reduce_conflicts(include_str!(
                "../fixtures/conditional-expression-conflict.pyglot"
            )) > 1
        );
        assert!(
            shift_reduce_conflicts(include_str!(
                "../fixtures/conditional-factor-minimal.pyglot"
            )) > 0
        );
    }
    #[test]
    fn generated_parse_and_interpret_arithmetic() {
        let x = parse("2 + 3 * 4").unwrap();
        assert_eq!(eval(&x, &mut HashMap::new()).unwrap(), 14.0);
    }

    #[test]
    fn conditionals_bind_weakly_and_parentheses_enable_arithmetic_use() {
        let conditional = parse("if 1 then 2 else 3 + 4").unwrap();
        assert!(matches!(conditional.kind, ExprKind::Conditional(_, _, _)));
        assert_eq!(eval(&conditional, &mut HashMap::new()).unwrap(), 2.0);

        let grouped = parse("(if 1 then 2 else 3) + 4").unwrap();
        assert_eq!(eval(&grouped, &mut HashMap::new()).unwrap(), 6.0);
    }

    #[test]
    fn conditionals_evaluate_only_the_selected_branch_and_nest() {
        for (source, expected) in [
            ("if 1 then 11 else 1 / 0", 11.0),
            ("if 0 then 1 / 0 else 22", 22.0),
            ("if 0 then 99 else if 1 then 24 else 90", 24.0),
            ("if (1e308 * 1e308 - 1e308 * 1e308) then 1 else 2", 2.0),
        ] {
            let expression = parse(source).unwrap();
            assert_eq!(
                eval(&expression, &mut HashMap::new()).unwrap(),
                expected,
                "source: {source}"
            );
        }
    }

    #[test]
    fn conditional_source_range_covers_keyword_through_else_value() {
        let source = "# 🌈\nif 1 then 2 else 3 + 4";
        let expression = parse(source).unwrap();
        let ExprKind::Conditional(_, _, else_branch) = &expression.kind else {
            panic!("expected a conditional root")
        };
        assert_eq!(
            &source[expression.range.start..expression.range.end],
            "if 1 then 2 else 3 + 4"
        );
        assert_eq!(
            &source[else_branch.range.start..else_branch.range.end],
            "3 + 4"
        );
    }

    #[test]
    fn malformed_conditional_boundaries_are_syntax_errors() {
        for source in [
            "if 1 2 else 3",
            "if 1 then 2 3",
            "if 1 then 2 else 3 +",
            "(if 1 then 2 else 3",
        ] {
            let error = parse(source).unwrap_err();
            assert!(error.contains("syntax"), "source: {source}; error: {error}");
        }
    }

    #[test]
    fn conditional_keywords_do_not_capture_longer_identifiers() {
        let spec = lexer_source::parse(LEXER).unwrap();
        let plan = GlobalScannerPlan::build_default(&spec).unwrap();
        let mut scanner = GlobalScanner::new("if iffy then thenx else elsewhere", &plan);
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
                ("IF".into(), "if".into()),
                ("IDENT".into(), "iffy".into()),
                ("THEN".into(), "then".into()),
                ("IDENT".into(), "thenx".into()),
                ("ELSE".into(), "else".into()),
                ("IDENT".into(), "elsewhere".into()),
            ]
        );
    }

    #[test]
    fn active_definition_keywords_do_not_capture_longer_identifiers() {
        let spec = lexer_source::parse(LEXER).unwrap();
        let plan = GlobalScannerPlan::build_default(&spec).unwrap();
        let mut scanner = GlobalScanner::new("def define extern external", &plan);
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
                ("DEF".into(), "def".into()),
                ("IDENT".into(), "define".into()),
                ("EXTERN".into(), "extern".into()),
                ("IDENT".into(), "external".into()),
            ]
        );
    }

    #[test]
    fn control_keywords_do_not_capture_longer_identifiers() {
        let spec = lexer_source::parse(LEXER).unwrap();
        let plan = GlobalScannerPlan::build_default(&spec).unwrap();
        let mut scanner = GlobalScanner::new("for format in inside var variable", &plan);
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
                ("FOR".into(), "for".into()),
                ("IDENT".into(), "format".into()),
                ("IN".into(), "in".into()),
                ("IDENT".into(), "inside".into()),
                ("VAR".into(), "var".into()),
                ("IDENT".into(), "variable".into()),
            ]
        );
    }

    #[test]
    fn conditional_ir_uses_a_branch_and_phi_merge() {
        let ir = emit_ir(&parse("if 1 then 2 else 3").unwrap()).unwrap();
        assert!(ir.contains("fcmp one double 1.0, 0.0"));
        assert!(ir.contains("br i1 %v0, label %if.then0, label %if.else1"));
        assert!(ir.contains("phi double [2.0, %if.then0], [3.0, %if.else1]"));
    }
    #[test]
    fn comparison_and_for_syntax_build_typed_nodes_with_source_ranges() {
        let source = "for i = 1, i < 5, 2 in i * 2";
        let expression = parse(source).unwrap();
        assert_eq!(
            &source[expression.range.start..expression.range.end],
            source
        );
        let ExprKind::For {
            variable,
            start,
            condition,
            step,
            body,
        } = &expression.kind
        else {
            panic!("expected for expression")
        };
        assert_eq!(variable, "i");
        assert!(matches!(&start.kind, ExprKind::Number(value) if *value == 1.0));
        assert!(matches!(&condition.kind, ExprKind::Binary('<', _, _)));
        assert!(matches!(
            step.as_deref().map(|step| &step.kind),
            Some(ExprKind::Number(value)) if *value == 2.0
        ));
        assert!(matches!(&body.kind, ExprKind::Binary('*', _, _)));

        let default_step = parse("for j = 0, j < 1 in j").unwrap();
        assert!(matches!(
            default_step.kind,
            ExprKind::For { step: None, .. }
        ));
        assert!(matches!(
            parse("1 < 2").unwrap().kind,
            ExprKind::Binary('<', _, _)
        ));
        assert!(parse("1 < 2 < 3").unwrap_err().contains("syntax"));
    }

    #[test]
    fn var_and_assignment_syntax_build_typed_nodes_with_source_ranges() {
        let source = "var x = 1, y = x + 2, z in y = z = x";
        let expression = parse(source).unwrap();
        assert_eq!(
            &source[expression.range.start..expression.range.end],
            source
        );
        let ExprKind::Var { bindings, body } = &expression.kind else {
            panic!("expected a var expression")
        };
        assert_eq!(bindings.len(), 3);
        assert_eq!(
            &source[bindings[0].range.start..bindings[0].range.end],
            "x = 1"
        );
        assert_eq!(
            &source[bindings[1].range.start..bindings[1].range.end],
            "y = x + 2"
        );
        assert_eq!(&source[bindings[2].range.start..bindings[2].range.end], "z");
        assert!(matches!(
            bindings[0].initializer.as_ref().map(|value| &value.kind),
            Some(ExprKind::Number(value)) if *value == 1.0
        ));
        assert!(matches!(
            bindings[1].initializer.as_ref().map(|value| &value.kind),
            Some(ExprKind::Binary('+', _, _))
        ));
        assert!(bindings[2].initializer.is_none());
        assert_eq!(&source[body.range.start..body.range.end], "y = z = x");
        let ExprKind::Assign { variable, value } = &body.kind else {
            panic!("expected an assignment")
        };
        assert_eq!(variable, "y");
        assert!(matches!(
            &value.kind,
            ExprKind::Assign { variable, value }
                if variable == "z" && matches!(&value.kind, ExprKind::Variable(name) if name == "x")
        ));
        assert!(parse("x + y = 1").unwrap_err().contains("syntax"));
        assert!(parse("f() = 1").unwrap_err().contains("syntax"));
    }

    #[test]
    fn malformed_var_binding_lists_are_syntax_errors() {
        for source in ["var x = 1, in x", "var x = 1 in", "var in 1"] {
            assert!(
                parse(source).unwrap_err().contains("syntax"),
                "source: {source}"
            );
        }
    }

    #[test]
    fn malformed_for_headers_are_syntax_errors() {
        for source in [
            "for i = 0 i < 2 in i",
            "for i = 0, i < 2, in i",
            "for i = 0, i < 2 in",
        ] {
            assert!(
                parse(source).unwrap_err().contains("syntax"),
                "source: {source}"
            );
        }
    }

    #[test]
    fn comparison_results_are_numeric_and_nan_is_false() {
        assert_eq!(
            eval(&parse("1 < 2").unwrap(), &mut HashMap::new()).unwrap(),
            1.0
        );
        assert_eq!(
            eval(&parse("2 < 1").unwrap(), &mut HashMap::new()).unwrap(),
            0.0
        );
        assert_eq!(
            eval(&parse("1 + 2 < 2 * 2").unwrap(), &mut HashMap::new()).unwrap(),
            1.0
        );
        assert_eq!(
            eval(
                &parse("1e308 * 1e308 - 1e308 * 1e308 < 0").unwrap(),
                &mut HashMap::new()
            )
            .unwrap(),
            0.0
        );
    }

    #[test]
    fn assignments_require_existing_bindings_and_return_the_new_value() {
        let runtime = Runtime::default();
        let mut environment = HashMap::from([("item".to_owned(), 3.0)]);
        let assignment = parse("item = item + 1").unwrap();
        assert_eq!(
            eval_with_runtime(&assignment, &mut environment, &runtime, 0).unwrap(),
            4.0
        );
        assert_eq!(environment.get("item"), Some(&4.0));

        let unknown_target = parse("missing = 1").unwrap();
        assert!(
            eval_with_runtime(&unknown_target, &mut environment, &runtime, 0)
                .unwrap_err()
                .contains("unknown variable")
        );
        let failed_value = parse("item = missing").unwrap();
        assert!(
            eval_with_runtime(&failed_value, &mut environment, &runtime, 0)
                .unwrap_err()
                .contains("unknown variable")
        );
        assert_eq!(environment.get("item"), Some(&4.0));
    }

    #[test]
    fn var_bindings_initialize_sequentially_default_zero_and_restore_scope() {
        let runtime = Runtime::default();
        let mut environment = HashMap::from([
            ("x".to_owned(), 9.0),
            ("y".to_owned(), 20.0),
            ("i".to_owned(), 7.0),
        ]);
        let sequential = parse("var x = x + 1, y = x + 2, z in x + y + z").unwrap();
        assert_eq!(
            eval_with_runtime(&sequential, &mut environment, &runtime, 0).unwrap(),
            22.0
        );
        assert_eq!(environment.get("x"), Some(&9.0));
        assert_eq!(environment.get("y"), Some(&20.0));
        let same_name_initializer = parse("var x = x + 1 in x").unwrap();
        assert_eq!(
            eval_with_runtime(&same_name_initializer, &mut environment, &runtime, 0).unwrap(),
            10.0
        );
        assert_eq!(environment.get("x"), Some(&9.0));

        let default_zero = parse("var x, y = x + 2 in x + y").unwrap();
        assert_eq!(
            eval_with_runtime(&default_zero, &mut environment, &runtime, 0).unwrap(),
            2.0
        );
        let duplicate = parse("var x = 1, x = x + 1 in x").unwrap();
        assert_eq!(
            eval_with_runtime(&duplicate, &mut environment, &runtime, 0).unwrap(),
            2.0
        );
        let nested = parse("var x = 1 in (var x = 2 in x) + x").unwrap();
        assert_eq!(
            eval_with_runtime(&nested, &mut environment, &runtime, 0).unwrap(),
            3.0
        );
        let chained_assignment = parse("var x = 0, y = 0 in (x = y = 5) + x + y").unwrap();
        assert_eq!(
            eval_with_runtime(&chained_assignment, &mut environment, &runtime, 0).unwrap(),
            15.0
        );
        let mutating_loop = parse("var i = 9 in for i = 0, i < 2 in i = i + 1").unwrap();
        assert_eq!(
            eval_with_runtime(&mutating_loop, &mut environment, &runtime, 0).unwrap(),
            0.0
        );
        assert_eq!(environment.get("i"), Some(&7.0));

        for source in [
            "var x = 1, y = missing in 0",
            "var x = 1 in missing",
            "var x = 1 in x = missing",
            "var x = 1 in var x = 2 in missing",
        ] {
            let failing = parse(source).unwrap();
            assert!(eval_with_runtime(&failing, &mut environment, &runtime, 0)
                .unwrap_err()
                .contains("unknown variable"));
            assert_eq!(environment.get("x"), Some(&9.0), "source: {source}");
            assert_eq!(environment.get("y"), Some(&20.0), "source: {source}");
            assert_eq!(environment.get("i"), Some(&7.0), "source: {source}");
        }
    }

    #[test]
    fn scope_errors_restore_local_names_without_rolling_back_outer_mutations() {
        let runtime = Runtime::default();
        let mut environment = HashMap::from([("outer".to_owned(), 1.0), ("i".to_owned(), 9.0)]);
        for (source, expected_outer, scoped_names) in [
            (
                "var local = 0 in (outer = 2) + missing",
                2.0,
                Some(["local", "later"]),
            ),
            (
                "var local = 0, later = (outer = 3) + missing in later",
                3.0,
                Some(["local", "later"]),
            ),
            ("for i = 0, i < 2 in (outer = 4) + missing", 4.0, None),
        ] {
            let failing = parse(source).unwrap();
            assert!(eval_with_runtime(&failing, &mut environment, &runtime, 0)
                .unwrap_err()
                .contains("unknown variable"));
            assert_eq!(environment.get("outer"), Some(&expected_outer), "{source}");
            assert_eq!(environment.get("i"), Some(&9.0), "{source}");
            if let Some(scoped_names) = scoped_names {
                for name in scoped_names {
                    assert!(
                        !environment.contains_key(name),
                        "{name} leaked from {source}"
                    );
                }
            }
        }
    }

    #[test]
    fn for_loop_scopes_restore_shadowed_names_even_on_errors() {
        let runtime = Runtime::default();
        let expression = parse("for i = i + 1, i < 12 in i").unwrap();
        let mut environment = HashMap::from([("i".to_owned(), 9.0)]);
        assert_eq!(
            eval_with_runtime(&expression, &mut environment, &runtime, 0).unwrap(),
            0.0
        );
        assert_eq!(environment.get("i"), Some(&9.0));

        for source in [
            "for i = missing, i < 2 in 0",
            "for i = 0, missing in 0",
            "for i = 0, i < 2, missing in 0",
            "for i = 0, i < 2 in missing",
        ] {
            let failing = parse(source).unwrap();
            assert!(eval_with_runtime(&failing, &mut environment, &runtime, 0)
                .unwrap_err()
                .contains("unknown variable"));
            assert_eq!(environment.get("i"), Some(&9.0), "source: {source}");
        }

        let nested_failure = parse("for i = 0, i < 2 in for i = 0, i < 2 in missing").unwrap();
        assert!(
            eval_with_runtime(&nested_failure, &mut environment, &runtime, 0)
                .unwrap_err()
                .contains("unknown variable")
        );
        assert_eq!(environment.get("i"), Some(&9.0));

        let mut empty_environment = HashMap::new();
        let no_shadow = parse("for i = 0, i < 2 in i").unwrap();
        eval_with_runtime(&no_shadow, &mut empty_environment, &runtime, 0).unwrap();
        assert!(!empty_environment.contains_key("i"));
    }

    #[test]
    fn for_loops_reject_nonprogress_and_bound_execution() {
        let runtime = Runtime::default();
        let stationary = parse("for i = 0, 1, 0 in 0").unwrap();
        assert!(runtime
            .evaluate(&stationary)
            .unwrap_err()
            .contains("did not advance"));

        let nan_step = parse("for i = 0, 1, 1e308 * 1e308 - 1e308 * 1e308 in 0").unwrap();
        assert!(runtime
            .evaluate(&nan_step)
            .unwrap_err()
            .contains("did not advance"));

        let unbounded = parse("for i = 0, 1, -1 in 0").unwrap();
        assert!(runtime
            .evaluate(&unbounded)
            .unwrap_err()
            .contains("total loop budget of 100000 iterations"));

        let nested = parse("for i = 0, i < 500 in for j = 0, j < 500 in 0").unwrap();
        assert!(runtime
            .evaluate(&nested)
            .unwrap_err()
            .contains("total loop budget of 100000 iterations"));
    }

    #[test]
    fn loop_budget_is_shared_across_function_calls() {
        let mut runtime = Runtime::default();
        let TopLevelItem::Definition(definition) =
            parse_item("def spin(n) for j = 0, j < n in 0").unwrap()
        else {
            panic!("expected a function definition")
        };
        runtime.define(definition).unwrap();
        let expression = parse("for i = 0, i < 200 in spin(600)").unwrap();
        assert!(runtime
            .evaluate(&expression)
            .unwrap_err()
            .contains("total loop budget of 100000 iterations"));
    }

    #[test]
    fn loop_budget_resets_for_each_top_level_expression() {
        let runtime = Runtime::default();
        let expression = parse("for i = 0, i < 60000 in 0").unwrap();
        assert_eq!(runtime.evaluate(&expression).unwrap(), 0.0);
        assert_eq!(runtime.evaluate(&expression).unwrap(), 0.0);
    }

    #[test]
    fn for_loops_and_function_calls_are_outside_expression_ir_emission() {
        let expression = parse("for i = 0, i < 1 in i").unwrap();
        assert!(emit_ir(&expression)
            .unwrap_err()
            .contains("IR emission for for/in loops is not implemented"));
    }

    #[test]
    fn mutable_variable_nodes_are_outside_expression_ir_emission() {
        let var_expression = parse("var x = 1 in x").unwrap();
        assert!(emit_ir(&var_expression)
            .unwrap_err()
            .contains("IR emission for var/in is not implemented"));
        let assignment = parse("x = 1").unwrap();
        assert!(emit_ir(&assignment)
            .unwrap_err()
            .contains("IR emission for assignment is not implemented"));
    }

    #[test]
    fn comparison_ir_lowers_boolean_to_double() {
        let ir = emit_ir(&parse("1 < 2").unwrap()).unwrap();
        assert!(ir.contains("fcmp olt double 1.0, 2.0"));
        assert!(ir.contains("uitofp i1 %v0 to double"));
    }

    #[test]
    fn function_syntax_builds_prototypes_definitions_and_calls() {
        let source = "def add(lhs, rhs) lhs + rhs";
        let TopLevelItem::Definition(definition) = parse_item(source).unwrap() else {
            panic!("expected a definition")
        };
        assert_eq!(definition.prototype.name, "add");
        assert_eq!(definition.prototype.parameters, ["lhs", "rhs"]);
        assert_eq!(
            &source[definition.prototype.range.start..definition.prototype.range.end],
            "add(lhs, rhs)"
        );
        assert_eq!(
            &source[definition.range.start..definition.range.end],
            source
        );
        assert!(matches!(definition.body.kind, ExprKind::Binary('+', _, _)));

        let TopLevelItem::Definition(zero) = parse_item("def zero() 7").unwrap() else {
            panic!("expected a zero-parameter definition")
        };
        assert!(zero.prototype.parameters.is_empty());

        let external_source = "extern sin(x)";
        let TopLevelItem::External(external) = parse_item(external_source).unwrap() else {
            panic!("expected an external declaration")
        };
        assert_eq!(
            &external_source[external.range.start..external.range.end],
            external_source
        );
        assert_eq!(external.prototype.name, "sin");
        assert_eq!(external.prototype.parameters, ["x"]);

        let call_source = "add(2, 3)";
        let TopLevelItem::Expression(call) = parse_item(call_source).unwrap() else {
            panic!("expected a call expression")
        };
        assert_eq!(&call_source[call.range.start..call.range.end], call_source);
        let ExprKind::Call(name, arguments) = call.kind else {
            panic!("expected call node")
        };
        assert_eq!(name, "add");
        assert_eq!(arguments.len(), 2);

        let TopLevelItem::Expression(empty_call) = parse_item("zero()").unwrap() else {
            panic!("expected a zero-argument call")
        };
        assert!(matches!(empty_call.kind, ExprKind::Call(_, ref args) if args.is_empty()));
    }

    #[test]
    fn interpreter_persists_definitions_and_evaluates_recursive_calls() {
        let mut runtime = Runtime::default();
        let definition = parse_item("def add(lhs, rhs) lhs + rhs").unwrap();
        assert_eq!(runtime.execute_item(&definition).unwrap(), None);
        let expression = parse_item("add(2, 3 * 4)").unwrap();
        assert_eq!(runtime.execute_item(&expression).unwrap(), Some(14.0));

        let factorial = parse_item("def fact(n) if n then n * fact(n - 1) else 1").unwrap();
        runtime.execute_item(&factorial).unwrap();
        let call = parse_item("fact(6)").unwrap();
        assert_eq!(runtime.execute_item(&call).unwrap(), Some(720.0));
    }

    #[test]
    fn external_declarations_require_a_binding_and_can_bind_host_functions() {
        fn twice(arguments: &[f64]) -> Result<f64, String> {
            Ok(arguments[0] * 2.0)
        }

        let mut with_builtin = Runtime::default();
        let wrong_builtin_arity = parse_item("extern sin(x, y)").unwrap();
        assert!(with_builtin
            .execute_item(&wrong_builtin_arity)
            .unwrap_err()
            .contains("host binding accepts 1"));

        let mut runtime = Runtime::default();
        let external = parse_item("extern pending(x)").unwrap();
        runtime.execute_item(&external).unwrap();
        let call = parse_item("pending(3)").unwrap();
        assert!(runtime
            .evaluate(match &call {
                TopLevelItem::Expression(expression) => expression,
                _ => unreachable!(),
            })
            .unwrap_err()
            .contains("no host binding"));

        let external = parse_item("extern twice(x)").unwrap();
        runtime.execute_item(&external).unwrap();
        assert!(runtime
            .bind_external("twice", 2, twice)
            .unwrap_err()
            .contains("host binding for \"twice\" has arity 2"));
        runtime.bind_external("twice", 1, twice).unwrap();
        assert!(runtime.bind_external("twice", 1, twice).is_err());
        let call = parse_item("twice(21)").unwrap();
        assert_eq!(runtime.execute_item(&call).unwrap(), Some(42.0));

        let external = parse_item("extern sin(x)").unwrap();
        runtime.execute_item(&external).unwrap();
        let call = parse_item("sin(0)").unwrap();
        assert_eq!(runtime.execute_item(&call).unwrap(), Some(0.0));
    }

    #[test]
    fn function_calls_report_unknown_names_arity_and_invalid_prototypes() {
        let mut runtime = Runtime::default();
        let unknown = parse_item("missing(1)").unwrap();
        assert!(runtime
            .execute_item(&unknown)
            .unwrap_err()
            .contains("unknown function"));

        let definition = parse_item("def add(x, y) x + y").unwrap();
        runtime.execute_item(&definition).unwrap();
        let wrong_arity = parse_item("add(1)").unwrap();
        assert!(runtime
            .execute_item(&wrong_arity)
            .unwrap_err()
            .contains("expects 2 argument(s), got 1"));

        let duplicate_parameter = parse_item("def bad(x, x) x").unwrap();
        assert!(runtime
            .execute_item(&duplicate_parameter)
            .unwrap_err()
            .contains("duplicate parameter"));

        let mismatched_external = parse_item("extern add(x)").unwrap();
        assert!(runtime
            .execute_item(&mismatched_external)
            .unwrap_err()
            .contains("disagrees with its definition arity"));

        let first_definition = parse_item("def once(x) x").unwrap();
        runtime.execute_item(&first_definition).unwrap();
        let duplicate_definition = parse_item("def once(x) x + 1").unwrap();
        assert!(runtime
            .execute_item(&duplicate_definition)
            .unwrap_err()
            .contains("already defined"));
    }

    #[test]
    fn malformed_call_and_prototype_boundaries_are_syntax_errors() {
        for source in ["f(1,)", "f(1,", "def f(x,) x", "def f(x) x y"] {
            let error = parse_item(source).unwrap_err();
            assert!(error.contains("syntax"), "source: {source}; error: {error}");
        }
    }

    #[test]
    fn matching_definition_is_preferred_over_declared_host_external() {
        let mut runtime = Runtime::default();
        let external = parse_item("extern sin(x)").unwrap();
        runtime.execute_item(&external).unwrap();
        let definition = parse_item("def sin(x) x + 1").unwrap();
        runtime.execute_item(&definition).unwrap();
        let call = parse_item("sin(3)").unwrap();
        assert_eq!(runtime.execute_item(&call).unwrap(), Some(4.0));
    }

    #[test]
    fn function_call_depth_is_bounded() {
        let mut runtime = Runtime::default();
        let loop_definition = parse_item("def loop(x) loop(x)").unwrap();
        runtime.execute_item(&loop_definition).unwrap();
        let expression = parse_item("loop(1)").unwrap();
        assert!(runtime
            .execute_item(&expression)
            .unwrap_err()
            .contains("maximum call depth"));
    }

    #[test]
    fn unary_ir_uses_fneg_to_preserve_negative_zero() {
        let ir = emit_ir(&parse("-0").unwrap()).unwrap();
        assert!(ir.contains("fneg double 0.0"));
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
    fn function_calls_are_explicitly_outside_expression_ir_emission() {
        let expression = parse("add(2, 3)").unwrap();
        assert!(emit_ir(&expression)
            .unwrap_err()
            .contains("IR emission for function calls is not implemented"));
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
        verify_ir(&emit_ir(&parse("1 < 2").unwrap()).unwrap()).unwrap();
    }
    #[cfg(feature = "llvm")]
    #[test]
    fn llvm_jit_matches_the_interpreter_for_the_supported_subset() {
        for source in [
            "2 + 3 * 4",
            "-(2 + 3) * 4",
            "-0",
            "10 - 3 - 2",
            "24 / 4 / 2",
            "1 < 2",
            "2 < 1",
            "1e308 * 1e308 - 1e308 * 1e308 < 0",
            "if 1 < 2 then 7 else 9",
            "if 1 then 11 else 1 / 0",
            "if 0 then 1 / 0 else 22",
            "if 0 then 99 else if 1 then 24 else 90",
            "if (1e308 * 1e308 - 1e308 * 1e308) then 1 else 2",
            "(if 1 then 2 else 3) + 4",
        ] {
            let expression = parse(source).unwrap();
            let interpreted = eval(&expression, &mut HashMap::new()).unwrap();
            let compiled = execute_ir(&expression).unwrap();
            assert_eq!(
                compiled.to_bits(),
                interpreted.to_bits(),
                "source: {source}"
            );
        }
    }
}
