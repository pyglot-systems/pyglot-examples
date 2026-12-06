use std::fmt;

use crate::{ByteSpan, LexToken, ParseReport, ParseStatus, SyntaxElement, SyntaxNode};

const SCHEMA_VERSION: u32 = 1;

/// Errors that prevent the observed Pyglot tree from being safely lowered to this demo's syntax model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoslynAdapterError {
    /// The authored C# parser did not accept the complete source snapshot.
    FrontendNotAccepted(ParseStatus),
    /// The accepted observation is outside the intentionally small `Program.Main` subset.
    UnsupportedShape(String),
    /// The observed tree referenced a token index absent from its lexical report.
    InvalidTokenReference(usize),
}

impl fmt::Display for RoslynAdapterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrontendNotAccepted(status) => {
                write!(
                    formatter,
                    "Pyglot frontend did not accept the complete source: {status:?}"
                )
            }
            Self::UnsupportedShape(reason) => {
                write!(
                    formatter,
                    "accepted C# structure is not supported by the Roslyn demo adapter: {reason}"
                )
            }
            Self::InvalidTokenReference(index) => {
                write!(
                    formatter,
                    "Pyglot component tree references missing token {index}"
                )
            }
        }
    }
}

impl std::error::Error for RoslynAdapterError {}

/// A source-anchored expression supported by the typed Roslyn lowering example.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoslynExpression {
    /// UTF-8 byte extent in the exact source snapshot used by `CSharpFrontend`.
    pub source_span: ByteSpan,
    pub kind: RoslynExpressionKind,
}

/// Typed expression forms that the .NET adapter maps to `SyntaxFactory` nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoslynExpressionKind {
    IntegerLiteral(i32),
    BooleanLiteral(bool),
    Add(Box<RoslynExpression>, Box<RoslynExpression>),
    Multiply(Box<RoslynExpression>, Box<RoslynExpression>),
}

/// Versioned, language-neutral input for the .NET Roslyn adapter.
///
/// This model is deliberately smaller than C# and contains no source text to reparse. Its names,
/// return type, modifiers, statements, expressions, and UTF-8 byte spans were validated from a
/// successfully accepted Pyglot component/token tree. The .NET consumer creates typed syntax
/// nodes from these fields and keeps its generated UTF-16 diagnostic spans separate from these
/// original-source spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoslynProgramInput {
    pub class_name: String,
    pub class_name_span: ByteSpan,
    pub class_span: ByteSpan,
    pub method_name: String,
    pub method_span: ByteSpan,
    pub return_type: String,
    pub return_type_span: ByteSpan,
    pub return_statement_span: ByteSpan,
    pub expression: RoslynExpression,
}

impl RoslynProgramInput {
    /// Serialize the validated tree projection as a stable, versioned JSON protocol.
    pub fn to_json(&self) -> String {
        format!(
            "{{\"schemaVersion\":{SCHEMA_VERSION},\"frontendParseStatus\":\"AcceptedSubset\",\
             \"sourceCoordinate\":\"utf8-byte\",\
             \"class\":{{\"name\":{},\"nameSourceSpan\":{},\"sourceSpan\":{}}},\
             \"method\":{{\"name\":{},\"returnType\":{},\"modifiers\":[\"public\",\"static\"],\
             \"sourceSpan\":{},\"returnTypeSpan\":{},\"returnStatementSpan\":{}}},\
             \"expression\":{}}}",
            json_string(&self.class_name),
            span_json(self.class_name_span),
            span_json(self.class_span),
            json_string(&self.method_name),
            json_string(&self.return_type),
            span_json(self.method_span),
            span_json(self.return_type_span),
            span_json(self.return_statement_span),
            self.expression.to_json(),
        )
    }
}

