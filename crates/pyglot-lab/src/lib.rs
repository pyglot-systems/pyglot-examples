pub mod analysis;
pub mod highlighting;

#[cfg(feature = "native-nvim")]
mod native_nvim;

#[cfg(test)]
mod tests;
