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
    tokens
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
        .collect()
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
