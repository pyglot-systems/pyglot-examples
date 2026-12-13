use pyglot::structural::{compile_query, StructuralSchema};
use pyglot_lab::analysis::{ByteSpan, DefinitionCache};
use pyglot_lab::query_editor::{
    analyze_query_syntax, complete_query, ExpectedCategory, QueryBracketSide,
    QueryCompletionContext, QueryCompletionError, QueryDiagnosticKind, QueryDiagnosticPhase,
    QueryEditor, QueryField, QueryToken, QueryTokenKind,
};
use pyglot_lab::query_file::{
    QueryFileAnchor, QueryFileCompletionError, QueryFileProjectionError, QueryFileSource,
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
    let editor = QueryEditor::new(Some(&schema));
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
    let editor = QueryEditor::new(Some(&schema));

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
    let editor = QueryEditor::new(Some(&schema));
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
    let editor = QueryEditor::new(Some(&schema));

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

/// Schema for the file-dialect tests below: the dialect decides *which* bytes are analyzed, and the
/// schema decides which kinds exist, so file-mode assertions need both.
fn json_schema() -> StructuralSchema {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);
    cache
        .structural_schema("json")
        .expect("valid current schema")
        .clone()
}

fn kinds_and_spans(tokens: &[QueryToken]) -> Vec<(QueryTokenKind, usize, usize)> {
    tokens
        .iter()
        .map(|token| (token.kind, token.span.start, token.span.end))
        .collect()
}

/// The merged token list is what a highlighter consumes whole, so it must tile the file: every byte
/// in exactly one token, spans on character boundaries, no overlap and no gap.
fn assert_tokens_partition_the_file(source: &str, tokens: &[QueryToken]) {
    let mut expected_start = 0;
    for token in tokens {
        assert_eq!(token.span.start, expected_start, "gap before {token:?}");
        assert!(
            token.span.end > token.span.start,
            "zero-width token {token:?}"
        );
        assert!(
            source.is_char_boundary(token.span.start) && source.is_char_boundary(token.span.end),
            "token {token:?} is not aligned to a character boundary"
        );
        expected_start = token.span.end;
    }
    assert_eq!(expected_start, source.len(), "tokens stop short of the end");
}

/// Maps an inline span through the same retained-run intersection the projection uses, refusing the
/// hull, so the test oracle is independent of the projection's own bookkeeping.
fn original_of(file: &QueryFileSource, span: ByteSpan) -> Option<ByteSpan> {
    if span.start == span.end {
        return file.original_anchor(span.start).map(|anchor| ByteSpan {
            start: anchor.left,
            end: anchor.left,
        });
    }
    file.original_spans(span.start..span.end)
        .filter(|spans| spans.len() == 1)
        .map(|mut spans| spans.remove(0))
}

#[test]
fn file_dialect_comments_join_the_token_stream_without_widening() {
    let schema = json_schema();
    let editor = QueryEditor::new(Some(&schema));
    let source = "(A)# c\n";
    let analysis = editor.analyze_file(source);

    assert_eq!(analysis.snapshot().text(), "(A)\n");
    assert_eq!(
        kinds_and_spans(&analysis.tokens),
        vec![
            (QueryTokenKind::OpenDelimiter, 0, 1),
            (QueryTokenKind::KindName, 1, 2),
            // The discriminator: the closing delimiter keeps its own byte. Mapping its two
            // endpoints instead of intersecting them would report [2, 6) and swallow `# c`.
            (QueryTokenKind::CloseDelimiter, 2, 3),
            (QueryTokenKind::Comment, 3, 6),
            (QueryTokenKind::Whitespace, 6, 7),
        ]
    );
    assert_eq!(
        analysis.tokens[2].span,
        ByteSpan { start: 2, end: 3 },
        "a delimiter before a comment must never widen across it"
    );
    assert_tokens_partition_the_file(source, &analysis.tokens);

    // The strict compiler is handed the stripped bytes and nothing else. That the file's own bytes
    // do not compile is the reason the recovered projection can never be executable input.
    assert!(analysis.inline().strict_syntax_valid);
    assert!(compile_query(analysis.snapshot().text()).is_ok());
    assert!(compile_query(source).is_err());
}

