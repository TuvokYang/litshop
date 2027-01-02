//! Independent interactive-artifact protocol design. No executable backend is
//! admitted. In particular an installed engine, an ACP/tool grant, a Wry
//! request filter, a successful MXC diagnostic, or an external boolean are not
//! native isolation evidence. Do not expose this lane to the app's renderer.
//!
//! Pure response and frame admission only. Future driver callbacks must supply
//! engine-observed frame identities, never decoded artifact/renderer JSON,
//! and enforce every denial independently in the isolated engine/process.
//! They must also revalidate the exact OwnerArtifactPreview candidate against
//! its actual live lease before the two responses and on owner-view changes.

use std::{sync::Weak,time::Instant};

/// No production variant exists; the native OS containment + actual browser
/// acceptance must be implemented before a driver can be instantiated.
/// Never add a diagnostic-, flag-, platform-detection-, or test-only variant.
#[allow(dead_code)]
pub(super) enum VerifiedNativeRuntime {}
#[allow(dead_code)]
pub(super) fn runtime_available() -> bool { false }

const SHELL_PATH: &str = "/shell";
const DOCUMENT_PATH: &str = "/document";
const COMMON_PERMISSIONS: &str = "accelerometer=(), ambient-light-sensor=(), autoplay=(), bluetooth=(), camera=(), clipboard-read=(), clipboard-write=(), display-capture=(), encrypted-media=(), fullscreen=(), gamepad=(), geolocation=(), gyroscope=(), hid=(), idle-detection=(), magnetometer=(), microphone=(), midi=(), payment=(), publickey-credentials-create=(), publickey-credentials-get=(), screen-wake-lock=(), serial=(), speaker-selection=(), usb=(), web-share=(), xr-spatial-tracking=()";

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Resource { Shell, ExactArtifact }

/// Browser response policy, not a string inserted into artifact markup.
/// Response body for ExactArtifact must be the immutable, revalidated original
/// bytes. This module intentionally has no artifact-byte accessor or server.
#[derive(Debug,PartialEq,Eq)]
pub(super) struct ResponsePolicy {
    resource: Resource,
    content_type: &'static str,
    cache_control: &'static str,
    no_sniff: &'static str,
    referrer_policy: &'static str,
    permissions_policy: &'static str,
    content_security_policy: String,
}

#[derive(Debug)]
pub(super) struct IsolatedRoutes {
    origin: String,
    shell: String,
    document: String,
}
impl IsolatedRoutes {
    /// The physical owner must generate its own fresh cryptographic nonce.
    /// A fixed synthetic nonce is used only by tests. The reserved .invalid
    /// host is a private interception target, NOT a network sandbox.
    pub(super) fn new(nonce: &str) -> Option<Self> {
        if nonce.len()!=32 || !nonce.bytes().all(|v|v.is_ascii_digit()||(b'a'..=b'f').contains(&v)) { return None; }
        let origin=format!("https://artifact-{nonce}.invalid");
        Some(Self{shell:format!("{origin}{SHELL_PATH}"),document:format!("{origin}{DOCUMENT_PATH}"),origin})
    }
    fn shell_html(&self) -> String {
        // The only interpolated field is constructed from validated hex and
        // constant URI segments. No untrusted source, script, URL or metadata
        // enters the shell. No allow-same-origin, forms, popup or navigation
        // permission. No opener, webview messages or host object bindings.
        format!("<!doctype html><html><head><meta charset=\"utf-8\"><title>HTML</title></head><body><iframe sandbox=\"allow-scripts\" referrerpolicy=\"no-referrer\" src=\"{}\" title=\"HTML\"></iframe></body></html>", self.document)
    }
    fn response(&self, resource:Resource) -> ResponsePolicy {
        let content_security_policy=match resource {
            Resource::Shell=>format!("default-src 'none'; script-src 'none'; style-src 'none'; img-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'; frame-src {}; child-src {}; worker-src 'none'; frame-ancestors 'none'",self.document,self.document),
            Resource::ExactArtifact=>format!("sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'none'; font-src 'none'; media-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'; frame-src 'none'; child-src 'none'; worker-src 'none'; frame-ancestors {}",self.origin),
        };
        ResponsePolicy{resource,content_type:"text/html; charset=utf-8",cache_control:"no-store",no_sniff:"nosniff",referrer_policy:"no-referrer",permissions_policy:COMMON_PERMISSIONS,content_security_policy}
    }
}

/// These are controller-supplied identities; do not infer a document/frame
/// kind from URL, Origin, Referer, request headers, or user message data.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct Frame { id:u64, parent:Option<u64> }
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum Source { DocumentNavigation, Subresource, Worker, Other }
#[derive(Debug)]
pub(super) struct Navigation<'a> { frame:Frame, uri:&'a str, redirected:bool }
#[derive(Debug)]
pub(super) struct Request<'a> { frame:Frame, uri:&'a str, method:&'a str, body_bytes:usize, source:Source }

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum State { AwaitShellNavigation, AwaitShellRequest, AwaitChildNavigation, AwaitChildRequest(u64), Running, Closed }