impl RoslynExpression {
    fn to_json(&self) -> String {
        let span = span_json(self.source_span);
        match &self.kind {
            RoslynExpressionKind::IntegerLiteral(value) => {
                format!("{{\"kind\":\"integer\",\"value\":{value},\"sourceSpan\":{span}}}")
            }
            RoslynExpressionKind::BooleanLiteral(value) => {
                format!("{{\"kind\":\"boolean\",\"value\":{value},\"sourceSpan\":{span}}}")
            }
            RoslynExpressionKind::Add(left, right) => format!(
                "{{\"kind\":\"add\",\"left\":{},\"right\":{},\"sourceSpan\":{span}}}",
                left.to_json(),
                right.to_json()
            ),
            RoslynExpressionKind::Multiply(left, right) => format!(
                "{{\"kind\":\"multiply\",\"left\":{},\"right\":{},\"sourceSpan\":{span}}}",
                left.to_json(),
                right.to_json()
            ),
        }
    }
}

/// Lower only an accepted `class Program { public static int Main() { return <expr>; } }` tree.
///
/// The expression is derived by walking observed precedence components, not by inspecting or
/// reparsing source text. Unsupported-but-parseable forms fail closed before any Roslyn input is
/// emitted. The initial demo supports integer/bool literals and `+`/`*` expressions so one input
/// emits and runs while another reaches Roslyn's semantic diagnostics.
pub struct RoslynAdapter;

