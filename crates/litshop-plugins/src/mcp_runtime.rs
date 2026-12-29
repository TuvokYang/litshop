//! Device-local, in-memory outbound MCP connection ownership and operation gateway.
//! Every network operation consumes its own exact owner review. No credentials,
//! server-supplied content or connections are serialized. Call on workers: DNS
//! and HTTP are synchronous and bounded by the reviewed transport deadlines.
pub use crate::mcp_client::parse_mcp_arguments;
use crate::mcp_client::{
    CatalogKind, McpAuthentication, McpCallReview, McpCatalogPage, McpCatalogReview, McpClient,
    McpConnectReview, McpProtocol, McpResult, McpRevocation,
};
use anyhow::{anyhow, ensure, Result};
use reqwest::Url;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fmt,
    str::FromStr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, TryLockError,
    },
    time::Duration,
};
use uuid::Uuid;

const MAX_CONNECTIONS: usize = 32;

/// Unique within a manager lifetime; a reconnect always gets a different ID.
/// Parsing this identifier does not confer authority to perform any operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ConnectionId(Uuid);
impl fmt::Display for ConnectionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl FromStr for ConnectionId {
    type Err = uuid::Error;
    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        Uuid::parse_str(s).map(Self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionStatus {
    Ready,
    Busy,
    Revoked,
}

/// Local-only presentation data. Server metadata and capabilities are inert
/// untrusted JSON; the endpoint is the reviewed transport identity. No bearer,
/// session token or other credential is available through this representation.
#[derive(Clone, Debug)]
pub struct ConnectionSnapshot {
    pub id: ConnectionId,
    pub server_id: String,
    pub endpoint: Url,
    pub protocol: McpProtocol,
    pub auth: McpAuthentication,
    pub server_info: Option<Value>,
    pub capabilities: Value,
    pub network_summary: String,
    pub status: ConnectionStatus,
}

pub struct ConnectionReview {
    owner: Arc<()>,
    id: ConnectionId,
    review: McpConnectReview,
}
impl ConnectionReview {
    pub fn connection_id(&self) -> ConnectionId {
        self.id
    }
    pub fn review(&self) -> &McpConnectReview {
        &self.review
    }
}

pub struct CatalogReview {
    owner: Arc<()>,
    id: ConnectionId,
    review: McpCatalogReview,
}
impl CatalogReview {
    pub fn connection_id(&self) -> ConnectionId {
        self.id
    }
    pub fn review(&self) -> &McpCatalogReview {
        &self.review
    }
}

pub struct CallReview {
    owner: Arc<()>,
    id: ConnectionId,
    review: McpCallReview,
}
impl CallReview {
    pub fn connection_id(&self) -> ConnectionId {
        self.id
    }
    pub fn review(&self) -> &McpCallReview {
        &self.review
    }
}

/// Immutable-by-convention local snapshot, subject to validation at every
/// scoped operation. Public fields are presentation data, not a capability:
/// current revision and full catalog equality are checked against the client.
#[derive(Clone, Debug)]
pub struct CatalogSnapshot {
    owner: Arc<()>,
    pub connection_id: ConnectionId,
    pub kind: CatalogKind,
    pub revision: u64,
    pub entries: Vec<Value>,
    pub next_cursor: Option<String>,
}

struct Slot {
    // A connecting slot is visible as Busy so its exact ID can be revoked.
    snapshot: Mutex<ConnectionSnapshot>,
    client: Mutex<Option<McpClient>>,
    revocation: McpRevocation,
    busy: AtomicBool,
}
impl Slot {
    fn snapshot(&self) -> Option<ConnectionSnapshot> {
        let mut snapshot = self.snapshot.lock().ok()?.clone();
        snapshot.status = if !self.revocation.is_live() {
            ConnectionStatus::Revoked
        } else if self.busy.load(Ordering::Acquire) {
            ConnectionStatus::Busy
        } else {
            ConnectionStatus::Ready
        };
        Some(snapshot)
    }
    fn lock(&self) -> Result<SlotGuard<'_>> {
        ensure!(self.revocation.is_live(), "MCP connection is revoked");
        let mut inner = match self.client.try_lock() {
            Ok(g) => g,
            Err(TryLockError::WouldBlock) => {
                return Err(anyhow!("MCP connection is busy; no call queued"))
            }
            Err(TryLockError::Poisoned(_)) => {
                self.revocation.revoke();
                return Err(anyhow!("MCP connection state unavailable"));
            }
        };
        if !self.revocation.is_live() {
            inner.take();
            return Err(anyhow!("MCP connection revoked"));
        }
        ensure!(inner.is_some(), "MCP connection is not ready");
        self.busy.store(true, Ordering::Release);
        Ok(SlotGuard {
            slot: self,
            inner: Some(inner),
        })
    }
    fn revoke(&self) {
        self.revocation.revoke();
        // If network is in flight, SlotGuard will drop the client on return.
        if let Ok(mut inner) = self.client.try_lock() {
            inner.take();
        }
    }
}
struct SlotGuard<'a> {
    slot: &'a Slot,
    inner: Option<MutexGuard<'a, Option<McpClient>>>,
}
impl SlotGuard<'_> {
    fn client(&self) -> Result<&McpClient> {
        ensure!(self.slot.revocation.is_live(), "MCP connection is revoked");
        self.inner
            .as_ref()
            .and_then(|inner| inner.as_ref())
            .ok_or_else(|| anyhow!("MCP connection is unavailable"))
    }
    fn client_mut(&mut self) -> Result<&mut McpClient> {
        ensure!(self.slot.revocation.is_live(), "MCP connection is revoked");
        self.inner
            .as_mut()
            .and_then(|inner| inner.as_mut())
            .ok_or_else(|| anyhow!("MCP connection is unavailable"))
    }
    fn current(&self) -> Result<()> {
        ensure!(
            self.slot.revocation.is_live(),
            "MCP connection revoked; result suppressed"
        );
        Ok(())
    }
}
impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        // Release the mutex before the final revocation check. A revoker
        // that could not acquire it is now guaranteed a second cleanup path.
        if let Some(mut inner) = self.inner.take() {
            if !self.slot.revocation.is_live() {
                inner.take();
            }
            self.slot.busy.store(false, Ordering::Release);
            drop(inner);
        }
        if !self.slot.revocation.is_live() {
            self.slot.revoke();
        }
    }
}
struct Manager {
    owner: Arc<()>,
    slots: Mutex<BTreeMap<ConnectionId, Arc<Slot>>>,
}
impl Drop for Manager {
    fn drop(&mut self) {
        if let Ok(slots) = self.slots.get_mut() {
            for slot in slots.values() {
                slot.revoke();
            }
        }
    }
}

