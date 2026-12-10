use std::collections::BTreeMap;

use super::analysis::{ByteSpan, DefinitionCache, StructureNode};
use super::highlighting::{apply_highlights, HighlightConfiguration, StructuralHighlightRule};

const JSON_GRAMMAR: &str = include_str!("../grammars/json.pyglot");
const JSON_LEXER: &str = include_str!("../grammars/json.lex");
const PARENS_GRAMMAR: &str = include_str!("../grammars/parentheses.pyglot");
const PARENS_LEXER: &str = include_str!("../grammars/parentheses.lex");
const GRAMMAR_META_GRAMMAR: &str = include_str!("../grammars/pyglot-grammar.pyglot");
const GRAMMAR_META_LEXER: &str = include_str!("../grammars/pyglot-grammar.lex");
const LEXER_META_GRAMMAR: &str = include_str!("../grammars/pyglot-lexer.pyglot");
const LEXER_META_LEXER: &str = include_str!("../grammars/pyglot-lexer.lex");

fn structure_spans_within(nodes: &[StructureNode], source_len: usize) -> bool {
    nodes.iter().all(|node| {
        node.span
            .is_none_or(|span| span.start <= source_len && span.end <= source_len)
            && structure_spans_within(&node.children, source_len)
    })
}

#[test]
fn generated_language_plans_are_cached_per_authored_definition() {
    let mut cache = DefinitionCache::default();
    let first = cache.configure("json", JSON_GRAMMAR, JSON_LEXER);
    assert!(first.ready, "{first:?}");
    assert_eq!(first.builds, 1);
    assert_eq!(first.plan_revision, Some(first.definition_revision));

    let second = cache.configure("json", JSON_GRAMMAR, JSON_LEXER);
    assert!(second.reused_plan);
    assert_eq!(second.builds, 1);
    assert_eq!(second.cache_hits, 1);

    let input = r#"{"name":"λ","items":[1,true,null]}"#;
    let result = cache.inspect("json", input);
    assert!(result.accepted, "{result:?}");
    assert!(!result.partial);
    assert_eq!(result.tokens[0].terminal, "LBRACE");
    assert_eq!(result.tokens[1].lexeme, "\"name\"");
    let root = result
        .structure
        .first()
        .expect("accepted parse has a root component");
    assert_eq!(root.kind, "component");
    assert_eq!(
        root.span,
        Some(ByteSpan {
            start: 0,
            end: input.len()
        })
    );
}

#[test]
fn distinct_authored_languages_keep_independent_plans() {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);
    assert!(
        cache
            .configure("parentheses", PARENS_GRAMMAR, PARENS_LEXER)
            .ready
    );

    let json = cache.inspect("json", "[1,null]");
    let parens = cache.inspect("parentheses", "((()))");
    assert!(json.accepted, "{json:?}");
    assert!(parens.accepted, "{parens:?}");
    assert_eq!(json.language, "json");
    assert_eq!(parens.language, "parentheses");
    assert_eq!(cache.status("json").unwrap().builds, 1);
    assert_eq!(cache.status("parentheses").unwrap().builds, 1);
    assert!(!cache.status("json").unwrap().reused_plan);
}

#[test]
fn invalid_description_has_source_span_and_never_uses_last_good_plan() {
    let mut cache = DefinitionCache::default();
    let good = cache.configure("json", JSON_GRAMMAR, JSON_LEXER);
    let broken = "axiom Value\nValue =\n";
    let invalid = cache.configure("json", broken, JSON_LEXER);
    assert!(!invalid.ready);
    assert_eq!(invalid.last_good_revision, good.plan_revision);
    assert_eq!(invalid.diagnostics[0].category, "grammar_source");
    assert!(invalid.diagnostics[0].span.is_some());

    let withheld = cache.inspect("json", "null");
    assert!(!withheld.ready);
    assert!(!withheld.accepted);
    assert!(withheld.tokens.is_empty());
    assert!(withheld.diagnostics[0]
        .message
        .contains("last-good parser was not used"));

    let restored = cache.configure("json", JSON_GRAMMAR, JSON_LEXER);
    assert!(restored.ready);
    assert!(restored.reused_plan);
    assert_eq!(restored.builds, 2);
    assert_eq!(
        cache.inspect("json", "null").plan_revision,
        good.plan_revision
    );
}

