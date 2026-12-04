pub mod analysis;
pub mod grammar_symbols;
pub mod highlighting;
pub mod query_editor;

#[cfg(feature = "native-nvim")]
mod native_nvim;

#[cfg(test)]
mod tests;
