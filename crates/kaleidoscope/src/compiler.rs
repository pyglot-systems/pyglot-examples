//! Application-owned semantic checks and LLVM IR lowering for Kaleidoscope's
//! compiled subset. The parser and interpreter remain independent references;
//! LLVM is only used to verify and execute the text generated here.

use std::collections::{HashMap, HashSet};

use super::{validate_prototype, Expr, ExprKind, FunctionDefinition, Runtime, SourceRange};

// A source identifier cannot contain `.`, so user functions cannot collide with
// the synthetic entry point in a multi-function JIT module.
#[cfg(any(feature = "llvm", test))]
const PROGRAM_ENTRY_NAME: &str = ".kaleidoscope.entry";

#[derive(Clone, Copy)]
enum FunctionAvailability {
    Defined,
    External,
}

#[derive(Clone, Copy)]
struct FunctionSignature {
    arity: usize,
    availability: FunctionAvailability,
}

#[derive(Debug)]
enum SemanticError {
    InvalidPrototype(String),
    UnknownVariable {
        name: String,
        range: SourceRange,
    },
    UnknownFunction {
        name: String,
        range: SourceRange,
    },
    ArityMismatch {
        name: String,
        expected: usize,
        actual: usize,
        range: SourceRange,
    },
    ExternalCallUnavailable {
        name: String,
        range: SourceRange,
    },
    UnsupportedForm {
        name: &'static str,
        range: SourceRange,
    },
}

impl std::fmt::Display for SemanticError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPrototype(message) => formatter.write_str(message),
            Self::UnknownVariable { name, range } => write!(
                formatter,
                "unknown variable {name:?} at bytes {}..{}",
                range.start, range.end
            ),
            Self::UnknownFunction { name, range } => write!(
                formatter,
                "unknown function {name:?} at bytes {}..{}",
                range.start, range.end
            ),
            Self::ArityMismatch {
                name,
                expected,
                actual,
                range,
            } => write!(
                formatter,
                "function {name:?} expects {expected} argument(s), got {actual} at bytes {}..{}",
                range.start, range.end
            ),
            Self::ExternalCallUnavailable { name, range } => write!(
                formatter,
                "external function {name:?} has no LLVM binding at bytes {}..{}",
                range.start, range.end
            ),
            Self::UnsupportedForm { name, range } => write!(
                formatter,
                "LLVM lowering for {name} is not implemented at bytes {}..{}",
                range.start, range.end
            ),
        }
    }
}

/// Check every stored body and the current expression before emitting any IR.
///
/// This is deliberately a small compiler contract, not a second interpreter:
/// it checks lexical bindings and callable signatures, then rejects AST forms
/// that have no LLVM lowering. Recursive definitions work because all stored
/// signatures are collected before any body is checked.
fn check_program(runtime: &Runtime, expression: &Expr) -> Result<HashSet<String>, SemanticError> {
    let mut signatures = HashMap::new();
    for (name, external) in &runtime.externals {
        signatures.insert(
            name.clone(),
            FunctionSignature {
                arity: external.parameters.len(),
                availability: FunctionAvailability::External,
            },
        );
    }

    let mut definitions = runtime.functions.iter().collect::<Vec<_>>();
    definitions.sort_by(|(left, _), (right, _)| left.cmp(right));
    for (name, definition) in &definitions {
        validate_prototype(&definition.prototype).map_err(SemanticError::InvalidPrototype)?;
        signatures.insert(
            name.to_string(),
            FunctionSignature {
                arity: definition.prototype.parameters.len(),
                availability: FunctionAvailability::Defined,
            },
        );
    }

    for (_, definition) in &definitions {
        let mut variables = definition
            .prototype
            .parameters
            .iter()
            .cloned()
            .collect::<HashSet<_>>();
        check_expression(&definition.body, &mut variables, &signatures)?;
    }
    check_expression(expression, &mut HashSet::new(), &signatures)?;

    Ok(definitions
        .into_iter()
        .map(|(name, _)| name.clone())
        .collect())
}

