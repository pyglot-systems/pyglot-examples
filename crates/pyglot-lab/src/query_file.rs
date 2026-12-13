//! The one explicit adapter between query-file bytes and the exact query text consumers compile.
//!
//! The query language has two source modes, and the mode is chosen by the caller — never inferred
//! from bytes or from a file extension:
//!
//! * Inline mode (`--query EXPR`, recipe-embedded queries, raw-syntax editor buffers) keeps exact
//!   bytes: `#` is an ordinary name character and the strict compiler sees every byte verbatim.
//! * File mode (`--query-file`, and any file-based recipe or editor source) goes through this
//!   adapter: `#` line comments are stripped to their terminating line ending, and the strict
//!   compiler receives the stripped text.
//!
//! The strip is lossy on purpose — a comment is not query syntax — so the adapter keeps the
//! coordinates a consumer still needs: comment spans in original-file bytes, and a piecewise
//! mapping between stripped-text offsets and original-file offsets. Coordinates stay real UTF-8
//! byte spans. A length-preserving mask was rejected: the 16 KiB query limit must apply to the
//! stripped text the compiler actually receives, so a mask would either lie about lengths or move
//! the limit; the piecewise map keeps every retained byte's true offset in both spaces.
//!
//! Line endings survive byte-for-byte: CR, LF and CRLF each terminate a comment and are retained.
//! Multi-byte spellings keep their exact bytes, and a comment at end-of-file without a line
//! ending is stripped with an end-of-file comment span.
//!
//! The file dialect is deliberately not inline-equivalent: `(#) ` and `(X) @#` are valid inline
//! (where `#` is an ordinary name character) but not file-equivalent (where `#` introduces a
//! comment). Both divergences are pinned by tests. The raw-syntax analyzer keeps `#` as an
//! ordinary name character even in the file-dialect consumer path; comments are adapted out of
//! the source here, and [`QueryFileSource::comment_tokens`] bridges the recorded spans into the
//! editor token model instead of teaching the raw lexer about comments.
//!
//! Span conversion across the two coordinate spaces is intersection-based, never an endpoint
//! mapping ([`QueryFileSource::original_spans`]): each retained run intersected with the
//! requested stripped range translates with its own offset, so a removed comment becomes a gap
//! in the original coordinates instead of being absorbed into a widened span.
//!
//! Conversion is raw-byte. It preserves scalar alignment — a range whose endpoints sit on
//! character boundaries in one space converts to endpoints on character boundaries in the other —
//! and it never creates alignment. The adapter keeps byte-exact copy semantics; validating
//! boundaries before an editor projection is the consumer's job, and a consumer handed coordinates
//! it did not produce — an editor cursor converted from another encoding — refuses them rather
//! than widening them.

use std::ops::Range;

use crate::analysis::ByteSpan;
use crate::query_editor::{QueryToken, QueryTokenKind};

/// A query file adapted to the exact text the strict compiler must receive.
///
/// [`QueryFileSource::text`] is what consumers pass to `compile_query` and to the query editor:
/// comment bytes removed, everything else preserved byte-for-byte. The rest of the snapshot keeps
/// the original-file facts a consumer still needs for diagnostics and comment styling.
///
/// The fields are private and [`QueryFileSource::from_file_text`] is the only constructor, by
/// decision rather than caution. Every conversion below does unchecked arithmetic on the retained
/// runs — `original.start + (stripped - kept.start)` assumes each run holds the same bytes at
/// those two offsets and that the runs tile the stripped text with no gaps and no overlap, and the
/// boundary checks a consumer performs before showing a span are statements about
/// [`QueryFileSource::source`], which only the constructor guarantees is the string the map was
/// derived from. Public fields would let a consumer assemble a snapshot whose map describes some
/// other text, and that arithmetic then yields a debug-mode subtraction overflow, a wrapped offset
/// or a silently wrong position instead of a refusal. Making the invariant structural — true of
/// every live snapshot, not only of the ones this module built — is what removes the need to
/// validate a caller-supplied map before each unchecked computation.
///
/// The retained runs are not exposed even read-only: a coordinate question is answered by
/// `original_offset`, `stripped_offset`, `original_spans` or `original_anchor`, and
/// handing out the raw pieces would re-export the endpoint arithmetic this type exists to
/// prevent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryFileSource {
    /// Exact original-file text, kept so every exposed coordinate stays checkable: boundary
    /// validation before an editor projection, and the end-of-file anchor, both state facts about
    /// this string and nothing else.
    source: String,
    /// Exact query text after comment stripping; the only input the strict compiler may see.
    text: String,
    /// Comment regions in original-file byte coordinates, from `#` through the terminating line
    /// ending (exclusive) or end-of-file. Sorted and non-overlapping by construction.
    comments: Vec<ByteSpan>,
    /// Piecewise mapping between the two coordinate spaces: each retained run of bytes is one
    /// piece, `(original, stripped)`, sorted and non-overlapping in both spaces. Offsets inside
    /// a comment have no image in the other space.
    retained: Vec<(ByteSpan, ByteSpan)>,
}

