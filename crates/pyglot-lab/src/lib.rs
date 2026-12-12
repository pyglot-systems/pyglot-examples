//! Public components for the pyglot-lab examples.
//!
//! [`recipe`] is the typed, in-memory recipe API shared by the CLI and editor
//! integrations; its protocol-2 JSON view is retained for CLI compatibility.

pub mod analysis;
pub mod grammar_self;
pub mod grammar_symbols;
pub mod highlighting;
pub mod query_editor;
pub mod query_file;
pub mod recipe;

#[cfg(feature = "native-nvim")]
mod native_nvim;

#[cfg(test)]
mod tests;