#[test]
fn comment_delimiters_are_never_reported_as_delimiters() {
    let schema = json_schema();
    let editor = QueryEditor::new(Some(&schema));
    let source = "()# )(\n";
    let analysis = editor.analyze_file(source);

    assert_eq!(
        kinds_and_spans(&analysis.tokens),
        vec![
            (QueryTokenKind::OpenDelimiter, 0, 1),
            (QueryTokenKind::CloseDelimiter, 1, 2),
            // The `)` and `(` inside the comment are comment bytes: no bracket facts, no delimiter
            // token, and the real boundary between `)` and `#` is exact.
            (QueryTokenKind::Comment, 2, 6),
            (QueryTokenKind::Whitespace, 6, 7),
        ]
    );
    assert_tokens_partition_the_file(source, &analysis.tokens);
    // Bracket facts stay in the analyzed (stripped) space, where the projection's mapped views are
    // its tokens and diagnostics; the comment's parentheses are not among them.
    let closes = analysis
        .inline()
        .bracket_facts
        .iter()
        .filter(|fact| fact.side == QueryBracketSide::Close)
        .collect::<Vec<_>>();
    assert_eq!(
        closes.iter().map(|fact| fact.span).collect::<Vec<_>>(),
        vec![ByteSpan { start: 1, end: 2 }],
        "only the real closing delimiter is a bracket fact"
    );
}

#[test]
fn file_and_inline_dialects_disagree_exactly_where_comments_are() {
    let schema = json_schema();
    let editor = QueryEditor::new(Some(&schema));
    for (source, file_valid, inline_valid) in [
        // An inline `#` is an ordinary name character; a file `#` opens a comment to the line end.
        ("(#) ", false, true),
        ("(X) @#", false, true),
        ("(A)# c\n", true, false),
        // Without a comment the two modes analyze the same bytes and must agree.
        ("(component:Member)", true, true),
    ] {
        let file = editor.analyze_file(source);
        assert_eq!(
            file.inline().strict_syntax_valid,
            file_valid,
            "file mode on {source:?}"
        );
        assert_eq!(
            analyze_query_syntax(source).strict_syntax_valid,
            inline_valid,
            "inline mode on {source:?}"
        );
    }

    // Same offsets, different dialects: the byte `#` at offset 3 is a name character inline and the
    // start of a comment in a file.
    let source = "(A)# c\n";
    let file = editor.analyze_file(source);
    assert_eq!(
        kinds_and_spans(&analyze_query_syntax(source).tokens)[3],
        (QueryTokenKind::KindName, 3, 4),
        "inline mode reads the comment opener as an ordinary name character"
    );
    assert_eq!(
        kinds_and_spans(&file.tokens)[3],
        (QueryTokenKind::Comment, 3, 6)
    );
}

#[test]
fn file_diagnostics_report_original_bytes_and_choose_the_retained_side() {
    let schema = json_schema();
    let editor = QueryEditor::new(Some(&schema));

    let source = "(component:Me\r\n# c";
    let analysis = editor.analyze_file(source);
    let unclosed = analysis
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind == QueryDiagnosticKind::UnclosedPattern)
        .expect("unclosed pattern");
    assert_eq!(
        unclosed.primary,
        Some(ByteSpan { start: 0, end: 1 }),
        "the opening delimiter keeps its own byte"
    );
    assert_eq!(
        unclosed.related,
        Some(ByteSpan { start: 15, end: 15 }),
        "the end-of-text anchor must land on the retained byte before the comment, not inside it"
    );
    assert_eq!(
        original_of(analysis.snapshot(), unclosed.primary.unwrap()),
        unclosed.primary
    );
    assert!(
        !source[15..].starts_with('\r') && !source[15..].starts_with('\n'),
        "the anchor must not point at the comment's bytes"
    );
    for diagnostic in &analysis.diagnostics {
        for span in [diagnostic.primary, diagnostic.related]
            .into_iter()
            .flatten()
        {
            assert_eq!(
                original_of(analysis.snapshot(), span),
                Some(span),
                "{:?} is not the retained-run image of the inline span",
                diagnostic.kind
            );
        }
    }

    // A file that is only a comment still reports the missing pattern at a real file position: the
    // analyzed text is empty, and its end maps to the byte after the comment's terminator.
    let source = "# only\n";
    let analysis = editor.analyze_file(source);
    assert_eq!(
        analysis
            .diagnostics
            .iter()
            .map(|diagnostic| (diagnostic.kind, diagnostic.primary))
            .collect::<Vec<_>>(),
        vec![(
            QueryDiagnosticKind::MissingPattern,
            Some(ByteSpan { start: 7, end: 7 })
        )]
    );
    assert_eq!(analysis.snapshot().comments().len(), 1);
}

