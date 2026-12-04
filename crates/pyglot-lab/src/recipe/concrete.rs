//! A deliberately narrow JSON concrete-pattern experiment.
//!
//! The experiment accepts only an object member with two typed holes or a whole
//! `Members` list hole. It parses this tiny pattern grammar directly and lowers
//! it to ordinary schema-checked Pyglot queries; it never substitutes placeholder
//! text into a target-language program or adds syntax to the public query language.

use pyglot::structural::{QueryMatch, StructuralDocument};

use super::{validate_id, RecipeError};

const MAX_PATTERN_BYTES: usize = 16 * 1024;
const MAX_LIST_ITEMS: usize = 8;
const INTERNAL_LITERAL_CAPTURE: &str = "__pyglot_pattern_literal_key";

pub(super) struct CompiledPattern {
    pub query: String,
    pub capture_occurrences: Vec<String>,
    pub post_filter: PostFilter,
}

pub(super) enum PostFilter {
    None,
    LiteralString {
        capture: String,
        expected: String,
    },
    WholeMembersList {
        capture: String,
        min: usize,
        max: usize,
    },
}

impl PostFilter {
    pub fn filter_matches(
        &self,
        document: &StructuralDocument,
        matches: Vec<QueryMatch>,
    ) -> Result<Vec<QueryMatch>, RecipeError> {
        let mut accepted = Vec::new();
        for mut matched in matches {
            match self {
                Self::None => accepted.push(matched),
                Self::LiteralString { capture, expected } => {
                    let node = unique_capture(&matched, capture)?;
                    let Some(text) = document.text(node) else {
                        return Err(RecipeError::new(
                            "recipe_pattern_evaluation",
                            format!(
                                "literal-pattern capture {capture:?} has no checked source text"
                            ),
                        ));
                    };
                    let decoded: String = serde_json::from_str(text).map_err(|error| {
                        RecipeError::new(
                            "recipe_pattern_evaluation",
                            format!("captured JSON string could not be decoded: {error}"),
                        )
                    })?;
                    if &decoded == expected {
                        // The query needs a private binding to test literal spelling, but
                        // it is pattern machinery, not a user-visible capture label.
                        matched.captures.retain(|(name, _)| name != capture);
                        accepted.push(matched);
                    }
                }
                Self::WholeMembersList { capture, min, max } => {
                    let node = unique_capture(&matched, capture)?;
                    let count = member_count(document, node)?;
                    if (*min..=*max).contains(&count) {
                        accepted.push(matched);
                    }
                }
            }
        }
        Ok(accepted)
    }
}

fn unique_capture(matched: &QueryMatch, name: &str) -> Result<usize, RecipeError> {
    let mut ids = matched
        .captures
        .iter()
        .filter_map(|(capture, node)| (capture == name).then_some(*node));
    let Some(node) = ids.next() else {
        return Err(RecipeError::new(
            "recipe_pattern_evaluation",
            format!("compiled pattern lost its {name:?} hole binding"),
        ));
    };
    if ids.next().is_some() {
        return Err(RecipeError::new(
            "recipe_pattern_evaluation",
            format!("compiled pattern made {name:?} ambiguous"),
        ));
    }
    Ok(node)
}

fn member_count(document: &StructuralDocument, list_node: usize) -> Result<usize, RecipeError> {
    let tree = document.tree();
    if tree.kind(list_node) != Some("Members") || tree.is_terminal(list_node) != Some(false) {
        return Err(RecipeError::new(
            "recipe_pattern_evaluation",
            "whole-list hole did not bind the checked Members component",
        ));
    }
    let children = tree.child_ids(list_node).ok_or_else(|| {
        RecipeError::new(
            "recipe_pattern_evaluation",
            "whole-list hole has an invalid child range",
        )
    })?;
    if children.is_empty() {
        return Err(RecipeError::new(
            "recipe_pattern_evaluation",
            "the JSON Members grammar component cannot be empty",
        ));
    }

    // This bounded pattern treats Members as one grammar-owned list, not as a
    // greedily selected child subsequence. Checking the authored Member/COMMA
    // alternation makes the declared cardinality refer to actual list elements.
    let mut expecting_member = true;
    let mut count = 0;
    for child in children {
        let expected = if expecting_member { "Member" } else { "COMMA" };
        let expected_terminal = !expecting_member;
        if tree.kind(*child) != Some(expected)
            || tree.is_terminal(*child) != Some(expected_terminal)
        {
            return Err(RecipeError::new(
                "recipe_pattern_evaluation",
                format!("Members child sequence violated the expected Member/COMMA alternation at {expected}"),
            ));
        }
        if expecting_member {
            count += 1;
        }
        expecting_member = !expecting_member;
    }
    if expecting_member {
        return Err(RecipeError::new(
            "recipe_pattern_evaluation",
            "Members child sequence ended after a separator",
        ));
    }
    Ok(count)
}