impl RoslynAdapter {
    /// Validate and lower an already-parsed frontend report into the JSON bridge model.
    ///
    /// This does not read or parse source text. It requires `AcceptedSubset` plus the exact
    /// supported one-class/one-method/one-return structure; unsupported observations return an
    /// error instead of being omitted from the generated Roslyn tree. All reported source spans
    /// remain half-open UTF-8 byte coordinates of `report.source`.
    pub fn from_report(report: &ParseReport<'_>) -> Result<RoslynProgramInput, RoslynAdapterError> {
        if report.status != ParseStatus::AcceptedSubset {
            return Err(RoslynAdapterError::FrontendNotAccepted(report.status));
        }
        let root = report
            .root
            .as_ref()
            .ok_or_else(|| unsupported("accepted parse had no component root"))?;
        if root.kind != "CompilationUnit" {
            return Err(unsupported(format!(
                "expected CompilationUnit root, got {}",
                root.kind
            )));
        }

        require_child_shape(report, root, &[ChildShape::Node("TopLevelContent")])?;
        let top_level = exactly_one_direct_node(root, "TopLevelContent")?;
        require_child_shape(report, top_level, &[ChildShape::Node("NamespaceMember")])?;
        if !direct_nodes(top_level, "Statement").is_empty() {
            return Err(unsupported(
                "top-level statements are not part of this demo",
            ));
        }
        let namespace_member = exactly_one_direct_node(top_level, "NamespaceMember")?;
        require_child_shape(
            report,
            namespace_member,
            &[ChildShape::Node("TypeDeclaration")],
        )?;
        let type_declaration = exactly_one_direct_node(namespace_member, "TypeDeclaration")?;
        if descendant_nodes(root, "TypeDeclaration").len() != 1 {
            return Err(unsupported("the demo accepts exactly one type declaration"));
        }
        if !direct_nodes(type_declaration, "Modifiers").is_empty()
            || !direct_nodes(type_declaration, "BaseList").is_empty()
        {
            return Err(unsupported(
                "class modifiers and base lists are not modeled",
            ));
        }
        require_child_shape(
            report,
            type_declaration,
            &[
                ChildShape::Node("TypeKind"),
                ChildShape::Node("IdentifierName"),
                ChildShape::Token("LBRACE"),
                ChildShape::Node("MemberDeclaration"),
                ChildShape::Token("RBRACE"),
            ],
        )?;
        let type_kind = exactly_one_direct_node(type_declaration, "TypeKind")?;
        require_single_terminal(report, type_kind, "CLASS", "class declaration")?;
        let class_name_node = exactly_one_direct_node(type_declaration, "IdentifierName")?;
        let (class_name, class_name_span) = require_identifier(report, class_name_node, "Program")?;
        let class_span = required_span(type_declaration, "class declaration")?;

        let member = exactly_one_direct_node(type_declaration, "MemberDeclaration")?;
        if direct_nodes(type_declaration, "MemberDeclaration").len() != 1 {
            return Err(unsupported("the demo accepts exactly one class member"));
        }
        require_child_shape(
            report,
            member,
            &[
                ChildShape::Node("Modifiers"),
                ChildShape::Node("TypedMember"),
            ],
        )?;
        let modifiers = exactly_one_direct_node(member, "Modifiers")?;
        let modifier_names = subtree_terminal_names(report, modifiers)?;
        let mut modifier_names = modifier_names;
        modifier_names.sort_unstable();
        if modifier_names != ["PUBLIC", "STATIC"] {
            return Err(unsupported(
                "Main must have exactly public and static modifiers",
            ));
        }
        let typed_member = exactly_one_direct_node(member, "TypedMember")?;
        require_child_shape(
            report,
            typed_member,
            &[
                ChildShape::Node("TypeName"),
                ChildShape::Node("IdentifierName"),
                ChildShape::Node("TypedMemberTail"),
            ],
        )?;
        let return_type_node = exactly_one_direct_node(typed_member, "TypeName")?;
        let (return_type, return_type_span) =
            require_predefined_type(report, return_type_node, "INT", "int")?;
        let method_name_node = exactly_one_direct_node(typed_member, "IdentifierName")?;
        let (method_name, _) = require_identifier(report, method_name_node, "Main")?;
        let tail = exactly_one_direct_node(typed_member, "TypedMemberTail")?;
        require_child_shape(report, tail, &[ChildShape::Node("MethodDeclaration")])?;
        let method = exactly_one_direct_node(tail, "MethodDeclaration")?;
        require_child_shape(
            report,
            method,
            &[
                ChildShape::Node("ParameterList"),
                ChildShape::Node("MethodBody"),
            ],
        )?;
        let parameters = exactly_one_direct_node(method, "ParameterList")?;
        require_child_shape(
            report,
            parameters,
            &[ChildShape::Token("LPAREN"), ChildShape::Token("RPAREN")],
        )?;
        if !direct_nodes(parameters, "ParameterSequence").is_empty() {
            return Err(unsupported("Main parameters are not modeled"));
        }
        let parameter_tokens = subtree_terminal_names(report, parameters)?;
        if parameter_tokens != ["LPAREN", "RPAREN"] {
            return Err(unsupported("Main must have an empty parameter list"));
        }
        let method_body = exactly_one_direct_node(method, "MethodBody")?;
        require_child_shape(report, method_body, &[ChildShape::Node("Block")])?;
        let block = exactly_one_direct_node(method_body, "Block")?;
        require_child_shape(
            report,
            block,
            &[
                ChildShape::Token("LBRACE"),
                ChildShape::Node("Statement"),
                ChildShape::Token("RBRACE"),
            ],
        )?;
        let statement = exactly_one_direct_node(block, "Statement")?;
        require_child_shape(report, statement, &[ChildShape::Node("ReturnStatement")])?;
        let return_statement = exactly_one_direct_node(statement, "ReturnStatement")?;
        require_child_shape(
            report,
            return_statement,
            &[
                ChildShape::Token("RETURN"),
                ChildShape::Node("Expression"),
                ChildShape::Token("SEMICOLON"),
            ],
        )?;
        let expression = exactly_one_direct_node(return_statement, "Expression")?;
        let expression = lower_expression(report, expression)?;

        Ok(RoslynProgramInput {
            class_name,
            class_name_span,
            class_span,
            method_name,
            method_span: required_span(typed_member, "Main method")?,
            return_type,
            return_type_span,
            return_statement_span: required_span(return_statement, "return statement")?,
            expression,
        })
    }
}

