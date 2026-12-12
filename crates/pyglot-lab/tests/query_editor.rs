use pyglot::structural::compile_query;
use pyglot_lab::analysis::{ByteSpan, DefinitionCache};
use pyglot_lab::query_editor::{
    analyze_query_syntax, ExpectedCategory, QueryBracketSide, QueryCompletionContext,
    QueryCompletionError, QueryDiagnosticKind, QueryDiagnosticPhase, QueryEditor, QueryField,
    QueryTokenKind,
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

// Exhaustively compare mixtures of up to four atoms from a fixed atom set (delimiters,
// qualifiers, captures, whitespace, Unicode) plus a few longer handcrafted queries: tolerant
// recovery may add editor facts, but its strict-validity bit must track the compiler. The
// exhaustiveness claim holds only within that bound — longer mixtures, multi-character field
// labels, `#`, and exotic whitespace are covered by the targeted control sets below, not by
// this enumeration.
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

// The core-oracle control set, pinned against the strict compiler. The two positive controls
// must carry no editor syntax diagnostics and must compile; the negative controls must be invalid
// with boundary-precise recovery facts; the final five are syntactically valid even though the
// file dialect would read their `#` or `:` differently (the dialect divergence is pinned in
// `query_file::tests::file_dialect_is_not_inline_equivalent`).
#[test]
fn core_oracle_control_set_pins_validity_and_field_recovery_facts() {
    let controls = [
        ("(Range end:(component:Expression) @last)", true),
        (
            "(component:Member (terminal:STRING) @key (component:Value) @value)",
            true,
        ),
        ("(terminal:)", false),
        ("(component:)", false),
        ("(X : (Y))", false),
        ("(X x:)", false),
        ("(X) @ name", false),
        ("(X) @", false),
        ("(X field: @x)", false),
        ("(#)", true),
        ("(X) @#", true),
        ("(component::)", true),
        ("(:)", true),
        ("(X field::(Y))", true),
    ];
    for (source, valid) in controls {
        let analysis = analyze_query_syntax(source);
        assert_eq!(analysis.strict_syntax_valid, valid, "{source:?}");
        assert_eq!(analysis.tolerant_complete, valid, "{source:?}");
        assert_eq!(compile_query(source).is_ok(), valid, "{source:?}");
        if valid {
            assert!(analysis.diagnostics.is_empty(), "{source:?}");
        }
    }

    // Category-prefixed heads with no kind are diagnosed at the empty kind position, not as
    // field labels: head-position spellings follow the head rules, never the child field rules.
    for (source, end) in [("(terminal:)", 10), ("(component:)", 11)] {
        let analysis = analyze_query_syntax(source);
        assert!(
            analysis.diagnostics.iter().any(|diagnostic| {
                diagnostic.kind == QueryDiagnosticKind::MissingKind
                    && diagnostic.primary == Some(ByteSpan { start: end, end })
            }),
            "{source:?}"
        );
    }

    // A dangling field label is diagnosed at its own boundary and related to the node it failed
    // to introduce; recovery never attaches it to a node nor fabricates a child for it.
    let dangling = analyze_query_syntax("(X x:)");
    assert!(dangling.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == QueryDiagnosticKind::ExpectedChildPattern
            && diagnostic.primary == Some(ByteSpan { start: 3, end: 5 })
            && diagnostic.related == Some(ByteSpan { start: 0, end: 1 })
            && diagnostic.expected == Some(ExpectedCategory::OpeningDelimiter)
    }));
    assert!(dangling.patterns[0].field.is_none());
    assert!(dangling.patterns[0].children.is_empty());

    // A capture marker where the field's child pattern belongs is diagnosed the same way, and
    // the capture itself then has no just-closed child to attach to.
    let capture_instead = analyze_query_syntax("(X field: @x)");
    assert!(capture_instead.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == QueryDiagnosticKind::ExpectedChildPattern
            && diagnostic.primary == Some(ByteSpan { start: 3, end: 9 })
            && diagnostic.related == Some(ByteSpan { start: 0, end: 1 })
    }));
    assert!(capture_instead.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == QueryDiagnosticKind::UnexpectedToken
            && diagnostic.primary == Some(ByteSpan { start: 10, end: 11 })
    }));
    assert!(capture_instead.patterns[0].children.is_empty());

    // A colon-only spelling is not a field label anywhere: in child position it is an unexpected
    // token at its own byte, never a FieldName token, and never a recovered field.
    let colon_only = analyze_query_syntax("(X : (Y))");
    assert!(colon_only.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == QueryDiagnosticKind::UnexpectedToken
            && diagnostic.primary == Some(ByteSpan { start: 3, end: 4 })
    }));
    assert!(colon_only
        .tokens
        .iter()
        .all(|token| token.kind != QueryTokenKind::FieldName));
    assert!(colon_only
        .patterns
        .iter()
        .all(|pattern| pattern.field.is_none()));

    // Capture negatives keep their own boundary facts: the empty marker is the primary span.
    let empty_capture = analyze_query_syntax("(X) @");
    assert!(empty_capture.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == QueryDiagnosticKind::MissingCaptureName
            && diagnostic.primary == Some(ByteSpan { start: 4, end: 5 })
    }));
    let spaced_capture = analyze_query_syntax("(X) @ name");
    assert!(spaced_capture.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == QueryDiagnosticKind::MissingCaptureName
            && diagnostic.primary == Some(ByteSpan { start: 4, end: 5 })
    }));
    assert!(spaced_capture.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == QueryDiagnosticKind::UnexpectedToken
            && diagnostic.primary == Some(ByteSpan { start: 6, end: 10 })
    }));
}

