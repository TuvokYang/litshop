//! Compatibility boundary for the retired external citation adapter.
//! A user-selected executable is not equivalent to cross-platform process
//! containment. Until an reviewed MXC execution backend exists, external
//! Pandoc is unavailable; native Rust CSL remains the supported renderer.
use super::*;
use std::path::Path;

pub(crate) const MXC_REQUIRED: &str =
    "External Pandoc citation rendering is unavailable until MXC sandbox containment is implemented; use native Rust CSL";

/// Retained for existing callers. This entry point never inspects the
/// executable, reads citation data, starts a process, or falls back silently.
pub fn render_with_pandoc(
    _library: &impl CitationSource,
    _request: &CitationRequest,
    _executable: &Path,
) -> Result<CitationOutput> {
    bail!(MXC_REQUIRED)
}