fn lower_expression(
    report: &ParseReport<'_>,
    expression: &SyntaxNode,
) -> Result<RoslynExpression, RoslynAdapterError> {
    let assignment = only_child_node(expression, "AssignmentExpression")?;
    let conditional = only_child_node(assignment, "ConditionalExpression")?;
    let logical_or = only_child_node(conditional, "LogicalOrExpression")?;
    let logical_and = only_child_node(logical_or, "LogicalAndExpression")?;
    let equality = only_child_node(logical_and, "EqualityExpression")?;
    let relational = only_child_node(equality, "RelationalExpression")?;
    let additive = only_child_node(relational, "AdditiveExpression")?;
    lower_additive(report, additive)
}

fn lower_additive(
    report: &ParseReport<'_>,
    node: &SyntaxNode,
) -> Result<RoslynExpression, RoslynAdapterError> {
    let mut children = node.children.iter();
    let first = children
        .next()
        .ok_or_else(|| unsupported("empty AdditiveExpression"))?;
    let mut expression = lower_multiplicative(report, as_node(first, "MultiplicativeExpression")?)?;
    while let Some(operator) = children.next() {
        let token = as_token(report, operator)?;
        if token.terminal != "PLUS" {
            return Err(unsupported(format!(
                "additive operator {} is not modeled",
                token.terminal
            )));
        }
        let right = children
            .next()
            .ok_or_else(|| unsupported("AdditiveExpression ended after an operator"))?;
        let right = lower_multiplicative(report, as_node(right, "MultiplicativeExpression")?)?;
        let span = required_span(node, "additive expression")?;
        expression = RoslynExpression {
            source_span: span,
            kind: RoslynExpressionKind::Add(Box::new(expression), Box::new(right)),
        };
    }
    Ok(expression)
}

fn lower_multiplicative(
    report: &ParseReport<'_>,
    node: &SyntaxNode,
) -> Result<RoslynExpression, RoslynAdapterError> {
    let mut children = node.children.iter();
    let first = children
        .next()
        .ok_or_else(|| unsupported("empty MultiplicativeExpression"))?;
    let mut expression = lower_unary(report, as_node(first, "UnaryExpression")?)?;
    while let Some(operator) = children.next() {
        let token = as_token(report, operator)?;
        if token.terminal != "STAR" {
            return Err(unsupported(format!(
                "multiplicative operator {} is not modeled",
                token.terminal
            )));
        }
        let right = children
            .next()
            .ok_or_else(|| unsupported("MultiplicativeExpression ended after an operator"))?;
        let right = lower_unary(report, as_node(right, "UnaryExpression")?)?;
        let span = required_span(node, "multiplicative expression")?;
        expression = RoslynExpression {
            source_span: span,
            kind: RoslynExpressionKind::Multiply(Box::new(expression), Box::new(right)),
        };
    }
    Ok(expression)
}

fn lower_unary(
    report: &ParseReport<'_>,
    node: &SyntaxNode,
) -> Result<RoslynExpression, RoslynAdapterError> {
    let postfix = only_child_node(node, "PostfixExpression")?;
    let primary = only_child_node(postfix, "PrimaryExpression")?;
    let literal = only_child_node(primary, "LiteralExpression")?;
    let tokens = direct_tokens(report, literal)?;
    if tokens.len() != 1 {
        return Err(unsupported("literal expression must contain one token"));
    }
    let token = tokens[0];
    let kind = match token.terminal.as_str() {
        "NUMBER" => {
            let value = token.lexeme.parse::<i32>().map_err(|_| {
                unsupported(format!(
                    "integer literal {:?} is not a plain i32",
                    token.lexeme
                ))
            })?;
            RoslynExpressionKind::IntegerLiteral(value)
        }
        "TRUE" => RoslynExpressionKind::BooleanLiteral(true),
        "FALSE" => RoslynExpressionKind::BooleanLiteral(false),
        other => {
            return Err(unsupported(format!(
                "literal terminal {other} is not modeled"
            )))
        }
    };
    Ok(RoslynExpression {
        source_span: required_span(literal, "literal expression")?,
        kind,
    })
}