#[test]
fn file_completion_refuses_a_cursor_inside_a_comment_and_publishes_its_anchor() {
    let schema = json_schema();
    let editor = QueryEditor::new(Some(&schema));

    let analysis = editor.analyze_file("(component:Me\r\n# c");
    assert_eq!(
        analysis.complete(18),
        Err(QueryFileCompletionError::Projection(
            QueryFileProjectionError::OriginalInsideComment {
                comment: ByteSpan { start: 15, end: 18 },
                anchor: QueryFileAnchor {
                    left: 15,
                    right: 18
                },
            }
        )),
        "a cursor in an end-of-file comment is refused, with the anchor published for the caller"
    );
    assert_eq!(
        analysis.snapshot().original_anchor(15),
        Some(QueryFileAnchor {
            left: 15,
            right: 18
        }),
        "the published anchor is the anchor `original_anchor` reports for that point"
    );
    // Order of the checks: past the file's end is named apart from a mid-scalar offset, and both
    // are refused before any analysis is consulted.
    assert_eq!(
        analysis.complete(20),
        Err(QueryFileCompletionError::Projection(
            QueryFileProjectionError::OriginalPastEnd
        ))
    );
    let analysis = editor.analyze_file("(KΩ) # c");
    assert_eq!(
        analysis.complete(3),
        Err(QueryFileCompletionError::Projection(
            QueryFileProjectionError::OriginalNotCharBoundary
        )),
        "the middle byte of Ω is not a file position"
    );
}

#[test]
fn clamping_a_comment_cursor_would_rewrite_text_the_user_never_selected() {
    let schema = json_schema();
    let editor = QueryEditor::new(Some(&schema));
    let source = "(Me#c\n";
    let analysis = editor.analyze_file(source);

    assert_eq!(
        analysis.complete(3),
        Err(QueryFileCompletionError::Projection(
            QueryFileProjectionError::OriginalInsideComment {
                comment: ByteSpan { start: 3, end: 5 },
                anchor: QueryFileAnchor { left: 3, right: 5 },
            }
        ))
    );
    // What the refused alternative would have done: the anchor's left side is analyzed position 3,
    // which is the end of the name `Me`, so the proposal rewrites that name.
    let clamped =
        complete_query(analysis.snapshot().text(), 3, Some(&schema)).expect("analyzed position");
    assert_eq!(clamped.context, QueryCompletionContext::KindName(None));
    assert_eq!(
        clamped.replacement,
        ByteSpan { start: 1, end: 3 },
        "the clamped proposal replaces the kind name, not the comment"
    );
    let spliced = format!(
        "{}{}{}",
        &analysis.snapshot().text()[..1],
        "Member",
        &analysis.snapshot().text()[3..]
    );
    assert_eq!(spliced, "(Member\n");
}

