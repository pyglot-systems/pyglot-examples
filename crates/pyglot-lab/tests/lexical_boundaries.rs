//! Boundary evidence for the authored lexical rules in this crate's grammars.
//!
//! Each test scans an input through the same route the applications use —
//! `lexer_source::parse` → `GlobalScannerPlan::build_default` → `GlobalScanner` — and pins the
//! emitted `(rule, span)` stream together with why the scanner stopped. These are the boundaries
//! a notation migration must not move: a count is exact, a class holds only the members it
//! lists, and an input a rule cannot match stays unmatched instead of silently producing a
//! shorter token. The differential that authorizes a migration compares the retained raw spelling
//! against the native one across a corpus; these tests keep the discriminating boundaries
//! executable in the repository afterwards, so a later notation change cannot quietly move one.

use pyglot::lexer::spec::LexicalSpec;
use pyglot::lexer::{GlobalScanner, GlobalScannerPlan};
use pyglot::pilot::types::{NoTokenCause, TokenSource};

const JSON_LEXER: &str = include_str!("../grammars/json.lex");

/// The emitted tokens as `RULE start..end` in source order, plus a label for where the scanner
/// stopped: `complete@N` at end of input, `stopped@N:…` with the cause otherwise. Spans are byte
/// offsets into the untouched input, which is what makes an exact-width escape visible and keeps
/// a multi-byte scalar distinguishable from the bytes that encode it.
fn scan(lexer: &str, text: &str) -> (Vec<String>, String) {
    let spec: LexicalSpec = pyglot::syntax::lexer::parse(lexer).expect("lexer source parses");
    let plan = GlobalScannerPlan::build_default(&spec).expect("scanner plan builds");
    let mut scanner = GlobalScanner::new(text, &plan);
    let mut tokens: Vec<String> = Vec::new();
    loop {
        if scanner.peek().is_none() {
            let stop = match scanner.no_token_cause() {
                NoTokenCause::EndOfInput => format!("complete@{}", scanner.offset()),
                cause => format!("stopped@{}:{cause:?}", scanner.offset()),
            };
            return (tokens, stop);
        }
        let rule = scanner
            .current_rule()
            .and_then(|id| spec.rule(id))
            .and_then(|rule| rule.provenance.clone())
            .unwrap_or_else(|| "<unnamed>".to_string());
        let span = scanner.token_span().expect("a peeked token has a span");
        tokens.push(format!("{rule} {}..{}", span.start, span.end));
        scanner.bump();
    }
}

/// The whole input as a single `STRING` token. The string rules are all-or-nothing: a body the
/// language rejects yields no token at all rather than a prefix ending at the last scalar that
/// happened to fit, which is why the rejected cases below assert emptiness instead of a span.
fn one_string(text: &str) -> (Vec<String>, String) {
    (
        vec![format!("STRING 0..{}", text.len())],
        format!("complete@{}", text.len()),
    )
}

#[test]
fn json_string_takes_exactly_four_hex_digits_and_no_other_width() {
    // The `u` escape is `\` `u` plus four hex digits, and the width is part of JSON's own
    // language: three digits is a malformed string, and five leaves a digit that the closing
    // quote cannot cover, so neither is a string token at all.
    assert_eq!(scan(JSON_LEXER, "\"\\u0041\""), one_string("\"\\u0041\""));
    assert_eq!(scan(JSON_LEXER, "\"\\u00AB\""), one_string("\"\\u00AB\""));
    // A fifth hex digit is not a malformed escape: `\u0041` is the escape and `2` is an
    // ordinary body scalar, so the input is one string again rather than a rejected one.
    assert_eq!(scan(JSON_LEXER, "\"\\u00412\""), one_string("\"\\u00412\""));
    for malformed in [r#""\u004""#, r#""\u00ZZ""#, r#""\u""#] {
        let (tokens, stop) = scan(JSON_LEXER, malformed);
        assert!(tokens.is_empty(), "{malformed} scanned as {tokens:?}");
        assert!(
            stop.starts_with("stopped@"),
            "{malformed} completed at {stop}"
        );
    }
}

#[test]
fn json_string_escapes_are_the_members_listed_and_not_the_languages_escapes() {
    // JSON's own escape letters, and an escaped backslash, all inside one string token.
    for accepted in [
        r#""\"""#,
        r#""\/""#,
        r#""\b\f\n\r\t""#,
        r#""a\\b""#,
        "\"a b\"",
    ] {
        assert_eq!(
            scan(JSON_LEXER, accepted),
            one_string(accepted),
            "{accepted}"
        );
    }
    // A backslash carrying anything outside that member list is not a string, even where the
    // lexical language would understand the escape as written in a rule: `\v` is an escape one
    // can author, and it is not a JSON escape, so the input stays unmatched rather than being
    // read as a bare `v`.
    for rejected in [r#""\q""#, r#""\v""#, r#""\ ""#, r#""\x41""#] {
        let (tokens, stop) = scan(JSON_LEXER, rejected);
        assert!(tokens.is_empty(), "{rejected} scanned as {tokens:?}");
        assert!(
            stop.starts_with("stopped@"),
            "{rejected} completed at {stop}"
        );
    }
}

#[test]
fn json_string_body_excludes_c0_without_inheriting_regex_class_ranges() {
    // The body is an enumerated class: U+0000 through U+001F are excluded and nothing else is, so
    // DEL (U+007F) and NEL (U+0085) are ordinary body scalars. Those two are the members a
    // spelling that borrows regex shorthand classes would silently move, and the byte spans show
    // the scanner is counting bytes while the class counts scalars.
    assert_eq!(scan(JSON_LEXER, "\"a\u{7f}b\""), one_string("\"a\u{7f}b\""));
    assert_eq!(scan(JSON_LEXER, "\"a\u{85}b\""), one_string("\"a\u{85}b\""));
    for rejected in ["\"a\u{0}b\"", "\"a\u{1f}b\"", "\"abc"] {
        let (tokens, stop) = scan(JSON_LEXER, rejected);
        assert!(tokens.is_empty(), "{rejected:?} scanned as {tokens:?}");
        assert!(
            stop.starts_with("stopped@"),
            "{rejected:?} completed at {stop}"
        );
    }
}
