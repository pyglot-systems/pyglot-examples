use pyglot::structural::compile_query;
use pyglot_lab::analysis::{ByteSpan, DefinitionCache};
use pyglot_lab::query_editor::{
    analyze_query_syntax, ExpectedCategory, QueryBracketSide, QueryCompletionContext,
    QueryCompletionError, QueryDiagnosticKind, QueryDiagnosticPhase, QueryEditor, QueryTokenKind,
};

const JSON_GRAMMAR: &str = include_str!("../grammars/json.pyglot");
const JSON_LEXER: &str = include_str!("../grammars/json.lex");

#[test]
fn query_tokens_use_exact_utf8_byte_ranges() {
    let source = "(λ (terminal:Ω) @名)";
    let analysis = analyze_query_syntax(source);
    assert!(analysis.strict_syntax_valid);
    assert!(analysis.tolerant_complete);

    let expected = [
        (QueryTokenKind::OpenDelimiter, 0, 1),
        (QueryTokenKind::KindName, 1, 3),
        (QueryTokenKind::Whitespace, 3, 4),
        (QueryTokenKind::OpenDelimiter, 4, 5),
        (QueryTokenKind::CategoryPrefix, 5, 14),
        (QueryTokenKind::KindName, 14, 16),
        (QueryTokenKind::CloseDelimiter, 16, 17),
        (QueryTokenKind::Whitespace, 17, 18),
        (QueryTokenKind::CaptureMarker, 18, 19),
        (QueryTokenKind::CaptureName, 19, 22),
        (QueryTokenKind::CloseDelimiter, 22, 23),
    ];
    assert_eq!(analysis.tokens.len(), expected.len());
    for (token, (kind, start, end)) in analysis.tokens.iter().zip(expected) {
        assert_eq!(token.kind, kind);
        assert_eq!(token.span, ByteSpan { start, end });
        assert!(source.is_char_boundary(start));
        assert!(source.is_char_boundary(end));
    }
}

#[test]
fn incomplete_projection_recovers_frames_but_is_not_executable() {
    let source = "(component:Member (terminal:STRING)";
    let analysis = analyze_query_syntax(source);

    assert!(!analysis.tolerant_complete);
    assert!(!analysis.strict_syntax_valid);
    assert!(analysis.schema_valid.is_none());
    assert!(compile_query(source).is_err());
    assert_eq!(analysis.patterns.len(), 2);
    assert!(analysis.patterns[0].closing.is_none());
    assert!(analysis.patterns[1].closing.is_some());
    assert_eq!(analysis.patterns[0].children, vec![1]);
    assert!(analysis.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == QueryDiagnosticKind::UnclosedPattern
            && diagnostic.primary == Some(ByteSpan { start: 0, end: 1 })
            && diagnostic.related
                == Some(ByteSpan {
                    start: source.len(),
                    end: source.len(),
                })
    }));

    // A recovery node exposes only editor facts, not a QueryPattern that could be executed.
    assert_eq!(analysis.bracket_facts[0].side, QueryBracketSide::Open);
    assert!(analysis.bracket_facts[0].matching.is_none());
    assert!(analysis.bracket_facts[1].matching.is_some());
}

// Exhaustively compare short mixtures of delimiters, qualifiers, captures, whitespace and Unicode
// atoms: tolerant recovery may add editor facts, but its strict-validity bit must track the compiler.
#[test]
fn editor_projection_and_strict_compiler_agree_on_syntax_validity() {
    let atoms = ["(", ")", "@", "A", ":", " ", "λ", "terminal:", "component:"];
    let mut cases = vec![
        "(A)".to_owned(),
        "(terminal:STRING) @text".to_owned(),
        "(component:Member (terminal:STRING) @key) @member".to_owned(),
        "(A) @one @two".to_owned(),
        "((A))".to_owned(),
        "(component:)".to_owned(),
        "(@capture)".to_owned(),
        "(A".to_owned(),
        "(A) (B)".to_owned(),
    ];

    fn enumerate(prefix: &mut String, remaining: usize, atoms: &[&str], cases: &mut Vec<String>) {
        cases.push(prefix.clone());
        if remaining == 0 {
            return;
        }
        for atom in atoms {
            prefix.push_str(atom);
            enumerate(prefix, remaining - 1, atoms, cases);
            prefix.truncate(prefix.len() - atom.len());
        }
    }
    enumerate(&mut String::new(), 4, &atoms, &mut cases);

    for source in cases {
        let strict_accepts = compile_query(&source).is_ok();
        let analysis = analyze_query_syntax(&source);
        assert_eq!(analysis.strict_syntax_valid, strict_accepts, "{source:?}");
        assert_eq!(analysis.tolerant_complete, strict_accepts, "{source:?}");
    }
}