pub(super) fn compile(pattern: &str) -> Result<CompiledPattern, RecipeError> {
    if pattern.len() > MAX_PATTERN_BYTES {
        return Err(RecipeError::new(
            "recipe_limit",
            format!("concrete pattern exceeds the {MAX_PATTERN_BYTES}-byte limit"),
        ));
    }
    let mut cursor = Cursor::new(pattern);
    cursor.skip_whitespace();
    cursor.expect("{")?;
    cursor.skip_whitespace();

    let compiled = if cursor.peek() == Some(b'"') {
        let key = parse_key(&mut cursor)?;
        cursor.skip_whitespace();
        cursor.expect(":")?;
        cursor.skip_whitespace();
        let value_name = parse_value_hole(&mut cursor)?;
        cursor.skip_whitespace();
        cursor.expect("}")?;
        cursor.skip_whitespace();
        cursor.finish()?;

        let (key_capture, mut capture_occurrences, post_filter) = match key {
            KeyPattern::Hole(name) => (name.clone(), vec![name], PostFilter::None),
            KeyPattern::Literal(expected) => {
                if value_name == INTERNAL_LITERAL_CAPTURE {
                    return Err(RecipeError::new(
                        "recipe_pattern_unsupported",
                        "the literal key's private capture label collides with the value hole",
                    ));
                }
                (
                    INTERNAL_LITERAL_CAPTURE.to_owned(),
                    Vec::new(),
                    PostFilter::LiteralString {
                        capture: INTERNAL_LITERAL_CAPTURE.to_owned(),
                        expected,
                    },
                )
            }
        };
        capture_occurrences.push(value_name.clone());
        CompiledPattern {
            query: format!(
                "(component:Object (component:Members (component:Member (terminal:STRING) @{key_capture} (component:Value) @{value_name})))"
            ),
            capture_occurrences,
            post_filter,
        }
    } else {
        let (capture, min, max) = parse_members_hole(&mut cursor)?;
        cursor.skip_whitespace();
        cursor.expect("}")?;
        cursor.skip_whitespace();
        cursor.finish()?;
        CompiledPattern {
            query: format!("(component:Object (component:Members) @{capture})"),
            capture_occurrences: vec![capture.clone()],
            post_filter: PostFilter::WholeMembersList { capture, min, max },
        }
    };

    for name in &compiled.capture_occurrences {
        validate_id(name, "pattern hole name")?;
    }
    Ok(compiled)
}

#[derive(Debug)]
enum KeyPattern {
    Hole(String),
    Literal(String),
}

fn parse_key(cursor: &mut Cursor<'_>) -> Result<KeyPattern, RecipeError> {
    let (token, decoded) = cursor.json_string()?;
    if let Some(marker) = decoded
        .strip_prefix("${")
        .and_then(|value| value.strip_suffix('}'))
    {
        let (name, category, node_kind) = parse_typed_marker(marker)?;
        if category != "terminal" || node_kind != "STRING" {
            return Err(RecipeError::new(
                "recipe_pattern_unsupported",
                "a JSON object-key hole must be typed as terminal:STRING",
            ));
        }
        // Requiring the canonical marker spelling prevents JSON escapes from
        // being interpreted as hidden pattern syntax inside a string literal.
        if token != format!("\"${{{name}:terminal:STRING}}\"") {
            return Err(RecipeError::new(
                "recipe_pattern_syntax",
                "typed key markers must use their canonical unescaped spelling",
            ));
        }
        Ok(KeyPattern::Hole(name))
    } else if let Some(literal) = decoded
        .strip_prefix("$${")
        .and_then(|value| value.strip_suffix('}'))
    {
        let expected = format!("${{{literal}}}");
        Ok(KeyPattern::Literal(expected))
    } else {
        Ok(KeyPattern::Literal(decoded))
    }
}

