//! Versioned report envelope for `grammar-diff`.
//!
//! The envelope is machine-readable and versioned so a consumer can pin it. It
//! carries closed categories only: every enum below serializes to a fixed snake_case
//! code and no variant contains caller- or core-produced text, so a code can be
//! matched by a script without parsing prose. Descriptive evidence lives beside the
//! codes, never inside them.

// The envelope types below are consumed by the report builder in follow-up.
#![allow(dead_code)]

use serde::Serialize;

/// Protocol version of the `grammar-diff` report envelope.
pub const PROTOCOL: u32 = 1;

/// Why two definitions were treated as the same definition.
///
/// Identity is authored, not inferred: it comes from a shared authored rule name or
/// from an explicit `--map OLD=NEW`, and never from spelling similarity, declaration
/// order, or any snapshot-local numeric identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentitySource {
    /// Both sides declare the same authored rule name.
    SharedName,
    /// The pairing holds only because the user asserted `--map OLD=NEW`.
    ExplicitMap,
}

/// Closed behavioural outcome of one witness probe, in witness-precedence order.
///
/// Precedence: an unprobeable side wins over everything (`Inconclusive`); then a
/// token-stream difference (`LexicalDisagreement`); then the accept/reject pair
/// comparisons; then single-side acceptance (`OldOnly`/`NewOnly`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DifferenceCategory {
    /// Both sides produced the same observation for this witness.
    Agree,
    /// OLD accepted the witness and NEW did not.
    OldOnly,
    /// NEW accepted the witness and OLD did not.
    NewOnly,
    /// Both accepted, but their observation sequences differ.
    BothAcceptStructureDiffers,
    /// Both rejected, but their `(kind, span, expected)` diagnostics differ.
    BothRejectDifferingDiagnostics,
    /// The two sides tokenized the witness differently, so no parse comparison
    /// is meaningful.
    LexicalDisagreement,
    /// No decisive evidence was obtained, for example because one side has no
    /// plan or scanner, or because the candidate bound was reached. The bound is
    /// reported beside this category, never omitted.
    Inconclusive,
}

/// Top-level report envelope: version marker, per-side snapshots, differences, and
/// the explicit list of things this report does **not** establish.
#[derive(Clone, Debug, Serialize)]
pub struct DiffReport {
    /// Envelope protocol version ([`PROTOCOL`]).
    pub protocol: u32,
    /// Command mode name, mirroring the other `pyglot-lab` reports.
    pub mode: &'static str,
    /// Closed limitation codes this report is bound by, for example
    /// `lexical_definitions_not_compared`.
    pub non_claims: Vec<String>,
}