impl QueryFileSource {
    /// The exact original-file text this snapshot was adapted from, byte for byte.
    ///
    /// Every original coordinate this type returns is an offset into this string, so this is also
    /// the only string a mapped span may be validated against (`str::is_char_boundary`) or sliced.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Exact query text after comment stripping.
    ///
    /// This is the only input the strict compiler may ever see: comment bytes are removed, every
    /// other byte is preserved, so a length limit or a match result computed here is a statement
    /// about the query the compiler actually receives.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Move the stripped text out of the snapshot, dropping the coordinate map with it.
    ///
    /// A consumer that only compiles or searches — a CLI reading `--query-file` — needs these
    /// bytes and no coordinate at all. Taking them by move avoids copying up to the full query
    /// bound, and leaves no snapshot behind whose offsets could still be handed to an editor
    /// against text that is no longer there to map.
    pub fn into_text(self) -> String {
        self.text
    }

    /// Comment regions in original-file byte coordinates, from `#` through the terminating line
    /// ending (exclusive) or end-of-file. Sorted and non-overlapping by construction.
    pub fn comments(&self) -> &[ByteSpan] {
        &self.comments
    }

    /// Adapt one query-file snapshot: strip `#` comments to their line endings and record the
    /// original-file coordinates of the removed regions. The mode is explicit — callers choose
    /// this adapter for file sources; nothing here inspects a query to decide where it came from.
    pub fn from_file_text(source: &str) -> Self {
        let mut text = String::with_capacity(source.len());
        let mut comments: Vec<ByteSpan> = Vec::new();
        let mut retained: Vec<(ByteSpan, ByteSpan)> = Vec::new();
        let mut in_comment = false;
        let mut comment_start = 0usize;
        // A retained run is a maximal stretch of bytes copied verbatim. Its original start and
        // its stripped start are recorded together so an interrupting comment can close the
        // piece without a second pass over the source.
        let mut run_original_start: Option<usize> = None;
        let mut run_stripped_start = 0usize;

        for (offset, character) in source.char_indices() {
            if in_comment {
                if matches!(character, '\r' | '\n') {
                    // The line ending closes the comment and is itself retained.
                    comments.push(ByteSpan {
                        start: comment_start,
                        end: offset,
                    });
                    in_comment = false;
                } else {
                    continue;
                }
            }
            if character == '#' {
                in_comment = true;
                comment_start = offset;
                if let Some(start) = run_original_start.take() {
                    retained.push((
                        ByteSpan { start, end: offset },
                        ByteSpan {
                            start: run_stripped_start,
                            end: text.len(),
                        },
                    ));
                }
                continue;
            }
            if run_original_start.is_none() {
                run_original_start = Some(offset);
                run_stripped_start = text.len();
            }
            text.push(character);
        }
        if in_comment {
            // End-of-file closes a comment without a line ending; the span ends at the file's end.
            comments.push(ByteSpan {
                start: comment_start,
                end: source.len(),
            });
        }
        if let Some(start) = run_original_start {
            retained.push((
                ByteSpan {
                    start,
                    end: source.len(),
                },
                ByteSpan {
                    start: run_stripped_start,
                    end: text.len(),
                },
            ));
        }
        Self {
            source: source.to_owned(),
            text,
            comments,
            retained,
        }
    }

    /// Original-file byte offset of a stripped-text offset, or `None` when the offset is past the
    /// text's end. Stripped end-of-text maps to the end of the last retained byte, which is not
    /// the file's end when the file ends inside a comment. An empty or comment-only file has no
    /// stripped text at all; `original_offset(0)` is `Some(0)` there by convention.
    ///
    /// This is a single-offset lookup. It does not convert spans: mapping both range endpoints and
    /// keeping the interval between them widens the span across any comment that starts or ends
    /// inside the range, so spans must go through [`QueryFileSource::original_spans`] instead.
    pub fn original_offset(&self, stripped: usize) -> Option<usize> {
        if stripped > self.text.len() {
            return None;
        }
        if self.text.is_empty() {
            return Some(0);
        }
        if stripped == self.text.len() {
            // End-of-text is the end of the last retained piece's ORIGINAL span. Destructuring
            // the pair the other way would return the stripped end instead — which equals
            // `text.len()` and silently maps end-of-text to identity whenever a comment sits
            // before the last retained run.
            return self.retained.last().map(|(original, _)| original.end);
        }
        self.retained
            .iter()
            .find(|(_, kept)| kept.start <= stripped && stripped < kept.end)
            .map(|(original, kept)| original.start + (stripped - kept.start))
    }

