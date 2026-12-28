//! Shared native reader-to-Core indexing adapter. It does not own the
//! authoritative unit or projection; Core atomically checks source receipts,
//! while lit-pdf supplies actual native reader/OCR observations.
pub mod pdf;
