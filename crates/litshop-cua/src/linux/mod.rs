//! Linux owner-side portal readiness and a non-persistent single-window
//! selection handshake. This module does not read frames, accessibility
//! objects, or inject input. Until those scoped implementations exist, the
//! common Agent backend truthfully advertises no usable capabilities.
mod portal;
pub use portal::{LinuxDiagnostics, PortalVersion, ProbeState, WindowSelectionReceipt};

use crate::{
    ActionOutcome, BackendAction, BackendSnapshot, CallContext, Capabilities, CuaBackend,
    SnapshotRequest, SurfaceCandidate, SurfaceIdentity,
};
use anyhow::{bail, Result};

#[derive(Debug, Default)]
pub struct LinuxBackend;
impl LinuxBackend {
    /// Owner diagnostics, never a prerequisite that automatically opens a
    /// portal, activates a service, or requests a permission.
    pub fn probe(&self, ctx: &CallContext) -> Result<LinuxDiagnostics> {
        ctx.check()?;
        portal::probe(ctx)
    }

    /// Explicit owner-only selection trial. The native portal itself must
    /// let the owner choose one window. No frames or input are exposed, and
    /// the newly issued session is closed before any success is returned.
    /// A successful receipt is NOT a reusable SurfaceIdentity or grant.
    pub fn review_window_selection(
        &self,
        ctx: &CallContext,
        explicitly_approved: bool,
    ) -> Result<WindowSelectionReceipt> {
        ctx.check()?;
        if !explicitly_approved {
            bail!("Linux window selection was not approved");
        }
        portal::select_and_close(ctx)
    }
}
impl CuaBackend for LinuxBackend {
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn owner_surfaces(&self, ctx: &CallContext) -> Result<Vec<SurfaceCandidate>> {
        ctx.check()?;
        // A diagnostic or a completed selection trial is not a live surface.
        Ok(Vec::new())
    }
    fn validate_surface(&self, _: &SurfaceIdentity, ctx: &CallContext) -> Result<SurfaceIdentity> {
        ctx.check()?;
        bail!("Linux scoped native surface reader is unavailable")
    }
    fn snapshot(
        &self,
        _: &SurfaceIdentity,
        _: SnapshotRequest,
        ctx: &CallContext,
    ) -> Result<BackendSnapshot> {
        ctx.check()?;
        bail!("Linux scoped native capture is unavailable")
    }
    fn perform(
        &self,
        _: &SurfaceIdentity,
        _: &BackendAction,
        ctx: &CallContext,
    ) -> Result<ActionOutcome> {
        ctx.check()?;
        Ok(ActionOutcome::Denied)
    }
}