#[test]
fn file_completion_replacement_denotes_the_same_fragment_in_file_bytes() {
    let schema = json_schema();
    let editor = QueryEditor::new(Some(&schema));

    // A non-zero-width replacement shifted by an earlier comment: the name fragment is the same
    // bytes in both spaces, and the mapped range stops exactly at the comment that follows.
    let source = "# h\n(component:Me) # c\n";
    let analysis = editor.analyze_file(source);
    let completion = analysis.complete(16).expect("cursor inside the kind name");
    assert_eq!(
        completion.completion.context,
        QueryCompletionContext::KindName(Some(pyglot_lab::query_editor::QueryCategory::Component))
    );
    assert_eq!(completion.replacement, ByteSpan { start: 15, end: 17 });
    assert_eq!(
        &source[completion.replacement.start..completion.replacement.end],
        &analysis.snapshot().text()
            [completion.completion.replacement.start..completion.completion.replacement.end]
    );
    let label = completion
        .completion
        .items
        .first()
        .expect("candidates for the `Me` prefix")
        .label
        .clone();
    let spliced = format!(
        "{}{label}{}",
        &source[..completion.replacement.start],
        &source[completion.replacement.end..]
    );
    assert_eq!(spliced, format!("# h\n(component:{label}) # c\n"));
    let after = editor.analyze_file(&spliced);
    assert!(after.inline().strict_syntax_valid);
    assert_eq!(after.inline().schema_valid, Some(true));
    assert_eq!(
        after.snapshot().comments(),
        &[
            ByteSpan { start: 0, end: 3 },
            ByteSpan { start: 23, end: 26 }
        ]
    );

    // A zero-width replacement abutting a comment takes the anchor's left side, the retained side.
    let analysis = editor.analyze_file("(A)# c\n");
    let completion = analysis
        .complete(6)
        .expect("cursor on the comment terminator");
    assert_eq!(
        completion.completion.replacement,
        ByteSpan { start: 3, end: 3 }
    );
    assert_eq!(completion.replacement, ByteSpan { start: 3, end: 3 });
    assert_eq!(
        analysis.snapshot().original_anchor(3),
        Some(QueryFileAnchor { left: 3, right: 6 }),
        "the point really is ambiguous, and left is what the contract selects"
    );

    // A zero-width answer whose file position differs from the analyzed one: everything before the
    // cursor is comment bytes, so the translation is what makes the offset usable at all.
    let analysis = editor.analyze_file("# λ\n(K) ");
    let completion = analysis
        .complete(5)
        .expect("cursor before the opening delimiter");
    assert_eq!(
        completion.completion.replacement,
        ByteSpan { start: 1, end: 1 }
    );
    assert_eq!(completion.replacement, ByteSpan { start: 5, end: 5 });

    // The analyzed bound is measured on stripped bytes, so a cursor inside a trailing comment can
    // also be past the analyzed limit. The comment refusal wins: it is the reason that is true at
    // the coordinate the caller supplied, and a stripped-space reason would describe a position the
    // file does not have.
    let past_bound = "a".repeat(16_500) + "# c";
    let analysis = editor.analyze_file(&past_bound);
    assert!(
        analysis.inline().truncated,
        "the analyzed text is over the bound"
    );
    assert_eq!(
        analysis.complete(past_bound.len()),
        Err(QueryFileCompletionError::Projection(
            QueryFileProjectionError::OriginalInsideComment {
                comment: ByteSpan {
                    start: 16_500,
                    end: 16_503
                },
                anchor: QueryFileAnchor {
                    left: 16_500,
                    right: 16_503
                },
            }
        ))
    );
    assert_eq!(
        editor.complete(analysis.snapshot().text(), 16_500),
        Err(QueryCompletionError::CursorBeyondAnalyzedLimit),
        "the clamped position is the reason the caller must not be handed"
    );
}

#[test]
fn the_size_limit_is_measured_on_stripped_bytes_and_reported_in_file_bytes() {
    let schema = json_schema();
    let editor = QueryEditor::new(Some(&schema));

    // Five thousand comment lines put the file over the bound while the analyzed query is nowhere
    // near it: the limit is on the text the compiler sees, so this file analyzes completely.
    let commented_out = "# c\n".repeat(5_000) + "(component:Member)";
    let analysis = editor.analyze_file(&commented_out);
    assert_eq!(analysis.snapshot().text().len(), 5_018);
    assert!(!analysis.inline().truncated);
    assert!(analysis.inline().strict_syntax_valid);
    assert!(analysis.diagnostics.is_empty());
    assert!(
        analyze_query_syntax(&commented_out).truncated,
        "reading the same bytes in the inline dialect truncates, which is why the mode is chosen"
    );

    // And the other way: the analyzed text passes the bound, and the size diagnostic's primary
    // covers the bytes past it. Those bytes include a comment, so the mapped primary is the first
    // fragment rather than the hull that would cover comment bytes.
    let over_bound = "(A)".repeat(6_000) + "# c\n";
    let analysis = editor.analyze_file(&over_bound);
    let inline = analysis
        .inline()
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind == QueryDiagnosticKind::QueryTooLarge)
        .expect("inline size diagnostic");
    let file = analysis
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind == QueryDiagnosticKind::QueryTooLarge)
        .expect("file size diagnostic");
    assert_eq!(
        inline.primary,
        Some(ByteSpan {
            start: 16_384,
            end: 18_001
        })
    );
    assert_eq!(
        file.primary,
        Some(ByteSpan {
            start: 16_384,
            end: 18_000
        }),
        "the first fragment ends at the comment edge, never at the hull end 18_004"
    );
    assert_eq!(
        analysis.snapshot().comments(),
        &[ByteSpan {
            start: 18_000,
            end: 18_003
        }]
    );
}