fn parse_value_hole(cursor: &mut Cursor<'_>) -> Result<String, RecipeError> {
    let marker = cursor.marker()?;
    let (name, category, node_kind) = parse_typed_marker(marker)?;
    if category != "component" || node_kind != "Value" {
        return Err(RecipeError::new(
            "recipe_pattern_unsupported",
            "a JSON member-value hole must be typed as component:Value",
        ));
    }
    Ok(name)
}

fn parse_members_hole(cursor: &mut Cursor<'_>) -> Result<(String, usize, usize), RecipeError> {
    let marker = cursor.marker()?;
    let (name, kind) = marker.split_once(':').ok_or_else(|| {
        RecipeError::new(
            "recipe_pattern_syntax",
            "list hole must have a name and type",
        )
    })?;
    let cardinality = kind
        .strip_prefix("component:Members[")
        .and_then(|value| value.strip_suffix(']'))
        .ok_or_else(|| {
            RecipeError::new(
                "recipe_pattern_unsupported",
                "the list hole must target the whole component:Members field",
            )
        })?;
    let (min, max) = cardinality.split_once("..").ok_or_else(|| {
        RecipeError::new(
            "recipe_pattern_syntax",
            "list-hole cardinality must use inclusive min..max bounds",
        )
    })?;
    let min = min.parse::<usize>().map_err(|_| {
        RecipeError::new(
            "recipe_pattern_syntax",
            "list-hole minimum must be an integer",
        )
    })?;
    let max = max.parse::<usize>().map_err(|_| {
        RecipeError::new(
            "recipe_pattern_syntax",
            "list-hole maximum must be an integer",
        )
    })?;
    validate_id(name, "pattern hole name")?;
    if min == 0 || min > max || max > MAX_LIST_ITEMS {
        return Err(RecipeError::new(
            "recipe_pattern_unsupported",
            format!("whole Members hole requires 1 <= min <= max <= {MAX_LIST_ITEMS}"),
        ));
    }
    Ok((name.to_owned(), min, max))
}

fn parse_typed_marker(marker: &str) -> Result<(String, &str, &str), RecipeError> {
    let mut fields = marker.split(':');
    let name = fields.next().unwrap_or_default();
    let category = fields.next().unwrap_or_default();
    let node_kind = fields.next().unwrap_or_default();
    if name.is_empty() || category.is_empty() || node_kind.is_empty() || fields.next().is_some() {
        return Err(RecipeError::new(
            "recipe_pattern_syntax",
            "typed hole must be ${name:component:Kind} or ${name:terminal:Kind}",
        ));
    }
    validate_id(name, "pattern hole name")?;
    Ok((name.to_owned(), category, node_kind))
}

struct Cursor<'a> {
    source: &'a str,
    byte: usize,
}