/// Per exact owner, candidate epoch and independent runtime/view instance.
/// There is no refresh, reload, resource resolver, or fallback. A driver that
/// cannot identify both real navigation and request frame ownership must fail
/// closed, not synthesize an identity from URI. All callbacks are serialized.
pub(super) struct RouteGate {
    routes:IsolatedRoutes,
    owner_epoch:Weak<()>,
    expires:Instant,
    top:Frame,
    state:State,
}
impl RouteGate {
    /// Pure policy constructor. It creates no runtime, resource or data access.
    fn new(routes:IsolatedRoutes, owner_epoch:Weak<()>, expires:Instant, top_id:u64) -> Option<Self> {
        if top_id==0 || owner_epoch.upgrade().is_none() || Instant::now()>=expires{return None;}
        Some(Self{routes,owner_epoch,expires,top:Frame{id:top_id,parent:None},state:State::AwaitShellNavigation})
    }
    pub(super) fn close(&mut self) { self.state=State::Closed; }
    fn live(&mut self, now:Instant)->bool {
        if self.state==State::Closed || now>=self.expires || self.owner_epoch.upgrade().is_none(){self.close();return false;}
        true
    }
    pub(super) fn navigation(&mut self, event:Navigation<'_>, now:Instant)->bool {
        if !self.live(now) || event.redirected { return false; }
        match self.state {
            State::AwaitShellNavigation if event.frame==self.top && event.uri==self.routes.shell => {
                self.state=State::AwaitShellRequest; true
            }
            State::AwaitChildNavigation if event.frame.id!=0 && event.frame.id!=self.top.id && event.frame.parent==Some(self.top.id) && event.uri==self.routes.document => {
                self.state=State::AwaitChildRequest(event.frame.id); true
            }
            _=>false,
        }
    }
    pub(super) fn request(&mut self, event:Request<'_>, now:Instant)->Option<ResponsePolicy> {
        if !self.live(now) || event.method!="GET" || event.body_bytes!=0 || event.source!=Source::DocumentNavigation {return None;}
        let resource=match self.state {
            State::AwaitShellRequest if event.frame==self.top && event.uri==self.routes.shell => {self.state=State::AwaitChildNavigation;Resource::Shell}
            State::AwaitChildRequest(id) if event.frame==(Frame{id,parent:Some(self.top.id)}) && event.uri==self.routes.document => {self.state=State::Running;Resource::ExactArtifact}
            _=>return None,
        };
        Some(self.routes.response(resource))
    }
}
// An actual driver cannot even obtain response metadata through this
// production entry until the sealed native runtime type has a proven variant.
// The route state machine above is exercised solely with synthetic events.
#[allow(dead_code)]
pub(super) fn admitted_routes(_runtime:&VerifiedNativeRuntime, routes:IsolatedRoutes, owner_epoch:Weak<()>, expires:Instant, top_id:u64)->Option<RouteGate>{
    RouteGate::new(routes,owner_epoch,expires,top_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc,time::Duration};
    const NONCE:&str="0123456789abcdef0123456789abcdef";
    const TOP:Frame=Frame{id:1,parent:None};
    const CHILD:Frame=Frame{id:2,parent:Some(1)};
    fn gate() -> (Arc<()>,RouteGate) {
        let epoch=Arc::new(());
        let gate=RouteGate::new(IsolatedRoutes::new(NONCE).unwrap(),Arc::downgrade(&epoch),Instant::now()+Duration::from_secs(60),TOP.id).unwrap();
        (epoch,gate)
    }
    fn navigate(g:&mut RouteGate, frame:Frame, uri:&str)->bool {g.navigation(Navigation{frame,uri,redirected:false},Instant::now())}
    fn get(g:&mut RouteGate,frame:Frame,uri:&str)->Option<ResponsePolicy>{g.request(Request{frame,uri,method:"GET",body_bytes:0,source:Source::DocumentNavigation},Instant::now())}
    #[test] fn runtime_remains_disabled_and_nonce_is_exact() {
        assert!(!runtime_available());
        for nonce in ["","1","ABCDEF0123456789ABCDEF0123456789A","0123456789abcdef0123456789abcde/","0123456789abcdef0123456789abcde\"","0123456789abcdef0123456789abcdef?"] {assert!(IsolatedRoutes::new(nonce).is_none());}
        let routes=IsolatedRoutes::new(NONCE).unwrap();
        assert_ne!(routes.origin,"https://litshop.localhost");
        let html=routes.shell_html();
        assert!(html.contains("sandbox=\"allow-scripts\"")&&html.contains(&routes.document));
        assert!(!html.contains("allow-same-origin")&&!html.contains("<script")&&!html.contains("litshop.localhost"));
        assert!(RouteGate::new(routes,Weak::new(),Instant::now()+Duration::from_secs(1),TOP.id).is_none());
    }
    #[test] fn exact_two_responses_once_only_and_opaque_artifact_policy() {
        let (_epoch,mut g)=gate();let shell=g.routes.shell.clone();let doc=g.routes.document.clone();
        assert!(get(&mut g,TOP,&shell).is_none());
        assert!(!navigate(&mut g,TOP,&doc));
        assert!(navigate(&mut g,TOP,&shell));
        assert!(!navigate(&mut g,TOP,&shell));
        let s=get(&mut g,TOP,&shell).unwrap();
        assert_eq!(s.resource,Resource::Shell);assert_eq!(s.cache_control,"no-store");assert_eq!(s.no_sniff,"nosniff");
        assert!(s.content_security_policy.contains("script-src 'none'")&&s.content_security_policy.contains(&doc));
        assert!(get(&mut g,TOP,&shell).is_none());
        assert!(get(&mut g,CHILD,&doc).is_none());
        assert!(navigate(&mut g,CHILD,&doc));
        assert!(get(&mut g,TOP,&doc).is_none());
        let d=get(&mut g,CHILD,&doc).unwrap();
        assert_eq!(d.resource,Resource::ExactArtifact);
        for rule in ["sandbox allow-scripts","script-src 'unsafe-inline'","style-src 'unsafe-inline'","connect-src 'none'","worker-src 'none'","frame-src 'none'","form-action 'none'","img-src 'none'","object-src 'none'","base-uri 'none'"] {assert!(d.content_security_policy.contains(rule),"{rule}");}
        assert!(!d.content_security_policy.contains("allow-same-origin")&&!d.content_security_policy.contains("unsafe-eval"));
        assert!(d.permissions_policy.contains("clipboard-write=()")&&d.permissions_policy.contains("camera=()"));
        assert!(d.content_security_policy.contains(&format!("frame-ancestors {}",g.routes.origin)));
        assert_eq!(g.state,State::Running);
        for frame in [TOP,CHILD,Frame{id:3,parent:Some(CHILD.id)}]{for uri in [&doc,&shell]{
            assert!(!navigate(&mut g,frame,uri));assert!(get(&mut g,frame,uri).is_none());
        }}
    }
    #[test] fn rejects_every_wrong_origin_method_frame_source_and_redirect() {
        let (_epoch,mut g)=gate();let shell=g.routes.shell.clone();let doc=g.routes.document.clone();
        assert!(!g.navigation(Navigation{frame:TOP,uri:&shell,redirected:true},Instant::now()));
        assert!(!navigate(&mut g,CHILD,&shell));
        assert!(navigate(&mut g,TOP,&shell));
        for uri in ["file:///etc/passwd","https://litshop.localhost/browser.html","https://example.invalid/","data:text/html,evil","javascript:alert(1)","blob:https://example.invalid/token","ws://127.0.0.1:1",&format!("{shell}?a=1"),&format!("{shell}#fragment"),&format!("{shell}/"),&shell.replace("https:","http:"),&shell.replace("/shell","/%73hell"),&shell.replace(".invalid",".invalid:443"),&shell.replace("https://","https://user@")] {assert!(get(&mut g,TOP,uri).is_none(),"{uri}");}
        for source in [Source::Subresource,Source::Worker,Source::Other]{
            assert!(g.request(Request{frame:TOP,uri:&shell,method:"GET",body_bytes:0,source},Instant::now()).is_none());
        }
        for (method,body_bytes) in [("POST",0),("HEAD",0),("get",0),("GET",1),("OPTIONS",0)]{
            assert!(g.request(Request{frame:TOP,uri:&shell,method,body_bytes,source:Source::DocumentNavigation},Instant::now()).is_none());
        }
        assert!(get(&mut g,CHILD,&shell).is_none());
        assert!(get(&mut g,TOP,&shell).is_some());
        for wrong in [TOP,Frame{id:1,parent:Some(1)},Frame{id:0,parent:Some(1)},Frame{id:2,parent:None},Frame{id:2,parent:Some(3)}]{assert!(!navigate(&mut g,wrong,&doc));}
        assert!(navigate(&mut g,CHILD,&doc));
        assert!(get(&mut g,Frame{id:3,parent:Some(1)},&doc).is_none());
        assert!(get(&mut g,Frame{id:2,parent:Some(3)},&doc).is_none());
        assert!(get(&mut g,CHILD,&doc).is_some());
    }
    #[test] fn owner_replaced_closed_and_expired_mid_admission_invalidate() {
        let (epoch,mut g)=gate();let shell=g.routes.shell.clone();let doc=g.routes.document.clone();
        assert!(navigate(&mut g,TOP,&shell));drop(epoch);
        assert!(get(&mut g,TOP,&shell).is_none());assert_eq!(g.state,State::Closed);
        let (_epoch,mut g)=gate();
        assert!(navigate(&mut g,TOP,&shell));assert!(get(&mut g,TOP,&shell).is_some());
        assert!(navigate(&mut g,CHILD,&doc));g.close();
        assert!(get(&mut g,CHILD,&doc).is_none());assert_eq!(g.state,State::Closed);
        let (_epoch,mut g)=gate();assert!(navigate(&mut g,TOP,&shell));
        let deadline=g.expires;
        assert!(g.request(Request{frame:TOP,uri:&shell,method:"GET",body_bytes:0,source:Source::DocumentNavigation},deadline).is_none());assert_eq!(g.state,State::Closed);
        assert!(!navigate(&mut g,TOP,&shell));
    }
}