    /// Stripped-text byte offset of an original-file offset, or `None` when the offset lies
    /// inside a comment or past the last retained byte. Containment is half-open, so the file's
    /// end offset is never an image of any retained run; use [`QueryFileSource::text()`] length
    /// for the stripped end-of-text position.
    pub fn stripped_offset(&self, original: usize) -> Option<usize> {
        self.retained
            .iter()
            .find(|(original_span, _)| {
                original_span.start <= original && original < original_span.end
            })
            .map(|(original_span, kept)| kept.start + (original - original_span.start))
    }

    /// Convert a half-open stripped-text span `[start, end)` into the original-file byte spans
    /// it corresponds to — never into one span.
    ///
    /// Each retained run intersected with the requested range translates with that run's own
    /// offset, so removed comment regions become gaps in original coordinates rather than being
    /// absorbed: the endpoint image `original_offset(start)..original_offset(end)` is correct
    /// only while no comment starts or ends inside the range, and for `(A)# c\n` the stripped
    /// span `[2, 3)` endpoint-maps to `2..6`, swallowing the comment bytes `# c`, while the exact
    /// intersection is `[2, 3)`. The returned spans are sorted and disjoint, and their original
    /// bytes concatenated equal the requested stripped slice exactly.
    ///
    /// The conversion is explicitly raw-byte: it preserves scalar alignment and never creates it.
    /// Every retained run starts at a character boundary in both spaces and holds identical bytes
    /// there, so a range whose own endpoints sit on character boundaries of the stripped text
    /// converts to spans whose endpoints sit on character boundaries of the file. A range that is
    /// not character-aligned converts to a span that is not character-aligned either: for
    /// `"λ# c\n(Ω)"`, `[1, 2)` yields `[1, 2)`, which splits `λ`. Nothing here widens or snaps such
    /// a range, because the adapter's contract is byte-exact copy semantics. A consumer that shows
    /// a span in an editor, or that received coordinates it did not derive from this conversion,
    /// validates the boundaries itself (`str::is_char_boundary`) or refuses; widening is not an
    /// available answer, because the extra bytes are comment text the query never contained.
    ///
    /// A zero-width range converts to an empty list: a point has no bytes to copy, and a point at
    /// a removed comment has no single original position to report — the side read from the content
    /// before it and the side read from the content after it differ by exactly the comment's byte
    /// length. Inventing one image here would hide the only case where the choice matters, so
    /// the pair is reported by [`QueryFileSource::original_anchor`] instead; a point inside a
    /// retained run has one image and can also be read from
    /// [`QueryFileSource::original_offset`] directly. `None` is returned only for
    /// invalid input — `start > end`, or `end` past the stripped text's length. The empty and
    /// comment-only files accept `[0, 0)` by the same convention as
    /// [`QueryFileSource::original_offset`].
    pub fn original_spans(&self, stripped: Range<usize>) -> Option<Vec<ByteSpan>> {
        if stripped.start > stripped.end || stripped.end > self.text.len() {
            return None;
        }
        let converted = self
            .retained
            .iter()
            .filter_map(|(original, kept)| {
                let overlap = stripped.start.max(kept.start)..stripped.end.min(kept.end);
                if overlap.is_empty() {
                    return None;
                }
                let shift = original.start - kept.start;
                Some(ByteSpan {
                    start: overlap.start + shift,
                    end: overlap.end + shift,
                })
            })
            .collect();
        Some(converted)
    }