#[test]
fn lexer_description_diagnostics_preserve_utf8_byte_spans() {
    let mut cache = DefinitionCache::default();
    let invalid_lexer = "R = \"λ\" -> T\nR = \"x\" -> X\n";
    let result = cache.configure("bad-lexer", JSON_GRAMMAR, invalid_lexer);
    assert!(!result.ready);
    let diagnostic = result
        .diagnostics
        .first()
        .expect("duplicate lexical rule diagnostic");
    assert_eq!(diagnostic.category, "lexer_source");
    let span = diagnostic
        .span
        .expect("source error has an exact byte span");
    assert!(span.start > invalid_lexer.find('λ').unwrap());
    assert!(invalid_lexer.is_char_boundary(span.start));
    assert!(invalid_lexer.is_char_boundary(span.end));
}

#[test]
fn target_failure_keeps_committed_tokens_and_partial_structure_labeled() {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);
    let result = cache.inspect("json", "[1,");
    assert!(!result.accepted);
    assert!(result.partial);
    assert_eq!(result.diagnostics[0].category, "early_eof");
    assert_eq!(
        result.diagnostics[0].span,
        Some(ByteSpan { start: 3, end: 3 })
    );
    assert_eq!(result.tokens.last().unwrap().terminal, "COMMA");
    assert_eq!(result.lexical_tokens.len(), 3);
    assert!(!result.structure.is_empty());
}

#[test]
fn lexical_scan_continues_after_the_parser_rejects_input() {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);

    let result = cache.inspect("json", "null null @");
    assert!(!result.accepted);
    assert_eq!(result.lexical_tokens.len(), 2);
    assert_eq!(result.lexical_tokens[1].terminal, "NULL");
    assert_eq!(result.lexical_diagnostics[0].category, "lexical_failure");
    assert_eq!(
        result.lexical_diagnostics[0].span,
        Some(ByteSpan { start: 10, end: 11 })
    );
}

#[test]
fn same_terminal_gets_distinct_component_paths_for_key_and_value() {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);
    let result = cache.inspect("json", r#"{"key":"value"}"#);
    let strings = result
        .lexical_tokens
        .iter()
        .filter(|token| token.terminal == "STRING")
        .collect::<Vec<_>>();

    assert_eq!(strings.len(), 2);
    assert!(strings[0].component_path.ends_with(&["Member".into()]));
    assert!(strings[1]
        .component_path
        .ends_with(&["Member".into(), "Value".into()]));
}

#[test]
fn current_lexer_remains_available_during_invalid_grammar_edits() {
    let mut cache = DefinitionCache::default();
    assert!(cache.configure("json", JSON_GRAMMAR, JSON_LEXER).ready);
    let invalid = cache.configure("json", "axiom Value\nValue =\n", PARENS_LEXER);
    assert!(!invalid.ready);

    let result = cache.inspect("json", "(()");
    assert!(!result.ready);
    assert!(
        result.tokens.is_empty(),
        "invalid grammar parser was not withheld"
    );
    assert_eq!(
        result
            .lexical_tokens
            .iter()
            .map(|token| token.terminal.as_str())
            .collect::<Vec<_>>(),
        ["LEFT", "LEFT", "RIGHT"]
    );
}

#[test]
fn scanner_generation_conflicts_do_not_claim_source_ranges() {
    let grammar = "axiom Root\nterminal X\nterminal Y\nRoot = X | Y\n";
    let lexer = "A = \"x\" -> X\nB = \"x\" -> Y\n";
    let report = DefinitionCache::default().configure("ambiguous", grammar, lexer);

    assert!(!report.ready);
    assert_eq!(report.diagnostics[0].category, "scanner_conflict");
    assert!(report.diagnostics[0].span.is_none());
}

