//! Pure bounded route and viewport contract. No file, daemon, network or tool I/O.
pub const ENTRY: &str = "/browser.html";
pub const SCHEME: &str = "litshop";
pub const ORIGIN: &str = "https://litshop.localhost";
pub const MAX_BODY: usize = 16 * 1024;
pub const MAX_REPLY: usize = 1024 * 1024;
pub const MAX_PENDING: usize = 8;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ReadRoute {
    Capabilities, Library, SealedResults, SealedResultsPage, LibrarySelect,
    Research, ResearchSelect, Task, TaskDetails, Evidence, Events,
    Coordinator, CoordinatorHistory, TaskHistory, Handoffs, HandoffDetail,
    Chats, ChatsPage, ChatHistory, ClearSelection,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum RequestKind<'a> { Asset(&'a str), AssetVersion, Read(ReadRoute) }

/// Authority and scheme have already been checked by the native transport.
/// Only exact names are accepted. Never turn a URL into a filesystem path.
/// The returned asset name still needs a compiled-table exact match.
pub fn classify<'a>(method: &str, path: &'a str, query: Option<&str>,
                    preview: bool, json: bool, body_bytes: usize) -> Option<RequestKind<'a>> {
    use ReadRoute::*;
    if body_bytes > MAX_BODY { return None; }
    if let Some(route) = path.strip_prefix("/api/preview/") {
        if query.is_some() || !preview { return None; }
        let get = method == "GET" && body_bytes == 0;
        let post = method == "POST" && json && body_bytes > 0;
        return match (route, get, post) {
            ("assets-version", true, _) => Some(RequestKind::AssetVersion),
            ("capabilities", true, _) => Some(RequestKind::Read(Capabilities)),
            ("library", true, _) => Some(RequestKind::Read(Library)),
            ("library/results", true, _) => Some(RequestKind::Read(SealedResults)),
            ("research", true, _) => Some(RequestKind::Read(Research)),
            ("chats", true, _) => Some(RequestKind::Read(Chats)),
            ("library/results/page", _, true) => Some(RequestKind::Read(SealedResultsPage)),
            ("library/select", _, true) => Some(RequestKind::Read(LibrarySelect)),
            ("research/select", _, true) => Some(RequestKind::Read(ResearchSelect)),
            ("research/task", _, true) => Some(RequestKind::Read(Task)),
            ("research/task-details", _, true) => Some(RequestKind::Read(TaskDetails)),
            ("research/evidence", _, true) => Some(RequestKind::Read(Evidence)),
            ("research/events", _, true) => Some(RequestKind::Read(Events)),
            ("research/coordinator", _, true) => Some(RequestKind::Read(Coordinator)),
            ("research/coordinator-history", _, true) => Some(RequestKind::Read(CoordinatorHistory)),
            ("research/task-history", _, true) => Some(RequestKind::Read(TaskHistory)),
            ("research/handoffs", _, true) => Some(RequestKind::Read(Handoffs)),
            ("research/handoff-detail", _, true) => Some(RequestKind::Read(HandoffDetail)),
            ("chats/page", _, true) => Some(RequestKind::Read(ChatsPage)),
            ("chats/read", _, true) => Some(RequestKind::Read(ChatHistory)),
            ("clear", _, true) => Some(RequestKind::Read(ClearSelection)),
            _ => None, // notably chats/create, arbitrary daemon RPC and writes
        };
    }
    if method != "GET" || body_bytes != 0 { return None; }
    let leaf = path.strip_prefix('/')?;
    let leaf_name = leaf.strip_prefix("icons/").unwrap_or(leaf);
    if leaf_name.is_empty() || leaf_name.contains("..") ||
        !leaf_name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return None;
    }
    if let Some(q) = query {
        let hash = q.strip_prefix("v=")?;
        if !leaf.ends_with(".css") || hash.len() != 64 ||
            !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return None;
        }
    }
    Some(RequestKind::Asset(leaf))
}

/// Physical *client* rectangle computed from measured GPUI logical endpoints.
/// Round endpoints, rather than rounding position and size independently.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PhysicalBounds { pub x: i32, pub y: i32, pub width: u32, pub height: u32 }
pub fn measure(rect: [f64; 4], scale: f64, client: [u32; 2]) -> Option<PhysicalBounds> {
    if !scale.is_finite() || !(0.25..=8.0).contains(&scale) ||
        !rect.iter().all(|x| x.is_finite()) ||
        client.iter().any(|x| *x == 0 || *x > i32::MAX as u32) { return None; }
    let edge = |x: f64, max: u32| (x * scale).round().clamp(0.0, max as f64) as i32;
    let x = edge(rect[0], client[0]); let y = edge(rect[1], client[1]);
    let r = edge(rect[2], client[0]); let b = edge(rect[3], client[1]);
    if r <= x || b <= y { return None; }
    Some(PhysicalBounds{x,y,width:(r-x) as u32,height:(b-y) as u32})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_read_routes_no_generic_mutation() {
        assert_eq!(classify("POST","/api/preview/library/select",None,true,true,2),
                   Some(RequestKind::Read(ReadRoute::LibrarySelect)));
        for route in ["chats/create","tools/run","research/task/../task","%63apabilities"] {
            let p = format!("/api/preview/{route}");
            assert_eq!(classify("POST",&p,None,true,true,2),None);
        }
        assert_eq!(classify("GET","/api/preview/library",None,false,false,0),None);
        assert_eq!(classify("POST","/api/preview/library/select",None,true,false,2),None);
        assert_eq!(classify("POST","/api/preview/library/select",None,true,true,MAX_BODY+1),None);
        assert_eq!(classify("GET","/api/preview/library",Some("x=1"),true,false,0),None);
    }
    #[test]
    fn reject_path_aliases_and_queries() {
        for path in ["/../secret", "/icons/../browser.js", "/icons/%2e%2e", "/file:///C:/x", "//browser.html"] {
            assert_eq!(classify("GET",path,None,false,false,0),None);
        }
        assert_eq!(classify("GET","/browser.css",Some(&format!("v={}","a".repeat(64))),false,false,0),
                   Some(RequestKind::Asset("browser.css")));
        assert_eq!(classify("GET","/browser.js",Some("v=x"),false,false,0),None);
    }
    #[test]
    fn physical_bounds_one_scaling_and_clipping() {
        for scale in [1.0,1.25,1.5] {
            let client = [(1280.0*scale) as u32,(850.0*scale) as u32];
            let b = measure([297.,34.,1280.,826.],scale,client).unwrap();
            assert_eq!(b.x,(297.0*scale).round() as i32);
            assert_eq!(b.width+b.x as u32,client[0]);
        }
        assert_eq!(measure([-20.,0.,999.,80.],1.0,[100,80]).unwrap().width,100);
        assert!(measure([1.,1.,1.,8.],1.,[100,100]).is_none());
        assert!(measure([0.,0.,100.,100.],f64::NAN,[100,100]).is_none());
    }
}