// Field tokens split a child-position label from its delimiter, and a consumed label is recovered
// on the child node it introduced — with the full field span and the label-only span kept apart.
// Head-position spellings stay head tokens even when they look like fields in child position.
#[test]
fn field_tokens_split_label_and_delimiter_and_recover_on_the_child_node() {
    let source = "(A x:(B) @c)";
    let analysis = analyze_query_syntax(source);
    assert!(analysis.strict_syntax_valid);
    assert!(analysis.tolerant_complete);

    let field_tokens = analysis
        .tokens
        .iter()
        .filter(|token| {
            matches!(
                token.kind,
                QueryTokenKind::FieldName | QueryTokenKind::FieldDelimiter
            )
        })
        .map(|token| (token.kind, token.span))
        .collect::<Vec<_>>();
    assert_eq!(
        field_tokens,
        vec![
            (QueryTokenKind::FieldName, ByteSpan { start: 3, end: 4 }),
            (
                QueryTokenKind::FieldDelimiter,
                ByteSpan { start: 4, end: 5 }
            ),
        ]
    );

    // The recovered field keeps the whole label span and the label-only span as distinct facts.
    let child = &analysis.patterns[1];
    assert_eq!(
        child.field,
        Some(QueryField {
            name: "x".to_owned(),
            span: ByteSpan { start: 3, end: 5 },
            name_span: ByteSpan { start: 3, end: 4 },
        })
    );
    // The root head is not a field, and its tokens are head tokens.
    assert!(analysis.patterns[0].field.is_none());
    assert_eq!(analysis.tokens[1].kind, QueryTokenKind::KindName);

    // The positive control's nested field recovers the same way one level deeper.
    let nested = analyze_query_syntax("(Range end:(component:Expression) @last)");
    assert!(nested.strict_syntax_valid);
    assert_eq!(
        nested.patterns[1].field,
        Some(QueryField {
            name: "end".to_owned(),
            span: ByteSpan { start: 7, end: 11 },
            name_span: ByteSpan { start: 7, end: 10 },
        })
    );
    // `component:Expression` is a head-position spelling: category prefix plus kind, never a
    // field token, even though it sits in a child position of the outer pattern.
    assert!(nested
        .tokens
        .iter()
        .any(|token| token.kind == QueryTokenKind::CategoryPrefix
            && token.span == ByteSpan { start: 12, end: 22 }));
}