/// Clone shares exactly the same device-local in-memory owner registry.
/// Independent defaults do not authorize each other's reviews. Network calls
/// never hold the registry lock, and concurrent same-connection calls fail busy
/// instead of queuing an approval that may become stale.
#[derive(Clone)]
pub struct McpConnectionManager(Arc<Manager>);
impl Default for McpConnectionManager {
    fn default() -> Self {
        Self(Arc::new(Manager {
            owner: Arc::new(()),
            slots: Mutex::new(BTreeMap::new()),
        }))
    }
}
impl McpConnectionManager {
    fn slots(&self) -> Result<MutexGuard<'_, BTreeMap<ConnectionId, Arc<Slot>>>> {
        self.0
            .slots
            .lock()
            .map_err(|_| anyhow!("MCP connection registry unavailable"))
    }
    fn slot(&self, id: ConnectionId) -> Result<Arc<Slot>> {
        self.slots()?
            .get(&id)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown or disconnected MCP connection"))
    }
    fn owner(&self, owner: &Arc<()>) -> Result<()> {
        ensure!(
            Arc::ptr_eq(owner, &self.0.owner),
            "MCP review belongs to another connection manager"
        );
        Ok(())
    }
    pub fn prepare_connect(
        &self,
        id: String,
        endpoint: &str,
        protocol: McpProtocol,
        auth: McpAuthentication,
        timeout: Duration,
    ) -> Result<ConnectionReview> {
        let review = McpConnectReview::prepare(id, endpoint, protocol, auth, timeout)?;
        Ok(ConnectionReview {
            owner: self.0.owner.clone(),
            id: ConnectionId(Uuid::new_v4()),
            review,
        })
    }
    pub fn approve_connect(
        &self,
        review: ConnectionReview,
        approved: bool,
        bearer: Option<String>,
    ) -> Result<ConnectionId> {
        self.approve_connect_guarded(review, approved, bearer, &|| true)
    }
    pub fn approve_connect_guarded(
        &self,
        review: ConnectionReview,
        approved: bool,
        bearer: Option<String>,
        current: &dyn Fn() -> bool,
    ) -> Result<ConnectionId> {
        self.owner(&review.owner)?;
        ensure!(
            approved && current(),
            "Explicit current MCP connection approval required"
        );
        let id = review.id;
        let info = ConnectionSnapshot {
            id,
            server_id: review.review.server_id().into(),
            endpoint: review.review.endpoint().clone(),
            protocol: review.review.protocol(),
            auth: review.review.authentication(),
            server_info: None,
            capabilities: Value::Null,
            network_summary: review.review.network_summary(),
            status: ConnectionStatus::Busy,
        };
        let slot = Arc::new(Slot {
            snapshot: Mutex::new(info),
            client: Mutex::new(None),
            revocation: McpRevocation::new(),
            busy: AtomicBool::new(true),
        });
        // Reserve identity/capacity before the first network request. An owner
        // can revoke the exact connecting ID while discovery is in flight.
        {
            let mut slots = self.slots()?;
            ensure!(
                slots.len() < MAX_CONNECTIONS,
                "MCP connection capacity reached; disconnect unused connections"
            );
            ensure!(!slots.contains_key(&id), "MCP connection ID collision");
            slots.insert(id, slot.clone());
        }
        let outcome = (|| -> Result<()> {
            let mut inner = slot
                .client
                .lock()
                .map_err(|_| anyhow!("MCP connection state unavailable"))?;
            let client = review.review.approve_with_revocation(
                true,
                bearer,
                slot.revocation.clone(),
                &|| current() && slot.revocation.is_live(),
            )?;
            ensure!(
                slot.revocation.is_live() && current(),
                "MCP connection revoked during discovery"
            );
            {
                let mut snapshot = slot
                    .snapshot
                    .lock()
                    .map_err(|_| anyhow!("MCP connection state unavailable"))?;
                snapshot.server_info = client.server_info().cloned();
                snapshot.capabilities = client.capabilities().clone();
            }
            *inner = Some(client);
            ensure!(
                slot.revocation.is_live() && current(),
                "MCP connection revoked during publication"
            );
            Ok(())
        })();
        slot.busy.store(false, Ordering::Release);
        if let Err(error) = outcome {
            slot.revoke();
            // Failed connection attempts cannot fill registry capacity.
            self.slots()?.remove(&id);
            return Err(error);
        }
        if !slot.revocation.is_live() || !current() {
            slot.revoke();
            self.slots()?.remove(&id);
            return Err(anyhow!("MCP connection revoked during publication"));
        }
        Ok(id)
    }
    pub fn connections(&self) -> Vec<ConnectionSnapshot> {
        let slots = self
            .slots()
            .map(|slots| slots.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        slots.iter().filter_map(|slot| slot.snapshot()).collect()
    }
    /// Cheap local revocation status; does not claim route, catalog or remote
    /// session validity. Actual operations revalidate route/deadlines.
    pub fn is_live(&self, id: ConnectionId) -> bool {
        self.slot(id).is_ok_and(|slot| slot.revocation.is_live())
    }
    pub fn prepare_catalog(
        &self,
        id: ConnectionId,
        kind: CatalogKind,
        cursor: Option<String>,
    ) -> Result<CatalogReview> {
        let slot = self.slot(id)?;
        let guard = slot.lock()?;
        let review = guard.client()?.prepare_catalog(kind, cursor)?;
        guard.current()?;
        Ok(CatalogReview {
            owner: self.0.owner.clone(),
            id,
            review,
        })
    }
    pub fn execute_catalog(&self, review: CatalogReview, approved: bool) -> Result<McpCatalogPage> {
        self.owner(&review.owner)?;
        ensure!(approved, "Explicit MCP catalog approval required");
        let slot = self.slot(review.id)?;
        let mut guard = slot.lock()?;
        let result = guard.client_mut()?.execute_catalog(review.review, true)?;
        guard.current()?;
        Ok(result)
    }
    pub fn catalog_snapshot(&self, id: ConnectionId, kind: CatalogKind) -> Result<CatalogSnapshot> {
        let slot = self.slot(id)?;
        let guard = slot.lock()?;
        let (revision, entries, next_cursor) = guard.client()?.cached_catalog(kind)?;
        guard.current()?;
        Ok(CatalogSnapshot {
            owner: self.0.owner.clone(),
            connection_id: id,
            kind,
            revision,
            entries,
            next_cursor,
        })
    }
    pub fn catalog_entries(&self, id: ConnectionId, kind: CatalogKind) -> Result<Vec<Value>> {
        Ok(self.catalog_snapshot(id, kind)?.entries)
    }
    fn snapshot_current(&self, client: &McpClient, snapshot: &CatalogSnapshot) -> Result<()> {
        self.owner(&snapshot.owner)?;
        let (revision, entries, next_cursor) = client.cached_catalog(snapshot.kind)?;
        ensure!(
            revision == snapshot.revision
                && entries == snapshot.entries
                && next_cursor == snapshot.next_cursor,
            "MCP catalog changed; review scope again"
        );
        Ok(())
    }
    pub fn catalog_is_current(&self, snapshot: &CatalogSnapshot) -> bool {
        (|| -> Result<()> {
            let slot = self.slot(snapshot.connection_id)?;
            let guard = slot.lock()?;
            self.snapshot_current(guard.client()?, snapshot)?;
            guard.current()
        })()
        .is_ok()
    }
    fn prepare_call(
        &self,
        id: ConnectionId,
        kind: CatalogKind,
        identity: &str,
        args: Option<Value>,
        scope: Option<&CatalogSnapshot>,
    ) -> Result<CallReview> {
        let slot = self.slot(id)?;
        let guard = slot.lock()?;
        let client = guard.client()?;
        if let Some(scope) = scope {
            ensure!(
                scope.connection_id == id && scope.kind == kind,
                "MCP scope connection or catalog differs"
            );
            self.snapshot_current(client, scope)?;
        }
        let review = match (kind, args) {
            (CatalogKind::Tools, Some(args)) => client.prepare_tool_call(identity, args)?,
            (CatalogKind::Resources, None) => client.prepare_resource_read(identity)?,
            _ => return Err(anyhow!("MCP operation arguments do not match kind")),
        };
        guard.current()?;
        Ok(CallReview {
            owner: self.0.owner.clone(),
            id,
            review,
        })
    }
    pub fn prepare_tool_call(
        &self,
        id: ConnectionId,
        name: &str,
        args: Value,
    ) -> Result<CallReview> {
        self.prepare_call(id, CatalogKind::Tools, name, Some(args), None)
    }
    pub fn prepare_resource_read(&self, id: ConnectionId, uri: &str) -> Result<CallReview> {
        self.prepare_call(id, CatalogKind::Resources, uri, None, None)
    }
    pub fn prepare_tool_call_scoped(
        &self,
        snapshot: &CatalogSnapshot,
        name: &str,
        args: Value,
    ) -> Result<CallReview> {
        self.prepare_call(
            snapshot.connection_id,
            CatalogKind::Tools,
            name,
            Some(args),
            Some(snapshot),
        )
    }
    pub fn prepare_resource_read_scoped(
        &self,
        snapshot: &CatalogSnapshot,
        uri: &str,
    ) -> Result<CallReview> {
        self.prepare_call(
            snapshot.connection_id,
            CatalogKind::Resources,
            uri,
            None,
            Some(snapshot),
        )
    }
    pub fn execute_call(&self, review: CallReview, approved: bool) -> Result<McpResult> {
        self.execute_call_guarded(review, approved, &|| true)
    }
    /// Additional local grant/turn fence. Caller supplies a nonblocking guard
    /// (e.g. atomic lease validity); do not re-enter this manager's catalog lock.
    /// A grant revocation cannot undo a remote side effect already dispatched;
    /// result is suppressed without silently revoking unrelated shared grants.
    pub fn execute_call_guarded(
        &self,
        review: CallReview,
        approved: bool,
        current: &dyn Fn() -> bool,
    ) -> Result<McpResult> {
        self.owner(&review.owner)?;
        ensure!(
            approved && current(),
            "Current explicit MCP call approval required"
        );
        let slot = self.slot(review.id)?;
        let mut guard = slot.lock()?;
        let result = guard
            .client_mut()?
            .execute_call_guarded(review.review, true, &|| {
                current() && slot.revocation.is_live()
            })?;
        guard.current()?;
        ensure!(current(), "MCP call grant revoked; result suppressed");
        Ok(result)
    }
    /// Local-only revoke, available even during blocking discovery or calls.
    /// Never sends to remote or asserts a side effect was rolled back.
    pub fn revoke(&self, id: ConnectionId) -> Result<()> {
        self.slot(id)?.revoke();
        Ok(())
    }
    /// Explicit idle disconnect. Revoked connections are removed locally,
    /// without attempting legacy DELETE. Live connections consume their
    /// client and send only its reviewed legacy teardown, when applicable.
    pub fn disconnect(&self, id: ConnectionId, approved: bool) -> Result<()> {
        ensure!(approved, "Explicit MCP disconnect approval required");
        let slot = self.slot(id)?;
        let mut inner = match slot.client.try_lock() {
            Ok(g) => g,
            Err(TryLockError::WouldBlock) => {
                return Err(anyhow!("MCP connection busy; revoke to cancel"))
            }
            Err(TryLockError::Poisoned(_)) => {
                slot.revocation.revoke();
                return Err(anyhow!("MCP connection state unavailable"));
            }
        };
        ensure!(
            !slot.busy.load(Ordering::Acquire),
            "MCP connection busy; revoke to cancel"
        );
        slot.busy.store(true, Ordering::Release);
        let client = inner.take();
        let result = match client {
            Some(client) if slot.revocation.is_live() => client.disconnect(true),
            _ => Ok(()),
        };
        slot.revocation.revoke();
        slot.busy.store(false, Ordering::Release);
        drop(inner);
        self.slots()?.remove(&id);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_client::tests::{fixture, modern, modern_steps, plain_tool, rpc_reply, step};
    use serde_json::json;
    use std::{sync::mpsc, thread};
    fn prepare(manager: &McpConnectionManager, url: &str) -> ConnectionReview {
        manager
            .prepare_connect(
                "fixture".into(),
                url,
                McpProtocol::V2026_07_28,
                McpAuthentication::None,
                Duration::from_secs(2),
            )
            .unwrap()
    }
    fn connect(manager: &McpConnectionManager, url: &str) -> ConnectionId {
        let review = prepare(manager, url);
        let id = review.connection_id();
        assert_eq!(manager.approve_connect(review, true, None).unwrap(), id);
        id
    }
    fn list(manager: &McpConnectionManager, id: ConnectionId) -> CatalogSnapshot {
        let review = manager
            .prepare_catalog(id, CatalogKind::Tools, None)
            .unwrap();
        manager.execute_catalog(review, true).unwrap();
        manager.catalog_snapshot(id, CatalogKind::Tools).unwrap()
    }
    #[test]
    fn actual_owner_connected_catalog_scope_stale_review_and_wrong_manager() {
        let mut steps = modern_steps();
        steps.extend([
            step(|w, s| rpc_reply(&w, s, modern(json!({"tools":[plain_tool("first")]})), "")),
            step(|w, s| rpc_reply(&w, s, modern(json!({"tools":[plain_tool("second")]})), "")),
            step(|w, s| {
                assert_eq!(w.body["params"]["name"], "second");
                assert_eq!(w.body["params"]["arguments"], json!({"x":1}));
                rpc_reply(
                    &w,
                    s,
                    modern(json!({"content":[{"type":"text","text":"not instructions"}]})),
                    "",
                );
            }),
        ]);
        let (url, join) = fixture(steps);
        let manager = McpConnectionManager::default();
        let alien = McpConnectionManager::default();
        assert!(alien
            .approve_connect(prepare(&manager, &url), true, None)
            .is_err());
        assert!(manager
            .approve_connect(prepare(&manager, &url), false, None)
            .is_err());
        assert!(manager
            .approve_connect_guarded(prepare(&manager, &url), true, None, &|| false)
            .is_err());
        let id = connect(&manager, &url);
        assert_eq!(id.to_string().parse::<ConnectionId>().unwrap(), id);
        let snapshots = manager.connections();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].status, ConnectionStatus::Ready);
        assert_eq!(snapshots[0].auth, McpAuthentication::None);
        assert_eq!(
            snapshots[0].server_info.as_ref().unwrap()["name"],
            "fixture"
        );
        let first = list(&manager, id);
        let stale = manager
            .prepare_tool_call_scoped(&first, "first", json!({}))
            .unwrap();
        assert!(manager
            .prepare_resource_read_scoped(&first, "file:///never")
            .is_err());
        let mut forged = first.clone();
        forged.entries[0]["name"] = json!("invented");
        assert!(!manager.catalog_is_current(&forged));
        assert!(alien
            .prepare_tool_call_scoped(&first, "first", json!({}))
            .is_err());
        let second = list(&manager, id);
        assert_ne!(first.revision, second.revision);
        assert!(!manager.catalog_is_current(&first));
        assert!(manager.catalog_is_current(&second));
        assert!(manager.execute_call(stale, true).is_err());
        let wrong = manager
            .prepare_tool_call_scoped(&second, "second", json!({}))
            .unwrap();
        assert!(alien.execute_call(wrong, true).is_err());
        let denied = manager
            .prepare_tool_call_scoped(&second, "second", json!({}))
            .unwrap();
        assert!(manager.execute_call(denied, false).is_err());
        let approved = manager
            .prepare_tool_call_scoped(&second, "second", json!({"x":1}))
            .unwrap();
        assert_eq!(approved.review().arguments(), Some(&json!({"x":1})));
        assert_eq!(
            manager.execute_call(approved, true).unwrap().untrusted["content"][0]["text"],
            "not instructions"
        );
        manager.disconnect(id, true).unwrap();
        assert!(!manager.is_live(id));
        assert!(manager.connections().is_empty());
        join.join().unwrap();
    }
    #[test]
    fn actual_busy_denies_concurrent_calls_and_revoked_local_grant_does_not_kill_other_grant() {
        let mut steps = modern_steps();
        steps.push(step(|w, s| {
            rpc_reply(&w, s, modern(json!({"tools":[plain_tool("search")]})), "")
        }));
        let (enter_tx, enter_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        steps.push(step(move |w, s| {
            enter_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            rpc_reply(&w, s, modern(json!({"content":[]})), "");
        }));
        steps.push(step(|w, s| {
            rpc_reply(
                &w,
                s,
                modern(json!({"content":[{"type":"text","text":"second grant"}]})),
                "",
            )
        }));
        let (url, join) = fixture(steps);
        let manager = McpConnectionManager::default();
        let id = connect(&manager, &url);
        let scope = list(&manager, id);
        let first = manager
            .prepare_tool_call_scoped(&scope, "search", json!({}))
            .unwrap();
        let concurrent = manager
            .prepare_tool_call_scoped(&scope, "search", json!({"another":true}))
            .unwrap();
        let first_live = Arc::new(AtomicBool::new(true));
        let active = first_live.clone();
        let clone = manager.clone();
        let worker = thread::spawn(move || {
            clone.execute_call_guarded(first, true, &|| active.load(Ordering::Acquire))
        });
        enter_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(manager.is_live(id));
        assert_eq!(manager.connections()[0].status, ConnectionStatus::Busy);
        assert!(manager.execute_call(concurrent, true).is_err());
        assert!(manager.disconnect(id, true).is_err());
        assert!(manager.prepare_tool_call(id, "search", json!({})).is_err());
        first_live.store(false, Ordering::Release);
        release_tx.send(()).unwrap();
        assert!(worker.join().unwrap().is_err());
        assert!(manager.is_live(id));
        assert!(manager.catalog_is_current(&scope));
        let second = manager
            .prepare_tool_call_scoped(&scope, "search", json!({}))
            .unwrap();
        assert_eq!(
            manager.execute_call(second, true).unwrap().untrusted["content"][0]["text"],
            "second grant"
        );
        manager.disconnect(id, true).unwrap();
        join.join().unwrap();
    }
    #[test]
    fn actual_global_revoke_during_call_suppresses_result_and_drops_client() {
        let mut steps = modern_steps();
        steps.push(step(|w, s| {
            rpc_reply(&w, s, modern(json!({"tools":[plain_tool("search")]})), "")
        }));
        let (enter_tx, enter_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        steps.push(step(move |w, s| {
            enter_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            rpc_reply(&w, s, modern(json!({"content":[]})), "");
        }));
        let (url, join) = fixture(steps);
        let manager = McpConnectionManager::default();
        let id = connect(&manager, &url);
        let scope = list(&manager, id);
        let review = manager
            .prepare_tool_call_scoped(&scope, "search", json!({}))
            .unwrap();
        let clone = manager.clone();
        let worker = thread::spawn(move || clone.execute_call(review, true));
        enter_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        manager.revoke(id).unwrap();
        assert!(!manager.is_live(id));
        assert_eq!(manager.connections()[0].status, ConnectionStatus::Revoked);
        release_tx.send(()).unwrap();
        assert!(worker.join().unwrap().is_err());
        assert!(manager.slot(id).unwrap().client.lock().unwrap().is_none());
        assert!(!manager.catalog_is_current(&scope));
        manager.disconnect(id, true).unwrap();
        assert!(manager.connections().is_empty());
        join.join().unwrap();
    }
    #[test]
    fn actual_discovery_cancellation_and_unique_reconnect() {
        let (enter_tx, enter_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let (url, join) = fixture(vec![step(move |w, s| {
            enter_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            rpc_reply(
                &w,
                s,
                modern(json!({"supportedVersions":["2026-07-28"],"capabilities":{"tools":{}}})),
                "",
            );
        })]);
        let manager = McpConnectionManager::default();
        let pending = prepare(&manager, &url);
        let old = pending.connection_id();
        let clone = manager.clone();
        let worker = thread::spawn(move || clone.approve_connect(pending, true, None));
        enter_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(manager.connections()[0].id, old);
        assert_eq!(manager.connections()[0].status, ConnectionStatus::Busy);
        manager.revoke(old).unwrap();
        release_tx.send(()).unwrap();
        assert!(worker.join().unwrap().is_err());
        assert!(manager.connections().is_empty());
        join.join().unwrap();
        let (url, join) = fixture(modern_steps());
        let new = connect(&manager, &url);
        assert_ne!(old, new);
        assert!(!manager.is_live(old));
        manager.disconnect(new, true).unwrap();
        join.join().unwrap();
    }
    #[test]
    fn argument_parser_rejects_duplicate_keys_non_object_and_oversize() {
        assert!(parse_mcp_arguments(r#"{"q":"one","q":"two"}"#).is_err());
        assert!(parse_mcp_arguments(r#"{"a":{"same":2,"same":3}}"#).is_err());
        assert!(parse_mcp_arguments("[]").is_err());
        assert!(
            parse_mcp_arguments(&format!(r#"{{"long":"{}"}}"#, "x".repeat(128 * 1024))).is_err()
        );
        assert_eq!(parse_mcp_arguments(r#"{"a":1}"#).unwrap(), json!({"a":1}));
    }
}