fn exactly_one_direct_node<'a>(
    node: &'a SyntaxNode,
    kind: &str,
) -> Result<&'a SyntaxNode, RoslynAdapterError> {
    let matches = direct_nodes(node, kind);
    if matches.len() != 1 {
        return Err(unsupported(format!(
            "expected one direct {kind} under {}, found {}",
            node.kind,
            matches.len()
        )));
    }
    Ok(matches[0])
}

#[derive(Clone, Copy)]
enum ChildShape<'a> {
    Node(&'a str),
    Token(&'a str),
}

fn require_child_shape(
    report: &ParseReport<'_>,
    node: &SyntaxNode,
    expected: &[ChildShape<'_>],
) -> Result<(), RoslynAdapterError> {
    if node.children.len() != expected.len() {
        return Err(unsupported(format!(
            "{} has {} observed children, expected {}",
            node.kind,
            node.children.len(),
            expected.len()
        )));
    }
    for (child, shape) in node.children.iter().zip(expected) {
        let matched = match (child, shape) {
            (SyntaxElement::Node(child), ChildShape::Node(kind)) => child.kind == *kind,
            (SyntaxElement::Token(index), ChildShape::Token(terminal)) => {
                report
                    .lex
                    .tokens
                    .get(*index)
                    .ok_or(RoslynAdapterError::InvalidTokenReference(*index))?
                    .terminal
                    == *terminal
            }
            _ => false,
        };
        if !matched {
            return Err(unsupported(format!(
                "{} has a child outside its supported observed shape",
                node.kind
            )));
        }
    }
    Ok(())
}

fn only_child_node<'a>(
    node: &'a SyntaxNode,
    kind: &str,
) -> Result<&'a SyntaxNode, RoslynAdapterError> {
    if node.children.len() != 1 {
        return Err(unsupported(format!(
            "{} must contain only one {kind} component",
            node.kind
        )));
    }
    as_node(&node.children[0], kind)
}

fn direct_nodes<'a>(node: &'a SyntaxNode, kind: &str) -> Vec<&'a SyntaxNode> {
    node.children
        .iter()
        .filter_map(|child| match child {
            SyntaxElement::Node(child) if child.kind == kind => Some(child.as_ref()),
            _ => None,
        })
        .collect()
}

fn descendant_nodes<'a>(node: &'a SyntaxNode, kind: &str) -> Vec<&'a SyntaxNode> {
    let mut result = Vec::new();
    collect_descendants(node, kind, &mut result);
    result
}

fn collect_descendants<'a>(node: &'a SyntaxNode, kind: &str, result: &mut Vec<&'a SyntaxNode>) {
    if node.kind == kind {
        result.push(node);
    }
    for child in &node.children {
        if let SyntaxElement::Node(child) = child {
            collect_descendants(child, kind, result);
        }
    }
}

fn direct_tokens<'a>(
    report: &'a ParseReport<'_>,
    node: &SyntaxNode,
) -> Result<Vec<&'a LexToken<'a>>, RoslynAdapterError> {
    node.children
        .iter()
        .filter_map(|child| match child {
            SyntaxElement::Token(index) => Some(*index),
            SyntaxElement::Node(_) => None,
        })
        .map(|index| {
            report
                .lex
                .tokens
                .get(index)
                .ok_or(RoslynAdapterError::InvalidTokenReference(index))
        })
        .collect()
}

fn subtree_terminal_names(
    report: &ParseReport<'_>,
    node: &SyntaxNode,
) -> Result<Vec<&'static str>, RoslynAdapterError> {
    let mut names = Vec::new();
    collect_terminal_names(report, node, &mut names)?;
    Ok(names)
}