    /// Original-file position of one zero-width point in stripped coordinates, the companion of
    /// the empty-list answer [`QueryFileSource::original_spans`] gives for `p..p`.
    ///
    /// The pair makes the consumer's affinity explicit instead of inheriting a bias chosen inside
    /// the adapter. Each side is the original position of the point taken from one side of the
    /// stripped text:
    ///
    /// * `left` is where the point falls when read as the position *after* the preceding stripped
    ///   byte — the end of that byte's retained run, or `0` at the start of the text.
    /// * `right` is where the point falls when read as the position *of* the following stripped
    ///   byte — the start of its retained run, or the file's own length at end-of-text.
    ///
    /// The two are equal exactly when both sides are the same retained run, and there the anchor
    /// agrees with [`QueryFileSource::original_offset`]. They differ where a removed comment
    /// occupies the position itself, and only there: the pair's gap is then precisely the byte
    /// length of that comment, `left` is where it starts and `right` where it ends. A comment's
    /// terminating line ending is retained byte for byte (CR, LF, or both bytes of CRLF) as the
    /// start of the following run, so mid-file a comment is ambiguous only at its opening side; a
    /// comment with no preceding retained byte, or no following one, is ambiguous at that missing
    /// side too. Stripped coordinates cannot
    /// denote a position inside a comment, so those are all the ambiguous points, and
    /// `left <= right` holds always. Like span conversion, this is raw-byte: for a point on a
    /// character boundary both positions are character boundaries of
    /// [`QueryFileSource::source()`] (retained runs start and end at comment edges, which fall on
    /// boundaries because `#` is one byte), and an unaligned point yields unaligned positions.
    /// `None` marks a point past the stripped text's end, the same invalid input
    /// `original_offset` refuses.
    pub fn original_anchor(&self, stripped: usize) -> Option<QueryFileAnchor> {
        if stripped > self.text.len() {
            return None;
        }
        // Original position of the byte itself. The retained runs tile the stripped text without
        // gaps and overlaps — `from_file_text` is the only way to build a snapshot, so that is
        // true of every one — which makes the fallback below unreachable for a real snapshot.
        let image_of_byte = |byte: usize| -> usize {
            self.retained
                .iter()
                .find(|(_, kept)| kept.start <= byte && byte < kept.end)
                .map_or(0, |(original, kept)| original.start + (byte - kept.start))
        };
        Some(QueryFileAnchor {
            left: if stripped == 0 {
                0
            } else {
                image_of_byte(stripped - 1) + 1
            },
            right: if stripped == self.text.len() {
                self.source.len()
            } else {
                image_of_byte(stripped)
            },
        })
    }

    /// Comment tokens in original-file coordinates for the file-dialect token view. The
    /// raw-syntax analyzer never emits `Comment` tokens; file consumers derive them from the
    /// recorded comment spans so comment regions can be styled without parentheses inside
    /// comments being mistaken for delimiters.
    pub fn comment_tokens(&self) -> Vec<QueryToken> {
        self.comments
            .iter()
            .map(|span| QueryToken {
                kind: QueryTokenKind::Comment,
                span: *span,
            })
            .collect()
    }
}