#[test]
fn pyglot_descriptions_are_highlighted_by_generated_meta_languages() {
    let mut cache = DefinitionCache::default();
    let grammar_config =
        cache.configure("pyglot-grammar", GRAMMAR_META_GRAMMAR, GRAMMAR_META_LEXER);
    assert!(grammar_config.ready, "{grammar_config:?}");
    let lexer_config = cache.configure("pyglot-lexer", LEXER_META_GRAMMAR, LEXER_META_LEXER);
    assert!(lexer_config.ready, "{lexer_config:?}");

    let grammar_meta = cache.inspect_description("pyglot-grammar", GRAMMAR_META_GRAMMAR);
    assert!(grammar_meta.accepted, "{grammar_meta:?}");
    let lexer_meta = cache.inspect_description("pyglot-lexer", LEXER_META_LEXER);
    assert!(lexer_meta.accepted, "{lexer_meta:?}");

    let grammar_source =
        JSON_GRAMMAR.trim_end_matches(|character| character == '\n' || character == '\r');
    let grammar = cache.inspect_description("pyglot-grammar", grammar_source);
    assert!(grammar.accepted, "{grammar:?}");
    assert!(
        grammar.events.is_empty(),
        "virtual delimiter event escaped normalization"
    );
    assert!(grammar.lexical_tokens.iter().all(|token| {
        token.span.is_none_or(|span| {
            span.start <= grammar_source.len() && span.end <= grammar_source.len()
        })
    }));
    assert!(grammar.tokens.iter().all(|token| {
        token.span.is_none_or(|span| {
            span.start <= grammar_source.len() && span.end <= grammar_source.len()
        })
    }));
    assert!(structure_spans_within(
        &grammar.structure,
        grammar_source.len()
    ));
    let root = grammar
        .structure
        .first()
        .expect("meta-language root structure");
    assert_eq!(root.name, "Grammar");
    assert_eq!(
        root.span.expect("source-backed root span").end,
        grammar_source.len()
    );

    for (ending, source) in [
        ("leading blank", format!("\n{grammar_source}")),
        ("CRLF", grammar_source.replace('\n', "\r\n")),
        ("standalone CR", grammar_source.replace('\n', "\r")),
    ] {
        let report = cache.inspect_description("pyglot-grammar", &source);
        assert!(
            report.accepted,
            "{ending} grammar description was rejected: {report:?}"
        );
    }
    let leading_json_grammar = format!("\n{JSON_GRAMMAR}");
    assert!(
        cache
            .configure("json", &leading_json_grammar, JSON_LEXER)
            .ready
    );
    let crlf_json_grammar = JSON_GRAMMAR.replace('\n', "\r\n");
    assert!(
        cache
            .configure("json", &crlf_json_grammar, JSON_LEXER)
            .ready
    );

    let lexer_source =
        JSON_LEXER.trim_end_matches(|character| character == '\n' || character == '\r');
    for (ending, source) in [
        ("leading blank", format!("\n{lexer_source}")),
        ("CRLF", lexer_source.replace('\n', "\r\n")),
        ("standalone CR", lexer_source.replace('\n', "\r")),
    ] {
        let report = cache.inspect_description("pyglot-lexer", &source);
        assert!(
            report.accepted,
            "{ending} lexer description was rejected: {report:?}"
        );
    }
    let leading_json_lexer = format!("\n{JSON_LEXER}");
    assert!(
        cache
            .configure("json", JSON_GRAMMAR, &leading_json_lexer)
            .ready
    );
    let crlf_json_lexer = JSON_LEXER.replace('\n', "\r\n");
    assert!(
        cache
            .configure("json", JSON_GRAMMAR, &crlf_json_lexer)
            .ready
    );

    let incomplete_description = "axiom Value\nValue =";
    let incomplete = cache.inspect_description("pyglot-grammar", incomplete_description);
    assert!(
        !incomplete.accepted,
        "incomplete description unexpectedly parsed"
    );
    assert!(
        incomplete.diagnostics.iter().any(|diagnostic| {
            diagnostic.span.is_some_and(|span| {
                span.start == incomplete_description.len()
                    && span.end == incomplete_description.len()
            })
        }),
        "virtual-LF EOF diagnostic was not clipped to the original source end: {incomplete:?}"
    );
    assert!(
        incomplete.lexical_tokens.iter().all(|token| {
            token.terminal != "NEWLINE"
                || token
                    .span
                    .is_some_and(|span| span.end <= incomplete_description.len())
        }),
        "synthetic final NEWLINE escaped as a source token"
    );
    assert!(structure_spans_within(
        &incomplete.structure,
        incomplete_description.len()
    ));

    let grammar_styles = HighlightConfiguration {
        terminal_types: BTreeMap::from([("IDENT".into(), "variable".into())]),
        structural_rules: vec![
            StructuralHighlightRule {
                terminal: "IDENT".into(),
                component_path_suffix: vec!["DeclarationKind".into()],
                token_type: "keyword".into(),
                group: None,
                modifier: None,
            },
            StructuralHighlightRule {
                terminal: "IDENT".into(),
                component_path_suffix: vec!["DeclarationName".into()],
                token_type: "type".into(),
                group: None,
                modifier: None,
            },
            StructuralHighlightRule {
                terminal: "IDENT".into(),
                component_path_suffix: vec!["RuleDefinition".into()],
                token_type: "type".into(),
                group: None,
                modifier: None,
            },
        ],
        ..HighlightConfiguration::default()
    };
    let styled_grammar = apply_highlights(&grammar.lexical_tokens, &grammar_styles);
    let grammar_rule_name = grammar
        .lexical_tokens
        .iter()
        .enumerate()
        .find(|(_, token)| {
            token.terminal == "IDENT"
                && token.lexeme == "Value"
                && token
                    .component_path
                    .last()
                    .is_some_and(|part| part == "RuleDefinition")
        })
        .map(|(index, _)| index)
        .expect("grammar definition name token");
    let grammar_reference = grammar
        .lexical_tokens
        .iter()
        .enumerate()
        .find(|(_, token)| {
            token.terminal == "IDENT"
                && token.lexeme == "Value"
                && token
                    .component_path
                    .last()
                    .is_some_and(|part| part == "Atom")
        })
        .map(|(index, _)| index)
        .expect("grammar reference token");
    assert_eq!(styled_grammar[grammar_rule_name].token_type, "type");
    assert_eq!(styled_grammar[grammar_reference].token_type, "variable");
    assert!(!styled_grammar[grammar_reference].structural);

    let json_lexer = cache.inspect_description("pyglot-lexer", JSON_LEXER);
    assert!(json_lexer.accepted, "{json_lexer:?}");
    assert!(json_lexer
        .lexical_tokens
        .iter()
        .any(|token| token.terminal == "CHARACTER_CLASS"));
    assert!(json_lexer
        .lexical_tokens
        .iter()
        .any(|token| token.terminal == "COUNTED_REPEAT"));
    assert!(!json_lexer
        .lexical_tokens
        .iter()
        .any(|token| token.terminal == "REGEX"));

    // Raw regex remains independently covered while the JSON
    // description uses only native lexical expressions.
    let raw_lexer = cache.inspect_description(
        "pyglot-lexer",
        "TOKEN = /[a-z]+/ -> TOKEN\n",
    );
    assert!(raw_lexer.accepted, "{raw_lexer:?}");
    assert!(raw_lexer
        .lexical_tokens
        .iter()
        .any(|token| token.terminal == "REGEX"));
    assert!(json_lexer
        .lexical_tokens
        .iter()
        .any(|token| token.terminal == "COMMENT"));

    let lexer = cache.inspect_description("pyglot-lexer", PARENS_LEXER);
    assert!(lexer.accepted, "{lexer:?}");
    let lexer_styles = HighlightConfiguration {
        terminal_types: BTreeMap::from([("IDENT".into(), "variable".into())]),
        structural_rules: vec![
            StructuralHighlightRule {
                terminal: "IDENT".into(),
                component_path_suffix: vec!["Rule".into()],
                token_type: "function".into(),
                group: None,
                modifier: None,
            },
            StructuralHighlightRule {
                terminal: "IDENT".into(),
                component_path_suffix: vec!["Target".into()],
                token_type: "enumMember".into(),
                group: None,
                modifier: None,
            },
        ],
        ..HighlightConfiguration::default()
    };
    let styled_lexer = apply_highlights(&lexer.lexical_tokens, &lexer_styles);
    let left_names = lexer
        .lexical_tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| token.terminal == "IDENT" && token.lexeme == "LEFT")
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    assert_eq!(left_names.len(), 2);
    assert_eq!(styled_lexer[left_names[0]].token_type, "function");
    assert_eq!(styled_lexer[left_names[1]].token_type, "enumMember");

    let malformed = cache.inspect_description("pyglot-grammar", "axiom Grammar\nGrammar = IDENT |");
    assert!(!malformed.accepted);
    assert!(!malformed.lexical_tokens.is_empty());
}
