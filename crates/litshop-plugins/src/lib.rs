//! Versioned, in-process first-party service contracts. An external agent is a
//! separate, explicitly trusted process; it is NOT an OS-level sandbox.
mod agy_session;
pub mod acp;
pub mod acp_sessions;
pub mod context_compaction;
pub mod context_compaction_cli;
pub mod acp_queue;
pub mod agent_loop;
pub mod execution_security_signal;
pub mod prompt_content;
pub mod agent_telemetry;
pub mod turn_telemetry;
pub mod native_tool_timing;
pub mod turn_transcript;
mod research_controls;
pub mod agent_profiles;
pub mod transport_probe;
pub mod agent_settings_projection;
pub mod approval_policy;
pub mod agent_runtime_options;
mod agent_home;
mod workspace_wire;
pub use workspace_wire::{validate_workspace_relative_path, validate_workspace_path_shape, validate_workspace_cleanup_path};
pub use litshop_path_policy as sensitive_locator;
pub mod execution_result_guard;
pub mod todo_wire;
pub mod signal_wire;
pub mod reference_wire;
pub mod acquisition_wire;
pub mod execution_secret_wire;
pub mod lifecycle_wire;
pub mod evidence_wire;
pub mod evidence_receipt_wire;
pub mod evidence_quote_wire;
pub mod evidence_note_write_wire;
pub mod pdf_region_wire;
mod public_search_wire;
mod external_tool_wire;
pub mod agent_catalog;
pub mod mcp_client;
pub mod mcp_runtime;
pub mod mcp_presets;
pub mod agent_installer;
#[cfg(target_os = "linux")]
pub mod managed_workspace;
// A Windows prerequisite, intentionally separate from the enabled Linux API.
#[cfg(windows)]
pub mod managed_workspace_windows;
pub mod citation;

use serde::{Deserialize, Serialize};

pub const API_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    CitationExport,
    CitationReference,
    LiteratureDraft,
    LanguageDraft,
}

/// Built-in, statically registered services. Unknown external manifests are not
/// automatically installed, loaded or granted capabilities.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub capabilities: Vec<Capability>,
    /// An ACP service may send actual excerpts to a user-selected agent.
    pub requires_external_agent: bool,
}

pub fn builtin_manifests() -> Vec<PluginManifest> {
    [
        (
            "citation",
            "Citation export and references",
            vec![Capability::CitationExport, Capability::CitationReference],
            false,
        ),
        (
            "literature-ai",
            "Literature summary drafts",
            vec![Capability::LiteratureDraft],
            true,
        ),
        (
            "language",
            "Language / translation drafts",
            vec![Capability::LanguageDraft],
            true,
        ),
    ]
    .into_iter()
    .map(
        |(id, name, capabilities, requires_external_agent)| PluginManifest {
            id: id.into(),
            name: name.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            api_version: API_VERSION,
            capabilities,
            requires_external_agent,
        },
    )
    .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceRequest {
    pub api_version: u32,
    pub request_id: String,
    pub service: String,
    pub method: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceResponse {
    pub api_version: u32,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ServiceError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceError {
    pub code: String,
    pub message: String,
}

/// Explicitly registered pure citation methods. ACP invocation is intentionally
/// not exposed through arbitrary JSON request arguments (which could otherwise
/// spawn programs without an interactive trust decision).
pub fn dispatch(request: ServiceRequest) -> ServiceResponse {
    use citation::{CitationRecord, CitationStyle};
    use serde_json::{from_value, json};
    let request_id = request.request_id.clone();
    let res: anyhow::Result<serde_json::Value> = (|| {
        anyhow::ensure!(
            request.api_version == API_VERSION,
            "unsupported service API version"
        );
        anyhow::ensure!(
            !request_id.is_empty() && request_id.len() <= 128,
            "invalid request id"
        );
        anyhow::ensure!(
            request.service == "citation",
            "unknown or restricted service"
        );
        match request.method.as_str() {
            "export_csl_json" | "export_ris" | "export_bibtex" => {
                #[derive(Deserialize)]
                struct Args {
                    items: Vec<CitationRecord>,
                }
                let a: Args = from_value(request.arguments)?;
                anyhow::ensure!(
                    a.items.len() <= 10_000,
                    "too many items for one export request"
                );
                let content = match request.method.as_str() {
                    "export_csl_json" => citation::to_csl_json(&a.items)?,
                    "export_ris" => citation::to_ris(&a.items)?,
                    _ => citation::to_bibtex(&a.items)?,
                };
                Ok(json!({"content":content}))
            }
            "format_reference" => {
                #[derive(Deserialize)]
                struct Args {
                    item: CitationRecord,
                    style: CitationStyle,
                }
                let a: Args = from_value(request.arguments)?;
                Ok(json!({"reference": citation::format_reference(&a.item, a.style)?}))
            }
            _ => anyhow::bail!("unknown citation method"),
        }
    })();
    match res {
        Ok(result) => ServiceResponse {
            api_version: API_VERSION,
            request_id,
            result: Some(result),
            error: None,
        },
        Err(error) => ServiceResponse {
            api_version: API_VERSION,
            request_id,
            result: None,
            error: Some(ServiceError {
                code: "service_error".into(),
                message: error.to_string(),
            }),
        },
    }
}

mod strict_json;
pub mod research_xml;
pub mod subagent_wire;

// Owner-reviewed research artifact receipts (no code execution).
pub mod research_verification;
pub mod ptc_wire;
pub mod ptc_program_wire;