fn check_expression(
    expression: &Expr,
    variables: &mut HashSet<String>,
    functions: &HashMap<String, FunctionSignature>,
) -> Result<(), SemanticError> {
    match &expression.kind {
        ExprKind::Number(_) => Ok(()),
        ExprKind::Variable(name) => {
            if variables.contains(name) {
                Ok(())
            } else {
                Err(SemanticError::UnknownVariable {
                    name: name.clone(),
                    range: expression.range,
                })
            }
        }
        ExprKind::Unary(value) | ExprKind::Group(value) => {
            check_expression(value, variables, functions)
        }
        ExprKind::Binary(_, left, right) => {
            check_expression(left, variables, functions)?;
            check_expression(right, variables, functions)
        }
        ExprKind::Conditional(condition, then_branch, else_branch) => {
            check_expression(condition, variables, functions)?;
            check_expression(then_branch, variables, functions)?;
            check_expression(else_branch, variables, functions)
        }
        ExprKind::Call(name, arguments) => {
            let Some(signature) = functions.get(name) else {
                return Err(SemanticError::UnknownFunction {
                    name: name.clone(),
                    range: expression.range,
                });
            };
            if arguments.len() != signature.arity {
                return Err(SemanticError::ArityMismatch {
                    name: name.clone(),
                    expected: signature.arity,
                    actual: arguments.len(),
                    range: expression.range,
                });
            }
            if matches!(signature.availability, FunctionAvailability::External) {
                return Err(SemanticError::ExternalCallUnavailable {
                    name: name.clone(),
                    range: expression.range,
                });
            }
            for argument in arguments {
                check_expression(argument, variables, functions)?;
            }
            Ok(())
        }
        ExprKind::For {
            variable,
            start,
            condition,
            step,
            body,
        } => {
            // The initializer is outside the induction-variable scope. The body,
            // step, and post-update condition see the temporary loop binding.
            check_expression(start, variables, functions)?;
            let inserted = variables.insert(variable.clone());
            let result = (|| {
                check_expression(body, variables, functions)?;
                if let Some(step) = step {
                    check_expression(step, variables, functions)?;
                }
                check_expression(condition, variables, functions)
            })();
            if inserted {
                variables.remove(variable);
            }
            result
        }
        ExprKind::Assign { .. } => Err(SemanticError::UnsupportedForm {
            name: "assignment",
            range: expression.range,
        }),
        ExprKind::Var { .. } => Err(SemanticError::UnsupportedForm {
            name: "var/in",
            range: expression.range,
        }),
    }
}

struct FunctionEmitter<'a> {
    body: String,
    next_value: usize,
    next_block: usize,
    next_loop: usize,
    current_block: String,
    variables: HashMap<String, String>,
    defined_functions: &'a HashSet<String>,
}

impl<'a> FunctionEmitter<'a> {
    fn new(defined_functions: &'a HashSet<String>, variables: HashMap<String, String>) -> Self {
        Self {
            body: String::new(),
            next_value: 0,
            next_block: 0,
            next_loop: 0,
            current_block: "entry".into(),
            variables,
            defined_functions,
        }
    }

