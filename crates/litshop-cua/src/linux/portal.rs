//! Only the existing desktop's local Unix D-Bus connection and exact
//! selected-window ScreenCast workflow are used. No auto-activation, system
//! bus, global screenshot, accessibility enumeration or RemoteDesktop input.
use crate::CallContext;
use anyhow::{anyhow, bail, ensure, Result};
use async_io::Timer;
use futures_lite::{future, StreamExt};
use std::{
    collections::HashMap,
    future::Future,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zbus::{
    address::{transport::UnixSocket, Transport},
    connection::Builder,
    proxy::{Builder as ProxyBuilder, CacheProperties},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
    Address, Connection, Proxy,
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const SCREEN: &str = "org.freedesktop.portal.ScreenCast";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const A11Y: &str = "org.a11y.Bus";
const A11Y_PATH: &str = "/org/a11y/bus";
const A11Y_STATUS: &str = "org.a11y.Status";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const WINDOW: u32 = 2;
const HIDDEN: u32 = 1;
const PROBE_MAX: Duration = Duration::from_secs(3);
const SELECT_MAX: Duration = Duration::from_secs(90);
const CLOSE_MAX: Duration = Duration::from_millis(400);
const SMALL_REPLY_BYTES: usize = 4096;
const RESPONSE_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeState {
    Unavailable,
    Unknown,
    Present,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortalVersion {
    pub version: u32,
    /// The reported interface bit mask, not a user grant.
    pub available_types: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinuxDiagnostics {
    pub session_bus: ProbeState,
    pub desktop_portal: ProbeState,
    pub screen_cast: Option<PortalVersion>,
    pub window_selection_candidate: bool,
    pub remote_desktop: Option<PortalVersion>,
    pub at_spi_launcher: ProbeState,
    pub accessibility_enabled: Option<bool>,
}
impl Default for LinuxDiagnostics {
    fn default() -> Self {
        Self {
            session_bus: ProbeState::Unknown,
            desktop_portal: ProbeState::Unknown,
            screen_cast: None,
            window_selection_candidate: false,
            remote_desktop: None,
            at_spi_launcher: ProbeState::Unknown,
            accessibility_enabled: None,
        }
    }
}
/// No native handle or stream ID is exported as an Agent-accessible surface.
/// The exact issued identity is bound privately to this single-use receipt;
/// only after confirmed close can the owner see a successful selection trial.
pub struct WindowSelectionReceipt {
    portal_version: u32,
    session_handle: OwnedObjectPath,
    portal_owner: String,
    node_id: u32,
    serial: Option<u64>,
}
impl WindowSelectionReceipt {
    pub fn portal_version(&self) -> u32 {
        self.portal_version
    }
    pub fn window_selected_and_closed(&self) -> bool {
        // Private identity must have passed exact validation on issuance.
        self.node_id != 0
            && self.portal_owner.starts_with(':')
            && self
                .session_handle
                .as_str()
                .starts_with("/org/freedesktop/portal/desktop/session/")
            && (self.portal_version < 6 || self.serial.is_some())
    }
}

type Fields = HashMap<String, OwnedValue>;
type Options<'a> = HashMap<&'static str, Value<'a>>;

struct Budget<'a> {
    until: Instant,
    current: &'a dyn Fn() -> bool,
}
impl<'a> Budget<'a> {
    fn new(max: Duration, current: &'a dyn Fn() -> bool) -> Self {
        Self {
            until: Instant::now() + max,
            current,
        }
    }
    fn check(&self) -> Result<()> {
        ensure!(
            (self.current)() && Instant::now() < self.until,
            "Linux portal operation expired or revoked"
        );
        Ok(())
    }
    async fn wait<T>(&self, f: impl Future<Output = Result<T>>) -> Result<T> {
        self.check()?;
        let result = future::race(f, async {
            loop {
                self.check()?;
                Timer::after(
                    self.until
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(25)),
                )
                .await;
            }
        })
        .await?;
        self.check()?;
        Ok(result)
    }
}
fn local_session_address() -> Result<Address> {
    // Reject explicit malformed/multiple/nonlocal transports; notably
    // unixexec and ibus can spawn programs in zbus. Do not use fallback.
    let addr = match std::env::var_os("DBUS_SESSION_BUS_ADDRESS") {
        Some(v) => {
            let v = v
                .to_str()
                .ok_or_else(|| anyhow!("Unsupported Linux session bus address"))?;
            ensure!(
                !v.contains(';') && v.len() <= 1024 && !v.chars().any(char::is_control),
                "Unsupported Linux session bus address"
            );
            v.parse::<Address>()
                .map_err(|_| anyhow!("Unsupported Linux session bus address"))?
        }
        None => Address::session().map_err(|_| anyhow!("Linux session bus unavailable"))?,
    };
    validate_local_address(&addr)?;
    Ok(addr)
}
fn validate_local_address(addr: &Address) -> Result<()> {
    ensure!(
        matches!(addr.transport(),Transport::Unix(u) if matches!(u.path(),UnixSocket::File(p) if p.is_absolute()) || matches!(u.path(),UnixSocket::Abstract(n) if !n.is_empty())),
        "Only local Unix session buses are supported"
    );
    Ok(())
}
async fn connect(addr: Address, b: &Budget<'_>) -> Result<Connection> {
    validate_local_address(&addr)?;
    b.wait(async {
        Builder::address(addr)?
            .auth_mechanism(zbus::AuthMechanism::External)
            .max_queued(16)
            .method_timeout(Duration::from_secs(2))
            .build()
            .await
            .map_err(|_| anyhow!("Linux session bus unavailable"))
    })
    .await
}
async fn proxy<'a>(
    conn: &Connection,
    dest: &'a str,
    path: &'a str,
    iface: &'a str,
) -> Result<Proxy<'a>> {
    Ok(ProxyBuilder::<Proxy<'a>>::new(conn)
        .destination(dest)?
        .path(path)?
        .interface(iface)?
        .cache_properties(CacheProperties::No)
        .build()
        .await?)
}
async fn owner(conn: &Connection, name: &str, b: &Budget<'_>) -> Result<Option<String>> {
    b.wait(async {
        let bus = proxy(conn, DBUS, DBUS_PATH, DBUS).await?;
        let reply = bus.call_method("GetNameOwner", &(name,)).await;
        match reply {
            Ok(reply) => {
                ensure!(
                    reply.body().len() <= SMALL_REPLY_BYTES,
                    "Desktop service reply too large"
                );
                let value: String = reply.body().deserialize()?;
                ensure!(
                    value.starts_with(':') && value.len() <= 128,
                    "Invalid service identity"
                );
                Ok(Some(value))
            }
            Err(zbus::Error::MethodError(n, ..))
                if n.as_str() == "org.freedesktop.DBus.Error.NameHasNoOwner" =>
            {
                Ok(None)
            }
            _ => bail!("Linux desktop service status unavailable"),
        }
    })
    .await
}
async fn property(
    conn: &Connection,
    owner: &str,
    path: &str,
    iface: &str,
    key: &str,
    b: &Budget<'_>,
) -> Result<OwnedValue> {
    ensure!(owner.starts_with(':'), "Non-pinned desktop service");
    b.wait(async {
        // Exact unique owner and one property, not GetAll or introspection.
        let p = proxy(conn, owner, path, PROPERTIES).await?;
        let reply = p
            .call_method("Get", &(iface, key))
            .await
            .map_err(|_| anyhow!("Linux desktop property unavailable"))?;
        ensure!(
            reply.body().len() <= SMALL_REPLY_BYTES
                && reply.header().sender().map(|v| v.as_str()) == Some(owner),
            "Invalid desktop property reply"
        );
        Ok(reply.body().deserialize()?)
    })
    .await
}
async fn portal_version(
    conn: &Connection,
    own: &str,
    iface: &str,
    types: &str,
    b: &Budget<'_>,
) -> Result<PortalVersion> {
    let version = u32::try_from(property(conn, own, DESKTOP, iface, "version", b).await?)?;
    let available_types = u32::try_from(property(conn, own, DESKTOP, iface, types, b).await?)?;
    ensure!(version > 0, "Invalid portal version");
    Ok(PortalVersion {
        version,
        available_types,
    })
}
async fn window_candidate(
    conn: &Connection,
    own: &str,
    v: PortalVersion,
    b: &Budget<'_>,
) -> Result<bool> {
    // v4+ supports explicit non-persistence; v3+ gives source_type.
    if v.version < 4 || v.available_types & WINDOW == 0 {
        return Ok(false);
    }
    let cursors =
        u32::try_from(property(conn, own, DESKTOP, SCREEN, "AvailableCursorModes", b).await?)?;
    Ok(cursors & HIDDEN != 0)
}
async fn pin_current(
    conn: &Connection,
    well_known: &str,
    expected: &str,
    b: &Budget<'_>,
) -> Result<()> {
    ensure!(
        owner(conn, well_known, b).await?.as_deref() == Some(expected),
        "Desktop service owner changed"
    );
    Ok(())
}
async fn diagnostics(conn: &Connection, b: &Budget<'_>) -> Result<LinuxDiagnostics> {
    let mut report = LinuxDiagnostics {
        session_bus: ProbeState::Present,
        ..Default::default()
    };
    match owner(conn, PORTAL, b).await {
        Ok(None) => report.desktop_portal = ProbeState::Unavailable,
        Ok(Some(own)) => {
            report.desktop_portal = ProbeState::Present;
            report.screen_cast = portal_version(conn, &own, SCREEN, "AvailableSourceTypes", b)
                .await
                .ok();
            report.remote_desktop = portal_version(conn, &own, REMOTE, "AvailableDeviceTypes", b)
                .await
                .ok();
            if let Some(v) = report.screen_cast {
                report.window_selection_candidate =
                    window_candidate(conn, &own, v, b).await.unwrap_or(false);
            }
            if pin_current(conn, PORTAL, &own, b).await.is_err() {
                report.desktop_portal = ProbeState::Unknown;
                report.screen_cast = None;
                report.remote_desktop = None;
                report.window_selection_candidate = false;
            }
        }
        Err(_) => {}
    }
    match owner(conn, A11Y, b).await {
        Ok(None) => report.at_spi_launcher = ProbeState::Unavailable,
        Ok(Some(own)) => {
            report.at_spi_launcher = ProbeState::Present;
            report.accessibility_enabled =
                property(conn, &own, A11Y_PATH, A11Y_STATUS, "IsEnabled", b)
                    .await
                    .ok()
                    .and_then(|v| bool::try_from(v).ok());
            if pin_current(conn, A11Y, &own, b).await.is_err() {
                report.at_spi_launcher = ProbeState::Unknown;
                report.accessibility_enabled = None;
            }
        }
        Err(_) => {}
    }
    b.check()?;
    Ok(report)
}
pub(super) fn probe(ctx: &CallContext) -> Result<LinuxDiagnostics> {
    let current = || ctx.check().is_ok();
    let b = Budget::new(ctx.remaining().min(PROBE_MAX), &current);
    match local_session_address() {
        Err(_) => {
            ctx.check()?;
            Ok(LinuxDiagnostics {
                session_bus: ProbeState::Unavailable,
                ..Default::default()
            })
        }
        Ok(addr) => async_io::block_on(async {
            let result = match connect(addr, &b).await {
                Ok(conn) => diagnostics(&conn, &b).await,
                Err(_) => Ok(LinuxDiagnostics {
                    session_bus: ProbeState::Unavailable,
                    ..Default::default()
                }),
            };
            ctx.check()?;
            result
        }),
    }
}
fn token() -> String {
    format!("litshop_{}", Uuid::new_v4().simple())
}
fn sender(conn: &Connection) -> Result<String> {
    let name = conn
        .unique_name()
        .ok_or_else(|| anyhow!("Missing D-Bus caller identity"))?
        .as_str();
    let value = name
        .strip_prefix(':')
        .ok_or_else(|| anyhow!("Invalid D-Bus caller identity"))?
        .replace('.', "_");
    ensure!(
        !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_'),
        "Invalid D-Bus caller identity"
    );
    Ok(value)
}
fn handle(kind: &str, sender: &str, token: &str) -> Result<OwnedObjectPath> {
    Ok(OwnedObjectPath::try_from(format!(
        "{DESKTOP}/{kind}/{sender}/{token}"
    ))?)
}
async fn close(conn: &Connection, own: &str, path: &OwnedObjectPath, iface: &str) -> Result<()> {
    // Cancellation bounds cleanup too. This dedicated connection vanishing
    // also closes every session created by it under the portal contract.
    let always = || true;
    let b = Budget::new(CLOSE_MAX, &always);
    b.wait(async {
        let p = proxy(conn, own, path.as_str(), iface).await?;
        let reply = p.call_method("Close", &()).await?;
        ensure!(
            reply.body().is_empty() && reply.header().sender().map(|v| v.as_str()) == Some(own),
            "Invalid portal close reply"
        );
        Ok(())
    })
    .await
}
enum Step<'a> {
    Create(&'a str),
    Select(&'a OwnedObjectPath),
    Start(&'a OwnedObjectPath),
}
async fn request(
    conn: &Connection,
    own: &str,
    sender: &str,
    step: Step<'_>,
    b: &Budget<'_>,
) -> Result<Fields> {
    let t = token();
    let expected = handle("request", sender, &t)?;
    let result = b
        .wait(async {
            pin_current(conn, PORTAL, own, b).await?;
            let p = proxy(conn, own, DESKTOP, SCREEN).await?;
            let r = proxy(conn, own, expected.as_str(), REQUEST).await?;
            // Subscribe before invocation, since the service may emit early.
            let mut signals = r.receive_signal("Response").await?;
            b.check()?;
            let mut options: Options<'_> =
                HashMap::from([("handle_token", Value::from(t.as_str()))]);
            let reply = match step {
                Step::Create(session_token) => {
                    options.insert("session_handle_token", Value::from(session_token));
                    p.call_method("CreateSession", &(options,)).await?
                }
                Step::Select(session) => {
                    options.insert("types", Value::from(WINDOW));
                    options.insert("multiple", Value::from(false));
                    options.insert("cursor_mode", Value::from(HIDDEN));
                    options.insert("persist_mode", Value::from(0u32));
                    p.call_method("SelectSources", &(session, options)).await?
                }
                Step::Start(session) => {
                    // An empty parent id is standard for an owner-initiated
                    // unparented portal dialog. No foreign parent id accepted.
                    p.call_method("Start", &(session, "", options)).await?
                }
            };
            ensure!(
                reply.body().len() <= SMALL_REPLY_BYTES
                    && reply.header().sender().map(|v| v.as_str()) == Some(own),
                "Invalid portal request reply"
            );
            let returned: OwnedObjectPath = reply.body().deserialize()?;
            ensure!(returned == expected, "Portal request handle mismatch");
            let msg = signals
                .next()
                .await
                .ok_or_else(|| anyhow!("Portal request signal missing"))?;
            ensure!(
                msg.header().sender().map(|v| v.as_str()) == Some(own)
                    && msg.body().len() <= RESPONSE_BYTES,
                "Invalid portal response"
            );
            let (code, results): (u32, Fields) = msg.body().deserialize()?;
            ensure!(code == 0, "Portal selection not approved or unavailable");
            ensure!(results.len() <= 16, "Portal response too large");
            pin_current(conn, PORTAL, own, b).await?;
            Ok(results)
        })
        .await;
    if result.is_err() {
        let _ = close(conn, own, &expected, REQUEST).await;
    }
    result
}
fn check_stream(mut results: Fields, version: u32) -> Result<(u32, Option<u64>)> {
    ensure!(
        !results.contains_key("restore_token"),
        "Unexpected persistent portal grant"
    );
    let streams: Vec<(u32, Fields)> = results
        .remove("streams")
        .ok_or_else(|| anyhow!("No selected window stream"))?
        .try_into()?;
    ensure!(
        streams.len() == 1,
        "Portal must return exactly one window stream"
    );
    let (node, mut properties) = streams.into_iter().next().unwrap();
    ensure!(
        node != 0 && properties.len() <= 24,
        "Invalid portal stream identity"
    );
    let source = u32::try_from(
        properties
            .remove("source_type")
            .ok_or_else(|| anyhow!("Portal stream type unavailable"))?,
    )?;
    ensure!(
        source == WINDOW,
        "Portal did not select an application window"
    );
    let serial: Option<u64> = properties
        .remove("pipewire-serial")
        .map(u64::try_from)
        .transpose()?;
    ensure!(
        serial != Some(0) && (version < 6 || serial.is_some()),
        "Portal stream serial unavailable"
    );
    Ok((node, serial))
}
async fn selection(conn: &Connection, b: &Budget<'_>) -> Result<WindowSelectionReceipt> {
    let own = owner(conn, PORTAL, b)
        .await?
        .ok_or_else(|| anyhow!("Linux ScreenCast portal unavailable"))?;
    let v = portal_version(conn, &own, SCREEN, "AvailableSourceTypes", b).await?;
    ensure!(
        window_candidate(conn, &own, v, b).await?,
        "Non-persistent window portal unavailable"
    );
    let caller = sender(conn)?;
    let s = token();
    let expected = handle("session", &caller, &s)?;
    // When session closes during startup, never treat the response as live.
    let session_proxy = b
        .wait(proxy(conn, &own, expected.as_str(), SESSION))
        .await?;
    let mut closed = b
        .wait(async { Ok(session_proxy.receive_signal("Closed").await?) })
        .await?;
    let result = future::race(
        async {
            let mut created = request(conn, &own, &caller, Step::Create(&s), b).await?;
            // The portal's specified session_handle is a string for ABI
            // compatibility, not the object path variant.
            let value = String::try_from(
                created
                    .remove("session_handle")
                    .ok_or_else(|| anyhow!("Portal session handle missing"))?,
            )?;
            ensure!(value == expected.as_str(), "Portal session handle mismatch");
            ensure!(
                request(conn, &own, &caller, Step::Select(&expected), b)
                    .await?
                    .is_empty(),
                "Unexpected select response"
            );
            let results = request(conn, &own, &caller, Step::Start(&expected), b).await?;
            let (node_id, serial) = check_stream(results, v.version)?;
            pin_current(conn, PORTAL, &own, b).await?;
            Ok((node_id, serial))
        },
        async {
            let _ = closed.next().await;
            bail!("Portal session closed before selection completion")
        },
    )
    .await;
    // This implementation does not read a frame. Explicitly close even
    // after success, instead of retaining an unused active session.
    let closed_ok = close(conn, &own, &expected, SESSION).await.is_ok();
    let (node_id, serial) = result?;
    ensure!(closed_ok, "Portal session close not confirmed");
    b.check()?;
    Ok(WindowSelectionReceipt {
        portal_version: v.version,
        session_handle: expected,
        portal_owner: own,
        node_id,
        serial,
    })
}
pub(super) fn select_and_close(ctx: &CallContext) -> Result<WindowSelectionReceipt> {
    let current = || ctx.check().is_ok();
    let b = Budget::new(ctx.remaining().min(SELECT_MAX), &current);
    let addr = local_session_address()?;
    let result = async_io::block_on(async {
        let conn = connect(addr, &b).await?;
        // No connection is cached/shared. Disconnection revokes requests and
        // sessions even when a Close call could not be confirmed.
        let result = selection(&conn, &b).await;
        let always = || true;
        let cleanup = Budget::new(CLOSE_MAX, &always);
        let _ = cleanup.wait(async { Ok(conn.close().await?) }).await;
        result
    });
    ctx.check()?;
    // Never disclose service error strings, paths or owner identifiers.
    result.map_err(|_| anyhow!("Linux window selection unavailable, denied or closed"))
}

#[cfg(test)]
mod tests;
