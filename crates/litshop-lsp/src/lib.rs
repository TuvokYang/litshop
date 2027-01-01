//! Host-neutral, bounded Language Server Protocol 3.17 subset for Litshop.
//! No process discovery, launch, installation, network, shell, or server-
//! initiated filesystem access. A native owner must independently approve
//! the actual server executable and workspace (language servers may run
//! project/plugin code). This module owns only stdio protocol state.
mod framing;
pub use framing::{read_frame,write_frame,decode_message,Message,RpcId,RpcResponseError,MAX_FRAME_BYTES,MAX_HEADER_BYTES};
mod document;
pub use document::{DocumentUri,DocumentStamp,Position,Range,OffsetRange,TextSnapshot,MAX_DOCUMENT_BYTES,MAX_DOCUMENT_LINES};
mod projection;
pub use projection::{Diagnostic,DiagnosticCode,Severity,SemanticLegend,SemanticToken,NormalizedSemanticTokens,normalize_diagnostics,normalize_semantic_tokens,MAX_DIAGNOSTICS,MAX_SEMANTIC_TOKENS};
mod client;
pub use client::{LspClient,LspPhase,LspEvent,TextSync,ServerCapabilities,Feature,ProjectionUnavailable};
pub mod language_registry;
pub mod service;
pub mod editor_host;
pub mod launch_reservation;