// The None-vs-Some(empty) discriminator: the owner distinguishes schema ABSENCE (no grammar
// associated: schema-phase diagnostics are undefined) from schema EMPTINESS (an associated grammar
// with zero kinds: every kind reference is genuinely unknown in that grammar). A consumer that
// collapses them by passing an empty schema to simulate absence produces spurious unknown-kind
// claims about a grammar that does not exist.

#[test]
fn no_schema_suppresses_schema_phase_diagnostics_entirely() {
    // Absence: no grammar is associated with the query source.
    let editor = QueryEditor::new(None);
    let source = "(component:Member)";
    let analysis = editor.analyze(source);

    assert!(
        analysis.strict_syntax_valid,
        "the query is syntactically valid regardless of schema"
    );
    assert!(
        analysis.schema_valid.is_none(),
        "schema_valid must be None when no schema is associated"
    );
    assert!(
        !analysis
            .diagnostics
            .iter()
            .any(|d| d.phase() == QueryDiagnosticPhase::Schema),
        "no schema-phase diagnostics must appear when no schema is associated: {:?}",
        analysis
            .diagnostics
            .iter()
            .filter(|d| d.phase() == QueryDiagnosticPhase::Schema)
            .map(|d| (&d.kind, &d.spelling))
            .collect::<Vec<_>>()
    );
}

#[test]
fn empty_schema_reports_unknown_kinds_as_a_real_grammar() {
    // Emptiness: an associated grammar with zero kinds — every reference is genuinely unknown.
    let empty = StructuralSchema::default();
    let editor = QueryEditor::new(Some(&empty));
    let source = "(component:Member)";
    let analysis = editor.analyze(source);

    assert!(
        analysis.strict_syntax_valid,
        "the query is syntactically valid regardless of schema content"
    );
    assert_eq!(
        analysis.schema_valid,
        Some(false),
        "schema_valid is computed (false: the grammar does not know this kind)"
    );
    let unknown = analysis
        .diagnostics
        .iter()
        .find(|d| d.kind == QueryDiagnosticKind::UnknownKind)
        .expect("unknown-kind diagnostic must fire: the grammar is associated and knows no kinds");
    assert_eq!(unknown.phase(), QueryDiagnosticPhase::Schema);
    assert_eq!(
        unknown.spelling.as_deref(),
        Some("Member"),
        "the diagnostic names the unresolvable kind"
    );
}

#[test]
fn no_schema_completion_offers_category_prefixes_but_no_kind_names() {
    // With no schema, the user still sees category prefixes (component:, terminal:) since those
    // are query-language syntax, not grammar facts. But no kind names are offered — there is no
    // grammar to draw them from.
    let editor = QueryEditor::new(None);
    let source = "(";
    let completion = editor.complete(source, source.len()).unwrap();
    assert!(
        !completion.items.is_empty(),
        "category prefixes are schema-independent and still offered"
    );
    assert!(
        completion
            .items
            .iter()
            .all(|item| item.kind == pyglot_lab::query_editor::QueryCompletionKind::CategoryPrefix),
        "no kind-name items when schema is None: {:?}",
        completion
            .items
            .iter()
            .map(|i| (&i.label, i.kind))
            .collect::<Vec<_>>()
    );
}

#[test]
fn empty_schema_completion_offers_no_kind_names_either() {
    // An empty grammar has no kinds to offer either, so completion behavior matches None.
    // The observable difference is exclusively in diagnostics, not completion.
    let empty = StructuralSchema::default();
    let editor = QueryEditor::new(Some(&empty));
    let source = "(";
    let completion = editor.complete(source, source.len()).unwrap();
    // Category prefixes are still there (language syntax), but no kind names.
    assert!(
        !completion.items.is_empty(),
        "category prefixes are schema-independent and must remain under Some(empty)"
    );
    assert!(
        completion
            .items
            .iter()
            .all(|item| item.kind == pyglot_lab::query_editor::QueryCompletionKind::CategoryPrefix),
        "empty schema has no kinds to offer: {:?}",
        completion
            .items
            .iter()
            .map(|i| (&i.label, i.kind))
            .collect::<Vec<_>>()
    );
}
