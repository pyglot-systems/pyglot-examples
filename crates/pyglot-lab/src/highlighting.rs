//! Declarative mapping from generated scanner terminals and parser component paths to editor token styles.
//!
//! This layer consumes source-backed observations rather than changing the authored grammar language.
//! Structural rules use a component-path suffix, the strongest occurrence context exposed by the
//! parser observer, and the first matching rule wins. That is intentionally smaller than a general
//! query language until more real editor use cases justify richer selectors.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::analysis::{ByteSpan, TokenView};

/// Language-specific style map; it is presentation data and does not invalidate generated plans.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct HighlightConfiguration {
    /// Fallback semantic token type for terminals without a mapping.
    pub default_type: String,
    /// Map authored scanner terminal names to standard/custom LSP token types.
    pub terminal_types: BTreeMap<String, String>,
    /// Optional Neovim highlight-group overrides for lexical terminal styles.
    pub terminal_groups: BTreeMap<String, String>,
    /// Ordered structural selectors; the first matching rule overrides the lexical token type.
    pub structural_rules: Vec<StructuralHighlightRule>,
}

impl Default for HighlightConfiguration {
    fn default() -> Self {
        Self {
            default_type: "variable".into(),
            terminal_types: BTreeMap::new(),
            terminal_groups: BTreeMap::new(),
            structural_rules: Vec::new(),
        }
    }
}

/// A structural selector keyed by terminal and the suffix of its observed component ancestry.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StructuralHighlightRule {
    /// Exact authored terminal name to select.
    pub terminal: String,
    /// Required trailing component names, nearest parent last; an empty path matches any context.
    pub component_path_suffix: Vec<String>,
    /// LSP semantic token type for matching occurrences.
    pub token_type: String,
    /// Optional Neovim highlight group; LSP clients use `token_type` instead.
    pub group: Option<String>,
    /// Optional semantic-token modifier for clients that recognize it.
    pub modifier: Option<String>,
}

/// Effective style for one full-scanner token, optionally overridden by parser context.
#[derive(Clone, Debug, Serialize)]
pub struct HighlightToken {
    /// Authored scanner terminal name.
    pub terminal: String,
    /// Source byte range supplied by the scanner.
    pub span: Option<ByteSpan>,
    /// Lexical style before any structural rule applies.
    pub lexical_type: String,
    /// Effective semantic token type after structural matching.
    pub token_type: String,
    /// Neovim group for the native adapter; LSP clients derive groups from `token_type`.
    pub group: String,
    /// Optional LSP semantic-token modifier from the selected structural rule.
    pub modifier: Option<String>,
    /// Observed component ancestry, root to immediate parent.
    pub component_path: Vec<String>,
    /// Whether a structural rule selected this token.
    pub structural: bool,
}

impl HighlightConfiguration {
    /// Return the deterministic union of token types referenced by this mapping.
    pub fn token_types(&self) -> Vec<String> {
        let mut types = BTreeSet::from([self.default_type.clone()]);
        types.extend(self.terminal_types.values().cloned());
        types.extend(
            self.structural_rules
                .iter()
                .map(|rule| rule.token_type.clone()),
        );
        types.into_iter().collect()
    }