    fn expression(&mut self, expression: &Expr) -> Result<String, String> {
        match &expression.kind {
            ExprKind::Number(value) => Ok(float_literal(*value)),
            ExprKind::Variable(name) => self
                .variables
                .get(name)
                .cloned()
                .ok_or_else(|| format!("compiler semantic check missed variable {name:?}")),
            ExprKind::Group(value) => self.expression(value),
            ExprKind::Call(name, arguments) => {
                if !self.defined_functions.contains(name) {
                    return Err(format!("compiler semantic check missed function {name:?}"));
                }
                let arguments = arguments
                    .iter()
                    .map(|argument| self.expression(argument))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .map(|value| format!("double {value}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let value = self.value();
                self.body
                    .push_str(&format!("  {value} = call double @{name}({arguments})\n"));
                Ok(value)
            }
            ExprKind::Unary(value) => {
                let operand = self.expression(value)?;
                let result = self.value();
                // `fneg` preserves IEEE sign-bit behavior for unary `-0.0`.
                self.body
                    .push_str(&format!("  {result} = fneg double {operand}\n"));
                Ok(result)
            }
            ExprKind::Binary(operator, left, right) => {
                let left = self.expression(left)?;
                let right = self.expression(right)?;
                if *operator == '<' {
                    let comparison = self.value();
                    self.body.push_str(&format!(
                        "  {comparison} = fcmp olt double {left}, {right}\n"
                    ));
                    let result = self.value();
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
                let result = self.value();
                self.body.push_str(&format!(
                    "  {result} = {instruction} double {left}, {right}\n"
                ));
                Ok(result)
            }
            ExprKind::Conditional(condition, then_branch, else_branch) => {
                self.conditional(condition, then_branch, else_branch)
            }
            ExprKind::For {
                variable,
                start,
                condition,
                step,
                body,
            } => self.for_loop(variable, start, condition, step.as_deref(), body),
            ExprKind::Assign { .. } | ExprKind::Var { .. } => {
                Err("compiler semantic check missed an unsupported mutable expression".into())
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
        let predicate = self.value();
        // Ordered nonzero matches the interpreter's rule: zero and NaN are false.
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
        let then_end = self.current_block.clone();
        self.body.push_str(&format!("  br label %{merge_label}\n"));

        self.body.push_str(&format!("{else_label}:\n"));
        self.current_block = else_label;
        let else_value = self.expression(else_branch)?;
        let else_end = self.current_block.clone();
        self.body.push_str(&format!("  br label %{merge_label}\n"));

        self.body.push_str(&format!("{merge_label}:\n"));
        self.current_block = merge_label;
        let result = self.value();
        self.body.push_str(&format!(
            "  {result} = phi double [{then_value}, %{then_end}], [{else_value}, %{else_end}]\n"
        ));
        Ok(result)
    }

    fn for_loop(
        &mut self,
        variable: &str,
        start: &Expr,
        condition: &Expr,
        step: Option<&Expr>,
        body: &Expr,
    ) -> Result<String, String> {
        let start_value = self.expression(start)?;
        let preheader = self.current_block.clone();
        let body_label = self.block("for.body");
        let latch_label = self.block("for.latch");
        let test_label = self.block("for.test");
        let end_label = self.block("for.end");
        self.body
            .push_str(&format!("  br label %{body_label}\n{body_label}:\n"));
        self.current_block = body_label.clone();

        // The language's `for` is post-test: the start value seeds the first
        // body entry, while every later entry receives the previous update.
        let induction = self.value();
        let loop_id = self.next_loop;
        self.next_loop += 1;
        let next_marker = format!("%__pyglot_loop_next_{loop_id}");
        let edge_marker = format!("%__pyglot_loop_edge_{loop_id}");
        let phi_edge = format!("[{next_marker}, {edge_marker}]");
        self.body.push_str(&format!(
            "  {induction} = phi double [{start_value}, %{preheader}], {phi_edge}\n"
        ));

        let previous_binding = self.variables.insert(variable.into(), induction.clone());
        let _discarded_body_value = self.expression(body)?;
        self.body.push_str(&format!("  br label %{latch_label}\n"));

        self.body.push_str(&format!("{latch_label}:\n"));
        self.current_block = latch_label;
        let step_value = match step {
            Some(step) => self.expression(step)?,
            None => "1.0".into(),
        };
        let next_value = self.value();
        self.body.push_str(&format!(
            "  {next_value} = fadd double {induction}, {step_value}\n"
        ));
        self.body.push_str(&format!("  br label %{test_label}\n"));

        self.body.push_str(&format!("{test_label}:\n"));
        self.current_block = test_label;
        self.variables.insert(variable.into(), next_value.clone());
        let test_value = self.expression(condition)?;
        let predicate = self.value();
        self.body.push_str(&format!(
            "  {predicate} = fcmp one double {test_value}, 0.0\n"
        ));
        let backedge = self.current_block.clone();
        self.body.push_str(&format!(
            "  br i1 {predicate}, label %{body_label}, label %{end_label}\n"
        ));
        // A conditional continuation can create its own merge block. The phi
        // must name the final branch predecessor, not the initial test label.
        self.body = self
            .body
            .replace(&phi_edge, &format!("[{next_value}, %{backedge}]"));

        self.body.push_str(&format!("{end_label}:\n"));
        self.current_block = end_label;
        if let Some(previous) = previous_binding {
            self.variables.insert(variable.into(), previous);
        } else {
            self.variables.remove(variable);
        }
        Ok("0.0".into())
    }

    fn block(&mut self, prefix: &str) -> String {
        let label = format!("{prefix}{}", self.next_block);
        self.next_block += 1;
        label
    }

    fn value(&mut self) -> String {
        let value = format!("%v{}", self.next_value);
        self.next_value += 1;
        value
    }
}

fn float_literal(value: f64) -> String {
    let rendered = value.to_string();
    if rendered.contains('.') || rendered.contains('e') || rendered.contains('E') {
        rendered
    } else {
        format!("{rendered}.0")
    }
}

fn emit_function(
    definition: &FunctionDefinition,
    defined_functions: &HashSet<String>,
) -> Result<String, String> {
    let parameters = definition
        .prototype
        .parameters
        .iter()
        .enumerate()
        .map(|(index, _)| format!("double %arg{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let variables = definition
        .prototype
        .parameters
        .iter()
        .enumerate()
        .map(|(index, name)| (name.clone(), format!("%arg{index}")))
        .collect();
    let mut emitter = FunctionEmitter::new(defined_functions, variables);
    let result = emitter.expression(&definition.body)?;
    emitter.body.push_str(&format!("  ret double {result}\n"));
    Ok(format!(
        "define double @{}({parameters}) {{\nentry:\n{}}}\n",
        definition.prototype.name, emitter.body
    ))
}

fn emit_module(runtime: &Runtime, expression: &Expr, entry_name: &str) -> Result<String, String> {
    // Validate the entire function snapshot and expression before allocating or
    // returning module text; semantic failures cannot leak a partial module.
    let defined_functions =
        check_program(runtime, expression).map_err(|error| error.to_string())?;
    let mut definitions = runtime.functions.values().collect::<Vec<_>>();
    definitions.sort_by(|left, right| left.prototype.name.cmp(&right.prototype.name));

    let mut module = String::new();
    for definition in definitions {
        module.push_str(&emit_function(definition, &defined_functions)?);
    }

    let mut entry = FunctionEmitter::new(&defined_functions, HashMap::new());
    let result = entry.expression(expression)?;
    entry.body.push_str(&format!("  ret double {result}\n"));
    module.push_str(&format!(
        "define double @{entry_name}() {{\nentry:\n{}}}\n",
        entry.body
    ));
    Ok(module)
}

pub(super) fn emit_expression_ir(expression: &Expr) -> Result<String, String> {
    emit_module(&Runtime::default(), expression, "main")
}

#[cfg(any(feature = "llvm", test))]
pub(super) fn emit_program_ir(runtime: &Runtime, expression: &Expr) -> Result<String, String> {
    emit_module(runtime, expression, PROGRAM_ENTRY_NAME)
}

#[cfg(feature = "llvm")]
pub(super) fn execute_expression_ir(expression: &Expr) -> Result<f64, String> {
    let ir = emit_expression_ir(expression)?;
    execute_module(&ir, "main")
}

#[cfg(feature = "llvm")]
pub(super) fn cross_check_and_execute(runtime: &Runtime, expression: &Expr) -> Result<f64, String> {
    // This text captures the current function-definition snapshot. Runtime's
    // definitions stay immutable through the following reference evaluation;
    // only its loop-budget Cell changes and is reset by `evaluate`.
    let ir = emit_program_ir(runtime, expression)?;
    // The compiled subset is pure and has no independent native loop counter.
    // Run the bounded interpreter first so loops reached by this expression are
    // checked before its native entry executes; this preserves language errors.
    let interpreted = runtime.evaluate(expression)?;
    let compiled = execute_module(&ir, PROGRAM_ENTRY_NAME)?;
    require_bitwise_match(interpreted, compiled)
}

#[cfg(any(feature = "llvm", test))]
fn require_bitwise_match(interpreted: f64, compiled: f64) -> Result<f64, String> {
    if interpreted.to_bits() != compiled.to_bits() {
        return Err(format!(
            "interpreter/LLVM mismatch: interpreted {interpreted:?} ({:#018x}), compiled {compiled:?} ({:#018x})",
            interpreted.to_bits(),
            compiled.to_bits()
        ));
    }
    Ok(compiled)
}

#[cfg(feature = "llvm")]
fn execute_module(ir: &str, entry_name: &str) -> Result<f64, String> {
    use inkwell::{
        context::Context,
        memory_buffer::MemoryBuffer,
        targets::{InitializationConfig, Target},
        OptimizationLevel,
    };

    super::verify_ir(ir)?;
    Target::initialize_native(&InitializationConfig::default())
        .map_err(|error| error.to_string())?;
    let context = Context::create();
    let buffer = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "kaleidoscope.ll");
    let module = context
        .create_module_from_ir(buffer)
        .map_err(|error| error.to_string())?;
    let engine = module
        .create_jit_execution_engine(OptimizationLevel::None)
        .map_err(|error| error.to_string())?;
    let function = module
        .get_function(entry_name)
        .ok_or_else(|| format!("IR module has no @{entry_name} function"))?;
    // SAFETY: emit_module creates this entry with no parameters and a double
    // result; the complete module was verified by LLVM immediately above.
    let value = unsafe { engine.run_function(function, &[]) };
    Ok(value.as_float(&context.f64_type()))
}

#[cfg(test)]
mod tests {
    use super::super::TopLevelItem;
    use super::*;

    #[test]
    fn parity_check_rejects_signed_zero_and_one_ulp_divergence() {
        let adjacent = f64::from_bits(1.0_f64.to_bits() + 1);
        for (interpreted, compiled) in [(0.0, -0.0), (1.0, adjacent)] {
            let error = require_bitwise_match(interpreted, compiled).unwrap_err();
            assert!(error.contains("interpreter/LLVM mismatch"), "{error}");
        }
        assert_eq!(
            require_bitwise_match(-0.0, -0.0).unwrap().to_bits(),
            (-0.0_f64).to_bits()
        );
    }

    #[test]
    fn semantic_check_rejects_unknown_names_arity_and_mutation_before_emission() {
        let mut runtime = Runtime::default();
        let definition = super::super::parse_item("def add(x, y) x + y").unwrap();
        runtime.execute_item(&definition).unwrap();

        for (source, expected) in [
            ("missing(1)", "unknown function \"missing\""),
            ("add(1)", "expects 2 argument(s), got 1"),
            (
                "var x = 1 in x",
                "LLVM lowering for var/in is not implemented",
            ),
            ("x = 2", "LLVM lowering for assignment is not implemented"),
        ] {
            let TopLevelItem::Expression(expression) = super::super::parse_item(source).unwrap()
            else {
                panic!("expected expression")
            };
            let error = emit_program_ir(&runtime, &expression).unwrap_err();
            assert!(error.contains(expected), "{source}: {error}");
        }

        let mut external_runtime = Runtime::default();
        let external = super::super::parse_item("extern sin(x)").unwrap();
        external_runtime.execute_item(&external).unwrap();
        let TopLevelItem::Expression(expression) = super::super::parse_item("sin(1)").unwrap()
        else {
            panic!("expected expression")
        };
        let error = emit_program_ir(&external_runtime, &expression).unwrap_err();
        assert!(
            error.contains("external function \"sin\" has no LLVM binding"),
            "{error}"
        );
    }

    #[test]
    fn semantic_check_uses_function_parameters_and_reports_free_variables() {
        let mut runtime = Runtime::default();
        let valid_definition = super::super::parse_item("def a_good(x) x + 1").unwrap();
        runtime.execute_item(&valid_definition).unwrap();
        let invalid_definition = super::super::parse_item("def z_broken(x) x + missing").unwrap();
        runtime.execute_item(&invalid_definition).unwrap();
        let expression = super::super::parse_item("1").unwrap();
        let TopLevelItem::Expression(expression) = expression else {
            panic!("expected expression")
        };
        let error = emit_program_ir(&runtime, &expression).unwrap_err();
        assert!(error.contains("unknown variable \"missing\""), "{error}");
    }

    #[test]
    fn function_calls_conditionals_and_loop_induction_lower_to_ir() {
        let mut runtime = Runtime::default();
        for source in [
            "def choose(x) if x < 0 then -x else x + 1",
            "def repeat(n) for i = 0, if i < n then 1 else 0 in choose(i)",
        ] {
            let definition = super::super::parse_item(source).unwrap();
            runtime.execute_item(&definition).unwrap();
        }
        let TopLevelItem::Expression(expression) = super::super::parse_item("repeat(3)").unwrap()
        else {
            panic!("expected expression")
        };
        let ir = emit_program_ir(&runtime, &expression).unwrap();
        assert!(ir.contains("define double @choose(double %arg0)"));
        assert!(ir.contains("define double @repeat(double %arg0)"));
        assert!(ir.contains("call double @choose(double %v"));
        assert!(ir.contains("phi double"));
        assert!(
            ir.contains("[%v2, %if.end"),
            "loop backedge must use the final condition block"
        );
        assert!(ir.contains("br i1"));
        assert!(ir.contains("define double @.kaleidoscope.entry()"));
        assert!(
            !ir.contains("__pyglot_loop_"),
            "all loop placeholders must be patched"
        );
    }

    #[cfg(feature = "llvm")]
    #[test]
    fn llvm_verifies_forward_calls_recursion_conditionals_and_loop_cfg() {
        let mut runtime = Runtime::default();
        for source in [
            // Alphabetic emission puts alpha before zeta, exercising a forward reference.
            "def alpha(x) zeta(x)",
            "def factorial(n) if n < 2 then 1 else n * factorial(n - 1)",
            "def repeat(n) for i = 0, if i < n then 1 else 0 in alpha(i)",
            "def zeta(x) if x < 0 then -x else x + 1",
        ] {
            let item = super::super::parse_item(source).unwrap();
            runtime.execute_item(&item).unwrap();
        }
        for (source, expected) in [
            ("alpha(-3)", 3.0),
            ("factorial(6)", 720.0),
            ("repeat(3)", 0.0),
        ] {
            let TopLevelItem::Expression(expression) = super::super::parse_item(source).unwrap()
            else {
                panic!("expected expression")
            };
            assert_eq!(
                cross_check_and_execute(&runtime, &expression).unwrap(),
                expected,
                "{source}"
            );
        }
    }

    #[cfg(feature = "llvm")]
    #[test]
    fn interpreter_loop_budget_rejects_jit_before_native_execution() {
        let runtime = Runtime::default();
        let TopLevelItem::Expression(expression) =
            super::super::parse_item("for i = 0, i < 100001 in 0").unwrap()
        else {
            panic!("expected expression")
        };
        let error = cross_check_and_execute(&runtime, &expression).unwrap_err();
        assert!(
            error.contains("loop budget of 100000 iterations"),
            "{error}"
        );
    }

    #[cfg(feature = "llvm")]
    #[test]
    fn generated_independent_fixtures_match_interpreter_and_llvm() {
        let mut fixture_ids = HashSet::new();
        let mut fixture_count = 0;
        for (line_number, line) in include_str!("../fixtures/compiler-parity.tsv")
            .lines()
            .enumerate()
        {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields = line.split('\t').collect::<Vec<_>>();
            assert!(
                fields.len() >= 3,
                "fixture line {} is incomplete",
                line_number + 1
            );
            let (case_id, expected, sources) = (fields[0], fields[1], &fields[2..]);
            assert!(fixture_ids.insert(case_id), "duplicate fixture {case_id}");
            let expected = expected
                .parse::<f64>()
                .unwrap_or_else(|error| panic!("fixture {case_id}: {error}"));
            let mut runtime = Runtime::default();
            for source in &sources[..sources.len() - 1] {
                let item = super::super::parse_item(source)
                    .unwrap_or_else(|error| panic!("fixture {case_id}, {source:?}: {error}"));
                match item {
                    item @ (super::super::TopLevelItem::Definition(_)
                    | super::super::TopLevelItem::External(_)) => {
                        runtime
                            .execute_item(&item)
                            .unwrap_or_else(|error| panic!("fixture {case_id}: {error}"));
                    }
                    super::super::TopLevelItem::Expression(_) => {
                        panic!("fixture {case_id}: all definitions must precede its answer")
                    }
                }
            }
            let source = sources.last().expect("fixture has a final expression");
            let item = super::super::parse_item(source)
                .unwrap_or_else(|error| panic!("fixture {case_id}, {source:?}: {error}"));
            let super::super::TopLevelItem::Expression(expression) = item else {
                panic!("fixture {case_id}: expected final expression")
            };
            let actual = cross_check_and_execute(&runtime, &expression)
                .unwrap_or_else(|error| panic!("fixture {case_id}: {error}"));
            assert_eq!(
                actual.to_bits(),
                expected.to_bits(),
                "fixture {case_id}: {source}"
            );
            fixture_count += 1;
        }
        assert!(fixture_count >= 10, "fixture corpus unexpectedly small");
    }
}