/// Original-file position of a zero-width point, as the pair of offsets a consumer may choose
/// between ([`QueryFileSource::original_anchor`]).
///
/// The two sides agree at every point that falls inside a retained run and differ by exactly one
/// removed comment where the point sits at a comment, which is the only case where placing a
/// zero-width editor range needs an affinity. Carrying the pair rather than one number keeps that
/// choice visible at the type instead of resolving it through an unspecified bias in the adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryFileAnchor {
    /// Original position of the point read from the content before it.
    pub left: usize,
    /// Original position of the point read from the content after it.
    pub right: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyglot::structural::compile_query;

    fn span(start: usize, end: usize) -> ByteSpan {
        ByteSpan { start, end }
    }

    #[test]
    fn line_endings_survive_byte_for_byte_and_comments_record_original_coordinates() {
        let crlf = "\r\n";
        let source =
            format!("# heading{crlf}(component:Member # inline{crlf} (terminal:STRING) @key)");
        let adapted = QueryFileSource::from_file_text(&source);
        // The heading comment and its CRLF survive as a bare retained line ending; the inline
        // comment is stripped to its CRLF. No comment byte remains in the compiled text.
        assert!(adapted.text.starts_with(crlf));
        assert!(adapted.text.contains(" (terminal:STRING) @key)"));
        assert!(!adapted.text.contains('#'));
        // "# heading" is bytes 0..9, closed by the CR at 9; the inline comment runs from the '#'
        // at 29 to the CR at 37 (exclusive).
        assert_eq!(adapted.comments, vec![span(0, 9), span(29, 37)]);
        // Every retained byte round-trips through the piecewise map.
        for (original, _kept) in &adapted.retained {
            for offset in original.start..original.end {
                let stripped = adapted.stripped_offset(offset).expect("retained byte maps");
                assert_eq!(
                    adapted.original_offset(stripped),
                    Some(offset),
                    "offset {offset} round-trips"
                );
            }
        }
        // Comment bytes have no image in the stripped space.
        for comment in &adapted.comments {
            for offset in comment.start..comment.end {
                assert_eq!(
                    adapted.stripped_offset(offset),
                    None,
                    "comment byte {offset}"
                );
            }
        }
    }

    #[test]
    fn multibyte_and_eof_comment_keep_real_byte_coordinates() {
        // "λ" is two UTF-8 bytes; the comment span and the mapped offsets are byte-exact. The
        // terminating LF is itself retained, so it becomes the first stripped byte.
        let adapted = QueryFileSource::from_file_text("# λ\n(Ω)");
        assert_eq!(adapted.text, "\n(Ω)");
        assert_eq!(adapted.comments, vec![span(0, 4)]);
        // The retained run starts at the LF (original byte 4) and maps to stripped byte 0.
        assert_eq!(adapted.original_offset(0), Some(4));
        assert_eq!(adapted.original_offset(1), Some(5));
        assert_eq!(adapted.stripped_offset(4), Some(0));
        assert_eq!(adapted.stripped_offset(5), Some(1));
        // Bytes inside the comment have no image in the stripped space.
        assert_eq!(adapted.stripped_offset(2), None);

        // A comment at end-of-file without a line ending is stripped with an end-of-file span.
        let adapted = QueryFileSource::from_file_text("(A) # trailing");
        assert_eq!(adapted.text, "(A) ");
        assert_eq!(adapted.comments, vec![span(4, 14)]);
        // Stripped end-of-text maps to the end of the last retained byte, not the file's end.
        // (Here the last retained run's original end coincides with the stripped length; the
        // next test discriminates the case where they differ.)
        assert_eq!(adapted.original_offset(4), Some(4));
        assert_eq!(adapted.original_offset(5), None);
    }

    #[test]
    fn end_of_text_maps_to_the_last_retained_original_byte_not_the_stripped_length() {
        // A mid-file comment leaves the last retained run's original end beyond the stripped
        // text's length, so end-of-text must resolve through the ORIGINAL span of the last
        // retained piece. Resolving it through the stripped span instead would return the
        // stripped length — identity — and silently misplace every offset past the comment.
        let adapted = QueryFileSource::from_file_text("(A) # mid\n(B)");
        assert_eq!(adapted.text, "(A) \n(B)");
        assert_eq!(adapted.comments, vec![span(4, 9)]);
        // The retained runs are original (0,4) and (9,13): stripped byte 4 jumps over the
        // comment to original byte 9 …
        assert_eq!(adapted.original_offset(4), Some(9));
        // … and stripped end-of-text (8) is the end of the last retained byte: original 13.
        assert_eq!(adapted.original_offset(8), Some(13));
        assert_eq!(adapted.original_offset(9), None);
        // The file's end offset is never an image: containment is half-open.
        assert_eq!(adapted.stripped_offset(13), None);
        // Every retained byte still round-trips through the piecewise map.
        for (original, _kept) in &adapted.retained {
            for offset in original.start..original.end {
                let stripped = adapted.stripped_offset(offset).expect("retained byte maps");
                assert_eq!(adapted.original_offset(stripped), Some(offset));
            }
        }

        // Multibyte text before a mid-file comment: "λ" occupies bytes 0..2 and is retained, so
        // the stripped end-of-text (7) maps to original byte 10, not 7.
        let adapted = QueryFileSource::from_file_text("λ# c\n(Ω)");
        assert_eq!(adapted.text, "λ\n(Ω)");
        assert_eq!(adapted.comments, vec![span(2, 5)]);
        assert_eq!(adapted.original_offset(7), Some(10));
    }

    #[test]
    fn crlf_comment_termination_and_consecutive_comments_are_distinct() {
        // A CR before any `#` is ordinary text; each comment is closed by, and leaves behind, its
        // terminating CR (here CRLF, so both CR and LF survive).
        let adapted = QueryFileSource::from_file_text("(A)\r# x\r\n# y\r\n(B)");
        assert_eq!(adapted.text, "(A)\r\r\n\r\n(B)");
        // Each comment runs from its '#' to the terminating CR, exclusive.
        assert_eq!(adapted.comments, vec![span(4, 7), span(9, 12)]);
        // A `#` inside a comment does not start a nested comment: one span covers the line.
        let adapted = QueryFileSource::from_file_text("(A) # x # y\n");
        assert_eq!(adapted.text, "(A) \n");
        assert_eq!(adapted.comments, vec![span(4, 11)]);
    }

    #[test]
    fn size_limit_applies_to_stripped_text_not_original_bytes() {
        // Over 16 KiB of comment bytes followed by a small query: the limit the strict compiler
        // enforces is checked against the stripped text, so this file is executable.
        let padding = "#".repeat(17_000);
        let source = format!("{padding}\n(A)");
        assert!(source.len() > 16_384);
        let adapted = QueryFileSource::from_file_text(&source);
        assert!(adapted.text.len() <= 16_384);
        assert!(compile_query(&adapted.text).is_ok());
    }

    #[test]
    fn file_dialect_is_not_inline_equivalent() {
        // `#` is an ordinary name character inline, so both queries are valid there …
        assert!(compile_query("(#)").is_ok());
        assert!(compile_query("(X) @#").is_ok());
        // … but in the file dialect `#` introduces a comment, so neither survives adaptation.
        // The divergences are intentional and pinned here so neither dialect silently absorbs
        // the other's behavior.
        for inline in ["(#)", "(X) @#"] {
            let adapted = QueryFileSource::from_file_text(inline);
            assert!(
                compile_query(&adapted.text).is_err(),
                "{inline:?} must not be file-equivalent"
            );
        }
    }

    #[test]
    fn comment_tokens_bring_original_coordinate_spans_into_the_editor_model() {
        let adapted = QueryFileSource::from_file_text("(A) # c\n(B)");
        let tokens = adapted.comment_tokens();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].kind, QueryTokenKind::Comment);
        // "# c" is bytes 4..7, closed by the LF at 7 (exclusive).
        assert_eq!(tokens[0].span, span(4, 7));
    }

    #[test]
    fn empty_and_comment_only_sources_adapt_to_empty_text() {
        let adapted = QueryFileSource::from_file_text("");
        assert_eq!(adapted.text, "");
        assert!(adapted.comments.is_empty());
        assert!(adapted.retained.is_empty());
        assert_eq!(adapted.original_offset(0), Some(0));

        let adapted = QueryFileSource::from_file_text("# only a comment");
        assert_eq!(adapted.text, "");
        assert_eq!(adapted.comments, vec![span(0, 16)]);
        assert!(adapted.retained.is_empty());
        assert_eq!(adapted.original_offset(0), Some(0));
    }

    /// The recorded Python oracle (`experiments/factored-relation-reference/span_reference.py`
    /// in the internal research repository) is adapted here, not copied case-for-case: the
    /// random stream is a plain LCG rather than Python's Mersenne Twister, so the cases differ
    /// while the invariants, alphabet and length ranges match.
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, bound: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % bound
        }
    }

    fn anchor(left: usize, right: usize) -> QueryFileAnchor {
        QueryFileAnchor { left, right }
    }

    fn reconstructed<'a>(source: &'a str, spans: &[ByteSpan]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for s in spans {
            bytes.extend_from_slice(&source.as_bytes()[s.start..s.end]);
        }
        bytes
    }

    #[test]
    fn span_conversion_across_a_removed_run_is_not_an_endpoint_mapping() {
        let adapted = QueryFileSource::from_file_text("(A)# c\n");
        assert_eq!(adapted.text, "(A)\n");
        // The discriminator: original offsets 2 and 3 anchor on either side of the removed
        // run `# c` (comment [3, 6)), so the endpoint image of any range crossing the
        // boundary widens across comment bytes, while intersection conversion keeps the gap.
        assert_eq!(adapted.original_offset(2), Some(2));
        assert_eq!(adapted.original_offset(3), Some(6));
        assert_eq!(
            adapted.original_spans(2..3).unwrap(),
            vec![span(2, 3)],
            "the span ending at the comment start must not widen to 2..6"
        );
        assert_eq!(
            adapted.original_spans(2..4).unwrap(),
            vec![span(2, 3), span(6, 7)],
            "a range continuing past the comment converts to spans on both retained runs"
        );
        assert_eq!(
            &reconstructed("(A)# c\n", &adapted.original_spans(2..4).unwrap()),
            b")\n"
        );
    }

    #[test]
    fn span_conversion_boundaries_and_empty_ranges_follow_the_half_open_contract() {
        let adapted = QueryFileSource::from_file_text("(A)# c\n");
        // Zero-width ranges convert to no spans: anchor bias is consumer policy.
        assert_eq!(adapted.original_spans(3..3).unwrap(), vec![]);
        assert_eq!(adapted.original_spans(0..0).unwrap(), vec![]);
        assert_eq!(adapted.original_spans(4..4).unwrap(), vec![]);
        // The full stripped text is exactly the retained originals.
        assert_eq!(
            adapted.original_spans(0..adapted.text.len()).unwrap(),
            vec![span(0, 3), span(6, 7)]
        );
        // Invalid input is refused, not clamped.
        assert_eq!(adapted.original_spans(3..2), None);
        assert_eq!(adapted.original_spans(0..5), None);
        // Empty and comment-only files accept the zero-width convention only.
        let empty = QueryFileSource::from_file_text("");
        assert_eq!(empty.original_spans(0..0).unwrap(), vec![]);
        assert_eq!(empty.original_spans(0..1), None);
        let comment_only = QueryFileSource::from_file_text("# only a comment");
        assert_eq!(comment_only.original_spans(0..0).unwrap(), vec![]);
        assert_eq!(comment_only.original_spans(0..1), None);
    }

    #[test]
    fn crlf_and_multibyte_sources_keep_span_conversion_on_byte_boundaries() {
        let source = "(A)# c\r\n(B)";
        let adapted = QueryFileSource::from_file_text(source);
        assert_eq!(adapted.text, "(A)\r\n(B)");
        // The CRLF terminates the comment and is retained as the first byte after the gap.
        assert_eq!(
            adapted.original_spans(2..5).unwrap(),
            vec![span(2, 3), span(6, 8)]
        );
        assert_eq!(
            &reconstructed(source, &adapted.original_spans(2..5).unwrap()),
            b")\r\n"
        );

        let source = "λ# c\n(Ω)";
        let adapted = QueryFileSource::from_file_text(source);
        assert_eq!(adapted.text, "λ\n(Ω)");
        // λ is two bytes: retained are λ at 0..2 and the retained LF plus "(Ω)" at 5..10.
        // Character alignment of the result is the next test's subject.
        let spans = adapted.original_spans(0..adapted.text.len()).unwrap();
        assert_eq!(spans, vec![span(0, 2), span(5, 10)]);
        let bytes = reconstructed(source, &spans);
        assert_eq!(bytes, adapted.text.as_bytes());
    }

    #[test]
    fn span_conversion_preserves_character_alignment_and_never_creates_it() {
        let source = "λ# c\n(Ω)";
        let adapted = QueryFileSource::from_file_text(source);
        // Character-aligned stripped offsets: λ (0,2), the retained LF (2,3), '(' (3,4),
        // Ω (4,6), ')' (6,7). Every one of these ranges crosses, or sits inside, the gap left
        // by the removed comment.
        for range in [0..2usize, 2..3, 3..6, 6..7, 2..4, 0..7] {
            for converted in adapted.original_spans(range.clone()).unwrap() {
                assert!(
                    source.is_char_boundary(converted.start)
                        && source.is_char_boundary(converted.end),
                    "aligned range {range:?} converted to {converted:?}, which splits a scalar"
                );
                // Slicing is the executable form of the same check: it panics on a split scalar.
                let _ = &source[converted.start..converted.end];
            }
        }

        // The map does not create alignment it was not handed: byte 1 of the stripped text is
        // inside λ, and the byte-exact answer splits λ in the file too. Nothing widens or snaps
        // it, because the adapter's contract is copied bytes; a consumer that shows the span in
        // an editor validates the boundaries or refuses.
        let split = adapted.original_spans(1..2).unwrap();
        assert_eq!(split, vec![span(1, 2)]);
        assert!(!source.is_char_boundary(split[0].start));
        assert!(source.is_char_boundary(split[0].end));
    }

    #[test]
    fn zero_width_anchor_names_the_comment_side_it_chooses() {
        // "(A)# c\n": the comment is [3, 6) and the retained runs are (0, 3) and (6, 7).
        let adapted = QueryFileSource::from_file_text("(A)# c\n");
        assert_eq!(adapted.original_anchor(0), Some(anchor(0, 0)));
        assert_eq!(adapted.original_anchor(2), Some(anchor(2, 2)));
        // The point between ')' and the retained LF is the comment itself: left is where the
        // comment starts, right is where it ends, and the gap is precisely its bytes.
        assert_eq!(adapted.original_anchor(3), Some(anchor(3, 6)));
        assert_eq!(&adapted.source()[3..6], "# c");
        // End-of-text after a retained byte agrees on both sides, with `original_offset` too.
        assert_eq!(adapted.original_anchor(4), Some(anchor(7, 7)));
        assert_eq!(adapted.original_offset(4), Some(7));

        // A comment with no following content is the ambiguous point at end-of-text instead, and
        // `original_offset` — a single right-anchored number — silently picks the one side.
        let trailing = QueryFileSource::from_file_text("(A) # mid");
        assert_eq!(trailing.text, "(A) ");
        assert_eq!(trailing.original_anchor(4), Some(anchor(4, 9)));
        assert_eq!(trailing.original_offset(4), Some(4));

        // A comment with no preceding content is ambiguous at the start of the text.
        let leading = QueryFileSource::from_file_text("# λ\n(Ω)");
        assert_eq!(leading.text, "\n(Ω)");
        assert_eq!(leading.original_anchor(0), Some(anchor(0, 4)));
        assert_eq!(leading.original_anchor(1), Some(anchor(5, 5)));

        // CRLF: both line-ending bytes are retained as the start of the following run, so the
        // ambiguity is only at the comment's opening side and the gap is still exactly `# c`.
        let crlf = QueryFileSource::from_file_text("(A)# c\r\n(B)");
        assert_eq!(crlf.text, "(A)\r\n(B)");
        assert_eq!(crlf.original_anchor(3), Some(anchor(3, 6)));
        assert_eq!(crlf.original_anchor(4), Some(anchor(7, 7)));
        assert_eq!(crlf.original_offset(4), Some(7));

        // Nothing retained: the file itself bounds the only point it has.
        let only = QueryFileSource::from_file_text("# nothing");
        assert_eq!(only.original_anchor(0), Some(anchor(0, 9)));
        assert_eq!(
            QueryFileSource::from_file_text("").original_anchor(0),
            Some(anchor(0, 0))
        );
        // A point past the stripped text is refused, not clamped.
        assert_eq!(adapted.original_anchor(5), None);
    }

    #[test]
    fn randomized_span_conversion_reconstructs_copied_bytes() {
        // Same alphabet and length range as the Python oracle: multi-byte scalars, both line
        // endings, comment openers and closers, so gaps, merges and boundaries all occur.
        let alphabet = ['a', '😀', 'λ', '#', '\r', '\n', ')'];
        let mut rng = Lcg(43);
        let mut widened_across_comments = 0;
        let mut aligned_ranges = 0;
        let mut anchors_at_comments = 0;
        for _ in 0..2000 {
            let len = 1 + rng.below(79);
            let source: String = (0..len)
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            let adapted = QueryFileSource::from_file_text(&source);
            let a = rng.below(adapted.text.len() + 1);
            let b = a + rng.below(adapted.text.len() + 1 - a);
            let spans = adapted.original_spans(a..b).unwrap();

            // Sorted and disjoint by construction; asserted so a refactor cannot silently
            // drop the ordering the consumer contract documents.
            assert!(spans.windows(2).all(|w| w[0].end <= w[1].start));
            // Copied-byte reconstruction: the original span bytes concatenated equal the
            // requested stripped slice exactly — this fails the moment a gap is swallowed.
            assert_eq!(
                reconstructed(&source, &spans),
                adapted.text.as_bytes()[a..b],
                "source {source:?} range {a}..{b}"
            );
            // Alignment is inherited, never invented: a range that respects the stripped text's
            // character boundaries converts to spans that respect the file's.
            if adapted.text.is_char_boundary(a) && adapted.text.is_char_boundary(b) {
                for converted in &spans {
                    assert!(
                        source.is_char_boundary(converted.start)
                            && source.is_char_boundary(converted.end),
                        "aligned range {a}..{b} produced {converted:?} in {source:?}"
                    );
                }
                aligned_ranges += 1;
            }
            // The zero-width anchor pair either agrees, and then it is `original_offset`, or it
            // bounds exactly the removed comment the point sits at — never a partial comment,
            // never a span of retained text.
            let point = rng.below(adapted.text.len() + 1);
            let anchor = adapted
                .original_anchor(point)
                .expect("a point inside the text");
            assert!(anchor.left <= anchor.right && anchor.right <= source.len());
            if adapted.text.is_char_boundary(point) {
                for offset in [anchor.left, anchor.right] {
                    assert!(
                        source.is_char_boundary(offset),
                        "aligned point {point} anchored at {offset} of {source:?}"
                    );
                }
                if anchor.left < anchor.right {
                    assert!(
                        adapted.comments().iter().any(|comment| {
                            comment.start == anchor.left && comment.end == anchor.right
                        }),
                        "anchor {anchor:?} at point {point} bounds no comment of {adapted:?}"
                    );
                    anchors_at_comments += 1;
                } else if point < adapted.text.len() {
                    assert_eq!(
                        Some(anchor.left),
                        adapted.original_offset(point),
                        "agreeing anchor at point {point} disagrees with `original_offset`"
                    );
                }
            }
            // The endpoint mapping is only valid when the range crosses no removed run;
            // the corpus must actually contain such ranges, or this differential would not
            // exercise the contract at all.
            if let (Some(start), Some(end)) =
                (adapted.original_offset(a), adapted.original_offset(b))
            {
                if spans.len() > 1
                    || spans
                        .first()
                        .is_some_and(|s| s.end - s.start != end - start)
                {
                    widened_across_comments += 1;
                }
            }
        }
        assert!(
            widened_across_comments > 0,
            "the random corpus never crossed a removed run; the discriminator is vacuous"
        );
        assert!(
            aligned_ranges > 0 && anchors_at_comments > 0,
            "the random corpus produced no aligned range ({aligned_ranges}) and no anchor at a \
             comment ({anchors_at_comments}); neither new invariant was exercised"
        );
    }
}
