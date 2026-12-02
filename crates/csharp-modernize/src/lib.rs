use pyglot::{
    lex::{GlobalScanner, GlobalScannerPlan},
    lexer_source,
    parser::{ParserPlan, SourceParseEvent, SourceParseObserver},
    pilot::{
        token::TargetSpan,
        types::{NoTokenCause, TokenSource},
    },
};

const GRAMMAR: &str = include_str!("../grammars/target_typed_new.pyglot");
const LEXER: &str = include_str!("../grammars/csharp.lex");

/// One replacement in UTF-8 byte coordinates of the original source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

/// Result of a conservative, source-preserving target-typed-new pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewriteResult {
    /// Rewritten source, with every non-edit byte copied unchanged.
    pub source: String,
    /// Applied non-overlapping edits in source order.
    pub edits: Vec<Edit>,
}

#[derive(Clone, Debug)]
struct ObservedTerminal {
    name: String,
    span: TargetSpan,
}

#[derive(Default)]
struct TerminalLog(Vec<ObservedTerminal>);

impl SourceParseObserver for TerminalLog {
    fn on_event(&mut self, event: SourceParseEvent<'_>) {
        if let SourceParseEvent::TerminalRead {
            terminal,
            span: Some(span),
        } = event
        {
            self.0.push(ObservedTerminal {
                name: terminal.to_owned(),
                span,
            });
        }
    }
}

/// Modernizes only exact `Type name = new Type();` statements.
///
/// The subset is a single simple identifier for both type spellings, empty constructor
/// arguments, and a terminating semicolon. Comments are lexically skipped but any
/// comment inside the replaced expression prevents that edit, so trivia is never erased.
/// Unsupported syntax is preserved. Interpolated strings and incomplete token streams
/// conservatively bypass the entire input. Returned spans are half-open UTF-8 byte offsets;
/// plan setup failures are returned as descriptive strings.
pub fn modernize(source: &str) -> Result<RewriteResult, String> {
    // Interpolated C# strings embed expressions whose nested lexical structure is not modeled.
    if source.contains("$\"") || source.contains("$@\"") || source.contains("@$\"") {
        return Ok(RewriteResult {
            source: source.to_owned(),
            edits: Vec::new(),
        });
    }
    let lexical_spec =
        lexer_source::parse(LEXER).map_err(|error| format!("lexer description: {error:?}"))?;
    let scanner_plan = GlobalScannerPlan::build_default(&lexical_spec)
        .map_err(|error| format!("scanner generation: {error:?}"))?;
    let parser =
        ParserPlan::build(GRAMMAR).map_err(|error| format!("grammar generation: {error:?}"))?;

    let mut scanner = GlobalScanner::new(source, &scanner_plan);
    let mut edits = Vec::new();
    let mut segment_start = 0;
    loop {
        let Some(terminal) = scanner.peek() else {
            match scanner.no_token_cause() {
                NoTokenCause::EndOfInput => break,
                NoTokenCause::LexicalFailure { .. } => {
                    // Without a complete token stream, statement boundaries are unknown; discard
                    // tentative edits rather than risk changing text inside unsupported syntax.
                    return Ok(RewriteResult {
                        source: source.to_owned(),
                        edits: Vec::new(),
                    });
                }
            }
        };
        let span = scanner
            .token_span()
            .ok_or_else(|| "scanner token has no source span".to_owned())?;
        scanner.bump();
        if terminal.name() == "SEMICOLON" {
            let segment = source
                .get(segment_start..span.end)
                .ok_or_else(|| "scanner returned a non-UTF-8 source span".to_owned())?;
            if let Some(edit) = recognize_statement(segment, segment_start, &parser, &scanner_plan)?
            {
                edits.push(edit);
            }
            segment_start = span.end;
        }
    }

    let mut rewritten = source.to_owned();
    for edit in edits.iter().rev() {
        rewritten.replace_range(edit.start..edit.end, &edit.replacement);
    }
    Ok(RewriteResult {
        source: rewritten,
        edits,
    })
}

