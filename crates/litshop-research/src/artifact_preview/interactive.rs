//! Native interactive-artifact owner admission. Currently no admitted runtime.
//! The controller must stay in this dedicated lane, never in the workbench's
//! existing browser, Wry IPC, or ordinary artifact static preview.
mod policy;

use super::{InteractiveArtifactCandidate,OwnerArtifactPreview};
use policy::{VerifiedNativeRuntime,RouteGate,IsolatedRoutes,Navigation,Request,ResponsePolicy};
use std::time::Instant;

/// The future native driver exclusively owns this checked candidate. There is
/// still no source-byte accessor, serialized capability, runtime launcher or
/// route to this type. The sealed runtime witness cannot currently be created.
#[allow(dead_code)]
struct AdmittedInteractiveGate {
    candidate: InteractiveArtifactCandidate,
    route: RouteGate,
}
#[allow(dead_code)]
impl AdmittedInteractiveGate {
    /// Must be called only by a future, actually reviewed native controller
    /// handling a distinct explicit user execution gesture. A normal static
    /// preview request is never such a gesture.
    fn admit(
        runtime:&VerifiedNativeRuntime,
        owner:&OwnerArtifactPreview,
        candidate:InteractiveArtifactCandidate,
        native_top_id:u64,
    )->anyhow::Result<Self>{
        owner.revalidate_interactive_candidate(&candidate)?;
        let nonce=uuid::Uuid::new_v4().simple().to_string();
        let routes=IsolatedRoutes::new(&nonce).ok_or_else(||anyhow::anyhow!("interactive preview origin unavailable"))?;
        let route=policy::admitted_routes(runtime,routes,candidate.owner_epoch.clone(),candidate.expires,native_top_id)
            .ok_or_else(||anyhow::anyhow!("interactive preview owner unavailable"))?;
        Ok(Self{candidate,route})
    }
    fn current_or_close(&mut self, owner:&OwnerArtifactPreview)->bool {
        if owner.revalidate_interactive_candidate(&self.candidate).is_err() {
            self.route.close();return false;
        }
        true
    }
    fn navigation(&mut self, owner:&OwnerArtifactPreview, event:Navigation<'_>, now:Instant)->bool {
        // Reject arbitrary browser callbacks before doing any workspace I/O.
        // Only the two admitted candidate-specific transitions revalidate.
        self.route.navigation(event,now)&&self.current_or_close(owner)
    }
    fn request(&mut self, owner:&OwnerArtifactPreview, event:Request<'_>, now:Instant)->Option<ResponsePolicy>{
        let response=self.route.request(event,now)?;
        self.current_or_close(owner).then_some(response)
    }
    fn close(&mut self){self.route.close();}
}
