//! Device-local catalog; this is metadata, not a provider client, connection
//! permission, credential store, or a substitute for negotiated ACP facts.
mod catalog;
mod types;
pub use catalog::{Catalog,CatalogReferenceOffer,CatalogReferencePage,MAX_REFERENCE_ROWS};
pub use types::*;

pub mod pricing;
pub mod update;

pub mod reader_maintenance;