impl<'a> Cursor<'a> {
    fn new(source: &'a str) -> Self {
        Self { source, byte: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.source.as_bytes().get(self.byte).copied()
    }

    fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
            self.byte += 1;
        }
    }

    fn expect(&mut self, literal: &str) -> Result<(), RecipeError> {
        if self.source[self.byte..].starts_with(literal) {
            self.byte += literal.len();
            Ok(())
        } else {
            Err(RecipeError::new(
                "recipe_pattern_syntax",
                format!("expected {literal:?} at pattern byte {}", self.byte),
            ))
        }
    }

    fn marker(&mut self) -> Result<&'a str, RecipeError> {
        self.expect("${")?;
        let start = self.byte;
        let tail = &self.source[start..];
        let end = tail.find('}').ok_or_else(|| {
            RecipeError::new(
                "recipe_pattern_syntax",
                "typed hole is missing its closing brace",
            )
        })?;
        let marker = &tail[..end];
        self.byte = start + end + 1;
        Ok(marker)
    }

    fn json_string(&mut self) -> Result<(&'a str, String), RecipeError> {
        let start = self.byte;
        if self.peek() != Some(b'"') {
            return Err(RecipeError::new(
                "recipe_pattern_syntax",
                format!("expected JSON string at pattern byte {}", self.byte),
            ));
        }
        self.byte += 1;
        let mut escaped = false;
        while let Some(byte) = self.peek() {
            self.byte += 1;
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                let token = &self.source[start..self.byte];
                let decoded = serde_json::from_str::<String>(token).map_err(|error| {
                    RecipeError::new(
                        "recipe_pattern_syntax",
                        format!("invalid JSON string in concrete pattern: {error}"),
                    )
                })?;
                return Ok((token, decoded));
            }
        }
        Err(RecipeError::new(
            "recipe_pattern_syntax",
            "unterminated JSON string in concrete pattern",
        ))
    }

    fn finish(&self) -> Result<(), RecipeError> {
        if self.byte == self.source.len() {
            Ok(())
        } else {
            Err(RecipeError::new(
                "recipe_pattern_unsupported",
                format!("unsupported concrete-pattern syntax at byte {}", self.byte),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{compile, PostFilter};

    #[test]
    fn typed_member_holes_lower_to_existing_query_without_identifier_substitution() {
        let pattern = compile("{ \"${key:terminal:STRING}\" : ${value:component:Value} }").unwrap();
        assert_eq!(
            pattern.query,
            "(component:Object (component:Members (component:Member (terminal:STRING) @key (component:Value) @value)))"
        );
        assert_eq!(pattern.capture_occurrences, ["key", "value"]);
        assert!(matches!(pattern.post_filter, PostFilter::None));
    }

    #[test]
    fn repeated_hole_labels_group_capture_occurrences_without_equality() {
        let pattern = compile("{ \"${same:terminal:STRING}\": ${same:component:Value} }").unwrap();
        assert_eq!(pattern.capture_occurrences, ["same", "same"]);
        assert_eq!(pattern.query.matches("@same").count(), 2);
    }

    #[test]
    fn whole_list_hole_requires_explicit_bounded_cardinality() {
        let pattern = compile("{ ${members:component:Members[1..8]} }").unwrap();
        assert_eq!(
            pattern.query,
            "(component:Object (component:Members) @members)"
        );
        assert_eq!(pattern.capture_occurrences, ["members"]);
        assert!(matches!(
            pattern.post_filter,
            PostFilter::WholeMembersList {
                capture,
                min: 1,
                max: 8
            } if capture == "members"
        ));
        assert!(compile("{ ${members:component:Members[0..8]} }").is_err());
        assert!(compile("{ ${members:component:Members[1..9]} }").is_err());
    }

    #[test]
    fn literal_dollar_key_is_not_a_hole_and_marker_can_be_escaped() {
        let literal = compile("{ \"$$\" : ${value:component:Value} }").unwrap();
        assert!(matches!(
            literal.post_filter,
            PostFilter::LiteralString { expected, .. } if expected == "$$"
        ));
        let escaped_marker =
            compile("{ \"$${key:terminal:STRING}\" : ${value:component:Value} }").unwrap();
        assert!(matches!(
            escaped_marker.post_filter,
            PostFilter::LiteralString { expected, .. } if expected == "${key:terminal:STRING}"
        ));
    }

    #[test]
    fn unsupported_shapes_and_untyped_markers_are_rejected() {
        assert!(compile("{ \"key\": ${value:component:Value} }").is_ok());
        assert!(compile("{ ${value:component:Value} }").is_err());
        assert!(compile("{ \"${key:component:Value}\": ${value:component:Value} }").is_err());
        assert!(compile("{ \"${key:terminal:STRING}\": ${value:Expression} }").is_err());
        assert!(compile(
            "{ \"${key:terminal:STRING}\": ${value:component:Value}, \"x\": ${v:component:Value} }"
        )
        .is_err());
    }
}