fn collect_terminal_names(
    report: &ParseReport<'_>,
    node: &SyntaxNode,
    names: &mut Vec<&'static str>,
) -> Result<(), RoslynAdapterError> {
    for child in &node.children {
        match child {
            SyntaxElement::Node(child) => collect_terminal_names(report, child, names)?,
            SyntaxElement::Token(index) => {
                let token = report
                    .lex
                    .tokens
                    .get(*index)
                    .ok_or(RoslynAdapterError::InvalidTokenReference(*index))?;
                names.push(match token.terminal.as_str() {
                    "LPAREN" => "LPAREN",
                    "RPAREN" => "RPAREN",
                    "PUBLIC" => "PUBLIC",
                    "STATIC" => "STATIC",
                    other => {
                        return Err(unsupported(format!(
                            "unexpected token {other} in supported shape"
                        )))
                    }
                });
            }
        }
    }
    Ok(())
}

fn require_single_terminal(
    report: &ParseReport<'_>,
    node: &SyntaxNode,
    expected: &str,
    context: &str,
) -> Result<(), RoslynAdapterError> {
    let tokens = direct_tokens(report, node)?;
    if tokens.len() == 1 && tokens[0].terminal == expected {
        Ok(())
    } else {
        Err(unsupported(format!(
            "{context} must contain only {expected}"
        )))
    }
}

fn require_identifier(
    report: &ParseReport<'_>,
    node: &SyntaxNode,
    expected: &str,
) -> Result<(String, ByteSpan), RoslynAdapterError> {
    let tokens = direct_tokens(report, node)?;
    if tokens.len() != 1 || tokens[0].terminal != "IDENTIFIER" || tokens[0].lexeme != expected {
        return Err(unsupported(format!("identifier must be {expected}")));
    }
    Ok((tokens[0].lexeme.to_owned(), tokens[0].span))
}

fn require_predefined_type(
    report: &ParseReport<'_>,
    node: &SyntaxNode,
    expected_terminal: &str,
    expected_text: &str,
) -> Result<(String, ByteSpan), RoslynAdapterError> {
    let tokens = subtree_tokens(report, node)?;
    if tokens.len() != 1
        || tokens[0].terminal != expected_terminal
        || tokens[0].lexeme != expected_text
    {
        return Err(unsupported(format!("return type must be {expected_text}")));
    }
    Ok((expected_text.to_owned(), tokens[0].span))
}

fn subtree_tokens<'a>(
    report: &'a ParseReport<'_>,
    node: &SyntaxNode,
) -> Result<Vec<&'a LexToken<'a>>, RoslynAdapterError> {
    let mut tokens = Vec::new();
    collect_tokens(report, node, &mut tokens)?;
    Ok(tokens)
}

fn collect_tokens<'a>(
    report: &'a ParseReport<'_>,
    node: &SyntaxNode,
    tokens: &mut Vec<&'a LexToken<'a>>,
) -> Result<(), RoslynAdapterError> {
    for child in &node.children {
        match child {
            SyntaxElement::Node(child) => collect_tokens(report, child, tokens)?,
            SyntaxElement::Token(index) => tokens.push(
                report
                    .lex
                    .tokens
                    .get(*index)
                    .ok_or(RoslynAdapterError::InvalidTokenReference(*index))?,
            ),
        }
    }
    Ok(())
}

fn required_span(node: &SyntaxNode, context: &str) -> Result<ByteSpan, RoslynAdapterError> {
    node.span
        .ok_or_else(|| unsupported(format!("{context} has no observed token span")))
}

fn as_node<'a>(
    element: &'a SyntaxElement,
    expected: &str,
) -> Result<&'a SyntaxNode, RoslynAdapterError> {
    match element {
        SyntaxElement::Node(node) if node.kind == expected => Ok(node),
        SyntaxElement::Node(node) => Err(unsupported(format!(
            "expected {expected}, found {}",
            node.kind
        ))),
        SyntaxElement::Token(_) => Err(unsupported(format!(
            "expected component {expected}, found token"
        ))),
    }
}

fn as_token<'a>(
    report: &'a ParseReport<'_>,
    element: &SyntaxElement,
) -> Result<&'a LexToken<'a>, RoslynAdapterError> {
    match element {
        SyntaxElement::Token(index) => report
            .lex
            .tokens
            .get(*index)
            .ok_or(RoslynAdapterError::InvalidTokenReference(*index)),
        SyntaxElement::Node(node) => Err(unsupported(format!(
            "expected operator token, found component {}",
            node.kind
        ))),
    }
}