#[test]
fn query_schema_errors_point_at_the_kind_spelling() {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);
    let schema = cache
        .structural_schema("json")
        .expect("valid current schema")
        .clone();
    let editor = QueryEditor::new(&schema);
    let source = "(component:Missing)";
    let analysis = editor.analyze(source);

    assert!(analysis.strict_syntax_valid);
    assert!(analysis.tolerant_complete);
    let diagnostic = analysis
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind == QueryDiagnosticKind::UnknownKind)
        .expect("unknown component kind is diagnosed");
    let start = source.find("Missing").unwrap();
    assert_eq!(diagnostic.phase(), QueryDiagnosticPhase::Schema);
    assert_eq!(
        diagnostic.primary,
        Some(ByteSpan {
            start,
            end: start + 7
        })
    );
    assert_eq!(diagnostic.related, Some(ByteSpan { start: 1, end: 11 }));
    assert_eq!(diagnostic.expected, Some(ExpectedCategory::Component));
    assert_eq!(analysis.schema_valid, Some(false));
}

#[test]
fn schema_completion_replaces_only_the_name_fragment() {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);
    let schema = cache
        .structural_schema("json")
        .expect("valid current schema")
        .clone();
    let editor = QueryEditor::new(&schema);

    let component_query = "(component:Mem";
    let component = editor
        .complete(component_query, component_query.len())
        .unwrap();
    let component_start = component_query.find("Mem").unwrap();
    assert_eq!(
        component.context,
        QueryCompletionContext::KindName(Some(pyglot_lab::query_editor::QueryCategory::Component))
    );
    assert_eq!(
        component.replacement,
        ByteSpan {
            start: component_start,
            end: component_query.len()
        }
    );
    assert!(component.items.iter().any(|item| item.label == "Member"));
    assert!(component
        .items
        .iter()
        .all(|item| item.insert_text != "component:Member"));

    let terminal_query = "(terminal:STR";
    let terminal = editor
        .complete(terminal_query, terminal_query.len())
        .unwrap();
    let terminal_start = terminal_query.find("STR").unwrap();
    assert_eq!(
        terminal.replacement,
        ByteSpan {
            start: terminal_start,
            end: terminal_query.len()
        }
    );
    assert!(terminal.items.iter().any(|item| item.label == "STRING"));

    let partial_prefix = "(term";
    let prefix = editor
        .complete(partial_prefix, partial_prefix.len())
        .unwrap();
    assert_eq!(prefix.context, QueryCompletionContext::KindName(None));
    assert_eq!(prefix.replacement, ByteSpan { start: 1, end: 5 });
    assert!(prefix
        .items
        .iter()
        .any(|item| item.insert_text == "terminal:"));

    let full_prefix = "(terminal:";
    let category = editor.complete(full_prefix, 6).unwrap();
    assert_eq!(category.context, QueryCompletionContext::CategoryPrefix);
    assert_eq!(category.replacement, ByteSpan { start: 1, end: 10 });
    assert!(category
        .items
        .iter()
        .any(|item| item.insert_text == "terminal:"));

    let empty = editor.complete("", 0).unwrap();
    assert_eq!(empty.context, QueryCompletionContext::Other);
    assert!(empty.items.is_empty());

    assert_eq!(
        editor.complete("(terminal:Ω", 11),
        Err(QueryCompletionError::CursorNotCharBoundary)
    );
}

// Exercise the adapter's actual splice contract, including the point where replacing text before
// `@` would produce the wrong token order; a selected candidate must yield compilable query bytes.
#[test]
fn capture_completion_respects_marker_boundaries_and_selected_edit_compiles() {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);
    let schema = cache
        .structural_schema("json")
        .expect("valid current schema")
        .clone();
    let editor = QueryEditor::new(&schema);
    let source = "(A (B) @inner (C) @)";
    assert!(compile_query(source).is_err());

    let marker_start = source.rfind('@').expect("empty capture marker");
    let marker_end = marker_start + 1;
    let before_marker = editor.complete(source, marker_start).unwrap();
    assert_eq!(before_marker.context, QueryCompletionContext::AfterPattern);
    assert!(before_marker.items.is_empty());

    let after_marker = editor.complete(source, marker_end).unwrap();
    assert_eq!(after_marker.context, QueryCompletionContext::CaptureName);
    assert_eq!(
        after_marker.replacement,
        ByteSpan {
            start: marker_end,
            end: marker_end
        }
    );
    let capture = after_marker
        .items
        .iter()
        .find(|item| item.label == "inner")
        .expect("reuse the prior capture name");
    let completed = format!(
        "{}{}{}",
        &source[..after_marker.replacement.start],
        capture.insert_text,
        &source[after_marker.replacement.end..]
    );
    assert_eq!(completed, "(A (B) @inner (C) @inner)");
    assert!(compile_query(&completed).is_ok(), "{completed:?}");
}