fn recognize_statement(
    segment: &str,
    offset: usize,
    parser: &ParserPlan,
    scanner_plan: &GlobalScannerPlan,
) -> Result<Option<Edit>, String> {
    let mut scanner = GlobalScanner::new(segment, scanner_plan);
    let mut log = TerminalLog::default();
    if parser.parse_observed(&mut scanner, &mut log).is_err() || log.0.len() != 8 {
        return Ok(None);
    }
    let names = [
        "IDENT",
        "IDENT",
        "EQUALS",
        "NEW",
        "IDENT",
        "LPAREN",
        "RPAREN",
        "SEMICOLON",
    ];
    if log
        .0
        .iter()
        .zip(names)
        .any(|(actual, expected)| actual.name != expected)
    {
        return Ok(None);
    }
    let type_span = log.0[0].span;
    let variable_span = log.0[1].span;
    let new_span = log.0[3].span;
    let constructed_span = log.0[4].span;
    let open_span = log.0[5].span;
    let close_span = log.0[6].span;
    let declared = segment
        .get(type_span.start..type_span.end)
        .ok_or_else(|| "invalid declared-type span".to_owned())?;
    let _variable = segment
        .get(variable_span.start..variable_span.end)
        .ok_or_else(|| "invalid variable span".to_owned())?;
    let constructed = segment
        .get(constructed_span.start..constructed_span.end)
        .ok_or_else(|| "invalid constructed-type span".to_owned())?;
    if declared == "var" || declared != constructed {
        return Ok(None);
    }
    let edit_start = new_span.start;
    let edit_end = close_span.end;
    let replaced = segment
        .get(edit_start..edit_end)
        .ok_or_else(|| "invalid constructor span".to_owned())?;
    // The parser ignores comments as trivia; require whitespace-only gaps within the edit
    // before replacing it, otherwise a source-preserving edit would silently erase comments.
    let token_spans = [new_span, constructed_span, open_span, close_span];
    for pair in token_spans.windows(2) {
        let gap = segment
            .get(pair[0].end..pair[1].start)
            .ok_or_else(|| "invalid trivia span".to_owned())?;
        if !gap.chars().all(char::is_whitespace) {
            return Ok(None);
        }
    }
    if !replaced.starts_with("new") || !replaced.ends_with(')') {
        return Ok(None);
    }
    Ok(Some(Edit {
        start: offset + edit_start,
        end: offset + edit_end,
        replacement: "new()".to_owned(),
    }))
}

#[cfg(test)]
mod tests {
    use super::modernize;

    fn rewrite(source: &str) -> String {
        modernize(source).expect("valid authored plans").source
    }

    #[test]
    fn matching_empty_constructor_is_modernized() {
        assert_eq!(
            rewrite("Widget item = new Widget();"),
            "Widget item = new();"
        );
    }

    #[test]
    fn mismatched_types_var_arguments_and_initializers_are_preserved() {
        let source = "Widget a = new Other();\nvar b = new Widget();\nWidget c = new Widget(1);\nWidget d = new Widget() { };";
        assert_eq!(rewrite(source), source);
    }

    #[test]
    fn multiple_edits_are_applied_without_changing_other_bytes() {
        let source = "// untouched\nWidget first=new Widget();\nOther second = new Other();\n";
        let result = modernize(source).unwrap();
        assert_eq!(
            result.source,
            "// untouched\nWidget first=new();\nOther second = new();\n"
        );
        assert_eq!(result.edits.len(), 2);
    }

    #[test]
    fn pass_is_idempotent() {
        let once = rewrite("Widget item = new Widget();");
        assert_eq!(rewrite(&once), once);
    }

    #[test]
    fn unicode_prefix_keeps_original_utf8_byte_coordinates() {
        let source = "// λ\nWidget item = new Widget();";
        let result = modernize(source).unwrap();
        let start = source.find("new Widget()").unwrap();
        assert_eq!(
            (result.edits[0].start, result.edits[0].end),
            (start, start + "new Widget()".len())
        );
        assert_eq!(result.source, "// λ\nWidget item = new();");
    }

    #[test]
    fn comments_inside_replaced_expression_are_preserved_by_skipping_edit() {
        let source = "Widget item = new /* keep */ Widget();";
        assert_eq!(rewrite(source), source);
    }

    #[test]
    fn string_contents_and_comment_text_are_not_statement_candidates() {
        let source = "string text = \"Widget ghost = new Widget();\"; // Widget nope = new Widget();\nWidget real = new Widget();";
        assert_eq!(rewrite(source), "string text = \"Widget ghost = new Widget();\"; // Widget nope = new Widget();\nWidget real = new();");
    }

    #[test]
    fn incomplete_unsupported_lexeme_skips_the_whole_input() {
        let source = "Widget item = new Widget(); \"unterminated";
        assert_eq!(rewrite(source), source);
    }

    #[test]
    fn interpolation_with_embedded_syntax_skips_the_whole_input() {
        let source = "var text = $\"{Build()}\"; Widget item = new Widget();";
        assert_eq!(rewrite(source), source);
    }
}