    /// Return the deterministic modifier names referenced by structural rules.
    pub fn token_modifiers(&self) -> Vec<String> {
        self.structural_rules
            .iter()
            .filter_map(|rule| rule.modifier.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

/// Apply lexical mappings and first-match component-path rules to a full scanner token stream.
pub fn apply_highlights(
    tokens: &[TokenView],
    configuration: &HighlightConfiguration,
) -> Vec<HighlightToken> {
    let highlights = tokens
        .iter()
        .map(|token| {
            let lexical_type = configuration
                .terminal_types
                .get(&token.terminal)
                .cloned()
                .unwrap_or_else(|| configuration.default_type.clone());
            let selected_rule = configuration.structural_rules.iter().find(|rule| {
                rule.terminal == token.terminal
                    && token.component_path.len() >= rule.component_path_suffix.len()
                    && token.component_path.ends_with(&rule.component_path_suffix)
            });
            let token_type = selected_rule
                .map(|rule| rule.token_type.clone())
                .unwrap_or_else(|| lexical_type.clone());
            let group = selected_rule
                .and_then(|rule| rule.group.clone())
                .or_else(|| {
                    (token_type == lexical_type)
                        .then(|| configuration.terminal_groups.get(&token.terminal).cloned())
                        .flatten()
                })
                .unwrap_or_else(|| format!("@lsp.type.{token_type}"));
            HighlightToken {
                terminal: token.terminal.clone(),
                span: token.span,
                lexical_type,
                token_type,
                group,
                modifier: selected_rule.and_then(|rule| rule.modifier.clone()),
                component_path: token.component_path.clone(),
                structural: selected_rule.is_some(),
            }
        })
        .collect::<Vec<_>>();
    let mut expanded = Vec::with_capacity(highlights.len());
    for (token, highlight) in tokens.iter().zip(highlights) {
        let Some(span) = token.span.filter(|_| token.terminal == "REGEX") else {
            expanded.push(highlight);
            continue;
        };
        let segments = regex_structure(&token.lexeme, span.start);
        if segments.is_empty() {
            expanded.push(highlight);
            continue;
        }
        expanded.extend(segments.into_iter().map(|(segment_span, is_operator)| {
            let mut segment = highlight.clone();
            segment.span = Some(segment_span);
            segment.lexical_type = "regexp".into();
            segment.token_type = if is_operator { "operator" } else { "regexp" }.into();
            segment.group = format!("@lsp.type.{}", segment.token_type);
            segment.modifier = None;
            segment.structural = false;
            segment
        }));
    }
    expanded
}

/// Split one complete slash-delimited scanner regex into source-backed atoms and operators.
///
/// This is deliberately an editor-tolerant structural scanner, not a regex engine or validator:
/// generated scanner plans remain authoritative for validity. A total structural pass keeps useful
/// coloring during edits where the regex parser would reject the entire unfinished pattern. We
/// reject the tempting simplification of coloring regex delimiters alone because escaped syntax and
/// character-class contents would then be confused with grouping, alternation, and quantifiers.
fn regex_structure(source: &str, base: usize) -> Vec<(ByteSpan, bool)> {
    if !source.starts_with('/') || !source.ends_with('/') || source.len() < 2 {
        return Vec::new();
    }
    let body = &source[1..source.len() - 1];
    let mut segments = vec![(
        ByteSpan {
            start: base,
            end: base + 1,
        },
        true,
    )];
    let bytes = body.as_bytes();
    let mut index = 0usize;
    while index < body.len() {
        let start = index;
        let byte = bytes[index];
        // Escapes consume their following scalar as one atom, so escaped operators stay literal.
        if byte == b'\\' {
            index = escaped_end(body, index);
            segments.push((
                ByteSpan {
                    start: base + 1 + start,
                    end: base + 1 + index,
                },
                false,
            ));
        } else if byte == b'[' {
            // A class is one lexical region; only its own unescaped range hyphens become operators.
            let (class_end, closed) = scan_character_class(body, index);
            index = class_end;
            for (relative, operator) in class_segments(&body[start..index], closed) {
                segments.push((
                    ByteSpan {
                        start: base + 1 + start + relative.0,
                        end: base + 1 + start + relative.1,
                    },
                    operator,
                ));
            }
        } else {
            let character = body[index..]
                .chars()
                .next()
                .expect("index is a UTF-8 boundary");
            index += character.len_utf8();
            let operator = matches!(byte, b'(' | b')' | b'|' | b'*' | b'+' | b'?' | b'^' | b'$');
            if byte == b'{' {
                if let Some(end) = quantifier_end(body, start) {
                    index = end;
                    segments.push((
                        ByteSpan {
                            start: base + 1 + start,
                            end: base + 1 + index,
                        },
                        true,
                    ));
                    continue;
                }
            }
            segments.push((
                ByteSpan {
                    start: base + 1 + start,
                    end: base + 1 + index,
                },
                operator,
            ));
        }
    }
    segments.push((
        ByteSpan {
            start: base + source.len() - 1,
            end: base + source.len(),
        },
        true,
    ));
    segments
}

fn escaped_end(source: &str, start: usize) -> usize {
    let next = start + 1;
    if next == source.len() {
        return next;
    }
    let escaped = source[next..]
        .chars()
        .next()
        .expect("a non-terminal escape has a following scalar");
    next + escaped.len_utf8()
}

fn scan_character_class(source: &str, start: usize) -> (usize, bool) {
    let bytes = source.as_bytes();
    let mut index = start + 1;
    if bytes.get(index) == Some(&b'^') {
        index += 1;
    }
    let mut first = true;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index = escaped_end(source, index),
            b']' if !first => return (index + 1, true),
            _ => {
                let character = source[index..]
                    .chars()
                    .next()
                    .expect("index is a UTF-8 boundary");
                index += character.len_utf8();
            }
        }
        first = false;
    }
    (bytes.len(), false)
}

fn class_segments(source: &str, closed: bool) -> Vec<((usize, usize), bool)> {
    if !closed || source.len() < 2 || !source.starts_with('[') || !source.ends_with(']') {
        return vec![((0, source.len()), false)];
    }
    let mut result = vec![((0, 1), true)];
    let bytes = source.as_bytes();
    let mut index = 1usize;
    let content_end = source.len() - 1;
    if bytes.get(index) == Some(&b'^') {
        result.push(((index, index + 1), true));
        index += 1;
    }
    let mut atoms = Vec::new();
    while index < content_end {
        let start = index;
        if bytes[index] == b'\\' {
            index = escaped_end(source, index).min(content_end);
        } else {
            let character = source[index..]
                .chars()
                .next()
                .expect("index is a UTF-8 boundary");
            index += character.len_utf8();
        }
        atoms.push((start, index));
    }
    for (atom_index, (start, end)) in atoms.iter().copied().enumerate() {
        let is_range =
            source.as_bytes()[start] == b'-' && atom_index > 0 && atom_index + 1 < atoms.len();
        result.push(((start, end), is_range));
    }
    result.push(((content_end, source.len()), true));
    result
}

fn quantifier_end(source: &str, start: usize) -> Option<usize> {
    let close = source[start..].find('}')? + start;
    let content = &source[start + 1..close];
    let mut parts = content.split(',');
    let first = parts.next()?;
    if first.is_empty() || !first.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if let Some(second) = parts.next() {
        if !second.bytes().all(|byte| byte.is_ascii_digit()) || parts.next().is_some() {
            return None;
        }
    }
    Some(close + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(path: &[&str], start: usize) -> TokenView {
        TokenView {
            terminal: "STRING".into(),
            lexeme: "\"x\"".into(),
            span: Some(ByteSpan {
                start,
                end: start + 3,
            }),
            component_path: path.iter().map(|name| (*name).into()).collect(),
        }
    }

    #[test]
    fn structural_path_distinguishes_same_terminal_roles() {
        let configuration = HighlightConfiguration {
            terminal_types: BTreeMap::from([("STRING".into(), "string".into())]),
            structural_rules: vec![StructuralHighlightRule {
                terminal: "STRING".into(),
                component_path_suffix: vec!["Member".into()],
                token_type: "property".into(),
                group: Some("@lsp.type.property".into()),
                modifier: Some("declaration".into()),
            }],
            ..HighlightConfiguration::default()
        };
        let tokens = [
            token(&["Value", "Object", "Member"], 1),
            token(&["Value", "Object", "Member", "Value"], 7),
        ];
        let highlights = apply_highlights(&tokens, &configuration);

        assert_eq!(highlights[0].lexical_type, "string");
        assert_eq!(highlights[0].token_type, "property");
        assert!(highlights[0].structural);
        assert_eq!(highlights[0].modifier.as_deref(), Some("declaration"));
        assert_eq!(highlights[1].token_type, "string");
        assert!(!highlights[1].structural);
    }

    #[test]
    fn regex_structure_styles_groups_ranges_escapes_and_quantifiers_without_overlapping() {
        let source = r"/^(?:ab|[A-Z_][a-z-]+)\\.(x{2,4})$/";
        let regex = TokenView {
            terminal: "REGEX".into(),
            lexeme: source.into(),
            span: Some(ByteSpan {
                start: 5,
                end: 5 + source.len(),
            }),
            component_path: Vec::new(),
        };
        let highlights = apply_highlights(&[regex], &HighlightConfiguration::default());
        let segments = highlights
            .iter()
            .map(|highlight| {
                let span = highlight.span.unwrap();
                (
                    &source[span.start - 5..span.end - 5],
                    highlight.token_type.as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert!(segments
            .iter()
            .any(|(text, kind)| *text == "-" && *kind == "operator"));
        assert!(segments
            .iter()
            .any(|(text, kind)| *text == r"\\" && *kind == "regexp"));
        assert!(segments
            .iter()
            .any(|(text, kind)| *text == "{2,4}" && *kind == "operator"));
        assert!(segments
            .iter()
            .any(|(text, kind)| *text == "|" && *kind == "operator"));
        assert!(segments
            .iter()
            .all(|(_, kind)| *kind == "operator" || *kind == "regexp"));
        let reconstructed = highlights
            .iter()
            .map(|highlight| {
                let span = highlight.span.unwrap();
                &source[span.start - 5..span.end - 5]
            })
            .collect::<String>();
        assert_eq!(reconstructed, source);
        assert!(highlights
            .windows(2)
            .all(|pair| { pair[0].span.unwrap().end == pair[1].span.unwrap().start }));
    }

    #[test]
    fn structurally_scanned_complete_patterns_are_accepted_by_the_shared_regex_compiler() {
        use crate::analysis::DefinitionCache;

        let grammar = "axiom Start\nterminal TOKEN\nStart = TOKEN\n";
        let patterns = [
            r"(ab|cd)+",
            r"\d{2,4}\.\w+",
            r"[A-Z_-][a-z]+",
            r"\p{Greek}+",
            r"a{2,}",
        ];
        for pattern in patterns {
            let lexer = format!("TokenRule = /{pattern}/ -> TOKEN\n");
            let mut cache = DefinitionCache::default();
            let compiled = cache.configure("regex-golden", grammar, &lexer);
            assert!(
                compiled.ready,
                "shared regex compiler rejected {pattern:?}: {compiled:?}"
            );

            let source = format!("/{pattern}/");
            let segments = regex_structure(&source, 11);
            assert!(
                !segments.is_empty(),
                "scanner produced no structure for {pattern:?}"
            );
            let reconstructed = segments
                .iter()
                .map(|(span, _)| &source[span.start - 11..span.end - 11])
                .collect::<String>();
            assert_eq!(reconstructed, source, "scanner lost source for {pattern:?}");
            assert!(segments
                .windows(2)
                .all(|pair| pair[0].0.end == pair[1].0.start));
        }
    }

    #[test]
    fn incomplete_regex_keeps_tolerant_structure_without_claiming_validity() {
        let source = "/(?:[A-Z_/";
        let segments = regex_structure(source, 0);
        assert!(!segments.is_empty());
        assert_eq!(segments.first().unwrap().0.start, 0);
        assert_eq!(segments.last().unwrap().0.end, source.len());
        assert!(segments
            .windows(2)
            .all(|pair| pair[0].0.end == pair[1].0.start));

        let escaped_close = r"/[a\]/";
        let escaped_segments = regex_structure(escaped_close, 0);
        assert!(escaped_segments.iter().any(|(span, operator)| {
            !operator && &escaped_close[span.start..span.end] == r"[a\]"
        }));
    }

    #[test]
    fn escaped_unicode_scalars_keep_all_source_spans_on_utf8_boundaries() {
        for source in [r"/\λ/", r"/[\λ]/"] {
            let segments = regex_structure(source, 7);
            let reconstructed = segments
                .iter()
                .map(|(span, _)| &source[span.start - 7..span.end - 7])
                .collect::<String>();
            assert_eq!(reconstructed, source);
            assert!(segments
                .iter()
                .all(|(span, _)| { source.get(span.start - 7..span.end - 7).is_some() }));
        }
    }

    #[test]
    fn regex_delimiters_inside_strings_or_comments_are_not_reinterpreted() {
        let text = TokenView {
            terminal: "STRING".into(),
            lexeme: r#""[()]/*""#.into(),
            span: Some(ByteSpan { start: 0, end: 7 }),
            component_path: Vec::new(),
        };
        let highlights = apply_highlights(&[text], &HighlightConfiguration::default());
        assert_eq!(highlights.len(), 1);
        assert_eq!(highlights[0].token_type, "variable");
    }

    #[test]
    fn mapping_legend_is_stable_and_includes_custom_roles() {
        let configuration = HighlightConfiguration {
            terminal_types: BTreeMap::from([("ZED".into(), "type".into())]),
            structural_rules: vec![StructuralHighlightRule {
                terminal: "NAME".into(),
                component_path_suffix: vec!["Parameter".into()],
                token_type: "parameter".into(),
                group: None,
                modifier: Some("readonly".into()),
            }],
            ..HighlightConfiguration::default()
        };
        assert_eq!(
            configuration.token_types(),
            vec!["parameter", "type", "variable"]
        );
        assert_eq!(configuration.token_modifiers(), vec!["readonly"]);
    }
}