fn span_json(span: ByteSpan) -> String {
    format!(
        "{{\"coordinate\":\"utf8-byte\",\"start\":{},\"end\":{}}}",
        span.start, span.end
    )
}

fn json_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character if character.is_control() => {
                use fmt::Write as _;
                write!(&mut escaped, "\\u{:04x}", character as u32)
                    .expect("writing into a String cannot fail");
            }
            character => escaped.push(character),
        }
    }
    escaped.push('"');
    escaped
}

fn unsupported(reason: impl Into<String>) -> RoslynAdapterError {
    RoslynAdapterError::UnsupportedShape(reason.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CSharpFrontend;

    /// Shared immutable preparation; the frontend plan build dominates this
    /// module's test cost and is read-only here.
    fn frontend() -> &'static CSharpFrontend {
        static FRONTEND: std::sync::OnceLock<CSharpFrontend> = std::sync::OnceLock::new();
        FRONTEND.get_or_init(|| CSharpFrontend::new().expect("C# frontend builds"))
    }

    fn input_for(source: &str) -> Result<RoslynProgramInput, RoslynAdapterError> {
        let frontend = frontend();
        let report = frontend.parse(source);
        RoslynAdapter::from_report(&report)
    }

    #[test]
    fn lowers_observed_precedence_and_preserves_utf8_byte_origins() {
        let source = "class Program { public static int Main() { return 2 + 3 * 4; } }";
        let input = input_for(source).unwrap();
        assert_eq!(input.class_name, "Program");
        assert_eq!(input.method_name, "Main");
        assert_eq!(input.return_type, "int");
        assert!(matches!(
            &input.expression.kind,
            RoslynExpressionKind::Add(_, _)
        ));
        let json: serde_json::Value = serde_json::from_str(&input.to_json()).unwrap();
        assert_eq!(json["schemaVersion"], 1);
        assert_eq!(json["frontendParseStatus"], "AcceptedSubset");
        assert_eq!(json["sourceCoordinate"], "utf8-byte");
        assert_eq!(json["expression"]["kind"], "add");
        assert_eq!(json["expression"]["left"]["value"], 2);
        assert_eq!(json["expression"]["right"]["kind"], "multiply");
        assert_eq!(json["expression"]["right"]["left"]["value"], 3);
        assert_eq!(json["expression"]["right"]["right"]["value"], 4);
        assert_eq!(json["expression"]["sourceSpan"]["start"], 50);
        assert_eq!(json["expression"]["sourceSpan"]["end"], 59);
        assert_eq!(json["expression"]["sourceSpan"]["coordinate"], "utf8-byte");
    }

    #[test]
    fn preserves_boolean_literal_for_roslyn_semantic_diagnostic() {
        let input =
            input_for("class Program { public static int Main() { return true; } }").unwrap();
        assert_eq!(
            input.expression.kind,
            RoslynExpressionKind::BooleanLiteral(true)
        );
    }

    #[test]
    fn rejected_or_under_specified_input_fails_closed() {
        let rejected = input_for("class Program { public static int Main() { return 1 } }");
        assert!(matches!(
            rejected,
            Err(RoslynAdapterError::FrontendNotAccepted(
                ParseStatus::NotAccepted
            ))
        ));

        let identifier = input_for("class Program { public static int Main() { return x; } }");
        assert!(matches!(
            identifier,
            Err(RoslynAdapterError::UnsupportedShape(_))
        ));

        let assignment = input_for("class Program { public static int Main() { return x = 1; } }");
        assert!(matches!(
            assignment,
            Err(RoslynAdapterError::UnsupportedShape(_))
        ));

        let invocation =
            input_for("class Program { public static int Main() { return x.ToString(); } }");
        assert!(matches!(
            invocation,
            Err(RoslynAdapterError::UnsupportedShape(_))
        ));
    }
}