#[test]
fn unexpected_token_expected_categories_are_contextual() {
    let second_root = "(A) (B)";
    let second_root_diagnostic = analyze_query_syntax(second_root)
        .diagnostics
        .into_iter()
        .find(|diagnostic| diagnostic.kind == QueryDiagnosticKind::UnexpectedToken)
        .expect("second root opener is unexpected");
    assert_eq!(
        second_root_diagnostic.primary,
        Some(ByteSpan { start: 4, end: 5 })
    );
    assert_eq!(second_root_diagnostic.expected, None);

    let root_capture = "@foo";
    let root_capture_diagnostic = analyze_query_syntax(root_capture)
        .diagnostics
        .into_iter()
        .find(|diagnostic| diagnostic.kind == QueryDiagnosticKind::UnexpectedToken)
        .expect("a capture cannot replace the root pattern");
    assert_eq!(
        root_capture_diagnostic.primary,
        Some(ByteSpan { start: 0, end: 1 })
    );
    assert_eq!(
        root_capture_diagnostic.expected,
        Some(ExpectedCategory::OpeningDelimiter)
    );

    for (source, token_span) in [
        ("(A B)", ByteSpan { start: 3, end: 4 }),
        ("(A) B", ByteSpan { start: 4, end: 5 }),
        ("(A) )", ByteSpan { start: 4, end: 5 }),
        ("(A) @one @two", ByteSpan { start: 9, end: 10 }),
    ] {
        let diagnostic = analyze_query_syntax(source)
            .diagnostics
            .into_iter()
            .find(|diagnostic| {
                diagnostic.kind == QueryDiagnosticKind::UnexpectedToken
                    && diagnostic.primary == Some(token_span)
            })
            .unwrap_or_else(|| panic!("expected unexpected token at {token_span:?} in {source:?}"));
        assert_eq!(diagnostic.expected, None, "{source:?}");
    }
}

#[test]
fn query_only_facade_has_no_target_parse_input_or_path() {
    let mut cache = DefinitionCache::default();
    let configured = cache.configure("json", JSON_GRAMMAR, JSON_LEXER);
    assert!(configured.ready);
    let schema = cache
        .structural_schema("json")
        .expect("valid current schema")
        .clone();
    let editor = QueryEditor::new(&schema);

    for query in ["(component:Member)", "(terminal:STRING)"] {
        let analysis = editor.analyze(query);
        assert!(analysis.strict_syntax_valid);
        assert_eq!(analysis.schema_valid, Some(true));
        assert!(analysis.diagnostics.is_empty());
    }
    let completion = editor.complete("(component:Mem", 14).unwrap();
    assert!(!completion.items.is_empty());

    // QueryEditor methods take only query bytes and immutable schema; target parsing remains a
    // separate explicit DefinitionCache::inspect operation that this API cannot call.
    assert_eq!(cache.status("json").unwrap().builds, 1);
}

#[test]
fn invalid_current_definition_does_not_expose_a_stale_schema() {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);
    assert!(cache.structural_schema("json").is_some());
    assert!(
        !cache
            .configure("json", "axiom Value\nValue =\n", JSON_LEXER)
            .ready
    );
    assert!(cache.structural_schema("json").is_none());
}

#[test]
fn query_whitespace_ranges_preserve_crlf_and_lone_cr_bytes() {
    let source = "(A)\r\n(B)\r(C)";
    let analysis = analyze_query_syntax(source);
    let whitespace = analysis
        .tokens
        .iter()
        .filter(|token| token.kind == QueryTokenKind::Whitespace)
        .map(|token| token.span)
        .collect::<Vec<_>>();
    assert_eq!(
        whitespace,
        vec![ByteSpan { start: 3, end: 5 }, ByteSpan { start: 8, end: 9 }]
    );
    assert!(
        !analysis.strict_syntax_valid,
        "the strict language accepts one root only"
    );
}

#[test]
fn query_size_and_nesting_limits_remain_strict_and_bounded() {
    let at_limit = format!(
        "(A){}",
        " ".repeat(pyglot_lab::query_editor::MAX_QUERY_BYTES - 3)
    );
    let accepted = analyze_query_syntax(&at_limit);
    assert!(accepted.strict_syntax_valid);
    assert!(accepted.tolerant_complete);
    assert!(!accepted.truncated);

    let over_limit = format!("{at_limit}Ω");
    let too_large = analyze_query_syntax(&over_limit);
    assert!(too_large.truncated);
    assert!(!too_large.strict_syntax_valid);
    assert!(!too_large.tolerant_complete);
    assert!(too_large
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.kind == QueryDiagnosticKind::QueryTooLarge));

    let mut too_deep = "(A)".to_owned();
    for _ in 0..128 {
        too_deep = format!("(A {too_deep})");
    }
    let deep = analyze_query_syntax(&too_deep);
    assert!(!deep.strict_syntax_valid);
    assert!(!deep.tolerant_complete);
    assert!(deep
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.kind == QueryDiagnosticKind::NestingLimit));
}
