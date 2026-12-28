/** First-party service ABI declaration scaffold. No Zotero XPI runtime or
 * browser/XPCOM compatibility is provided. Host transport intentionally absent
 * until authenticated IPC and capability mediation are implemented. */
export const API_VERSION = 1 as const;
export type Capability = "citation_export" | "citation_reference" | "literature_draft" | "language_draft";
export interface PluginManifest {
  id: string;
  name: string;
  version: string;
  api_version: 1;
  capabilities: Capability[];
  requires_external_agent: boolean;
}
export interface CitationRecord {
  id: string;
  title: string;
  authors?: string[];
  year?: number | null;
  doi?: string | null;
  url?: string | null;
  publication?: string | null;
  item_type?: string | null;
  volume?: string | null;
  issue?: string | null;
  pages?: string | null;
  publisher?: string | null;
  isbn?: string | null;
}
export interface ServiceRequest {
  api_version: 1;
  request_id: string;
  service: "citation";
  method: "export_csl_json" | "export_ris" | "export_bibtex" | "format_reference";
  arguments: { items: CitationRecord[] } | { item: CitationRecord; style: "plain_author_date" | "plain_title_first" };
}
export interface ServiceResponse {
  api_version: 1;
  request_id: string;
  result?: unknown;
  error?: { code: string; message: string };
}
export interface HostTransport {
  /** Host-side capability validation and authentication mandatory. */
  invoke(request: ServiceRequest): Promise<ServiceResponse>;
}
