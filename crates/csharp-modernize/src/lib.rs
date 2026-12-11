mod frontend;
mod roslyn_adapter;

/// Shared immutable language preparation for unit tests in this test binary.
/// Parsing methods still create per-input scanner, observer, tree, and report state.
#[cfg(test)]
pub(crate) fn test_frontend() -> &'static frontend::CSharpFrontend {
    static FRONTEND: std::sync::OnceLock<frontend::CSharpFrontend> = std::sync::OnceLock::new();
    FRONTEND.get_or_init(|| {
        frontend::CSharpFrontend::new().expect("authored scanner and grammar compile")
    })
}

pub use frontend::*;
pub use roslyn_adapter::*;
