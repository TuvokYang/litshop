use super::*;
use crate::{BackendAction, Cancellation, CuaBackend, SnapshotRequest, SurfaceIdentity};
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, Mutex,
};
use zbus::{interface, message::Header};

#[test]
fn only_local_unix_addresses_and_no_capability_from_probe() -> Result<()> {
    for invalid in [
        "tcp:host=127.0.0.1,port=1234",
        "unixexec:path=/bin/false",
        "unix:path=relative",
        "unix:dir=/tmp",
    ] {
        if let Ok(a) = invalid.parse::<Address>() {
            assert!(validate_local_address(&a).is_err(), "{invalid}");
        }
    }
    assert!(validate_local_address(&"unix:path=/tmp/litshop-cua-test".parse()?).is_ok());
    let backend = super::super::LinuxBackend;
    let c = CallContext::new(Duration::from_secs(1), Cancellation::new())?;
    assert!(!backend.capabilities().any());
    assert!(backend.owner_surfaces(&c)?.is_empty());
    let id = SurfaceIdentity::new("not-a-granted-surface".into())?;
    assert!(backend.validate_surface(&id, &c).is_err());
    assert!(backend
        .snapshot(
            &id,
            SnapshotRequest {
                screenshot: true,
                element_tree: true
            },
            &c
        )
        .is_err());
    assert_eq!(
        backend.perform(
            &id,
            &BackendAction::Click {
                key: "not-granted".into()
            },
            &c
        )?,
        crate::ActionOutcome::Denied
    );
    assert!(backend.review_window_selection(&c, false).is_err());
    let cancelled = Cancellation::new();
    cancelled.cancel();
    let c = CallContext::new(Duration::from_secs(1), cancelled)?;
    assert!(backend.review_window_selection(&c, true).is_err());
    Ok(())
}
#[test]
fn no_session_bus_probe_fails_closed() -> Result<()> {
    // Absent service is tested on real private D-Bus below. This explicitly
    // nonexistent socket exercises the production address connect path.
    let current = || true;
    let b = Budget::new(Duration::from_millis(200), &current);
    assert!(async_io::block_on(connect(
        "unix:path=/tmp/litshop-cua-missing-linux-probe.sock".parse()?,
        &b
    ))
    .is_err());
    assert!(!super::super::LinuxBackend.capabilities().any());
    Ok(())
}

/// Explicit actual headless status test. Never run on a real desktop.
#[test]
#[ignore = "requires isolated headless environment without session or display"]
fn actual_headless_backend_reports_no_surface() -> Result<()> {
    ensure!(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
            && std::env::var_os("DISPLAY").is_none()
            && std::env::var_os("WAYLAND_DISPLAY").is_none(),
        "Headless environment required"
    );
    let backend = super::super::LinuxBackend;
    let current = CallContext::new(Duration::from_secs(3), Cancellation::new())?;
    let report = backend.probe(&current)?;
    assert_eq!(report.session_bus, ProbeState::Unavailable);
    assert!(!report.window_selection_candidate);
    assert!(!backend.capabilities().any());
    assert!(backend.review_window_selection(&current, true).is_err());
    Ok(())
}

#[derive(Default)]
struct State {
    events: Mutex<Vec<&'static str>>,
    mode: AtomicU32,
}
impl State {
    fn event(&self, e: &'static str) {
        self.events.lock().unwrap().push(e);
    }
}
struct ScreenMock(Arc<State>);
struct SessionMock(Arc<State>);
struct RequestMock(Arc<State>);
struct RemoteMock;
struct A11yMock;
#[interface(name = "org.freedesktop.portal.Session")]
impl SessionMock {
    fn close(&self) {
        self.0.event("session-close");
    }
}
#[interface(name = "org.freedesktop.portal.Request")]
impl RequestMock {
    fn close(&self) {
        self.0.event("request-close");
    }
}
#[interface(name = "org.freedesktop.portal.RemoteDesktop")]
impl RemoteMock {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
    #[zbus(property)]
    fn available_device_types(&self) -> u32 {
        3
    }
}
#[interface(name = "org.a11y.Status")]
impl A11yMock {
    #[zbus(property)]
    fn is_enabled(&self) -> bool {
        true
    }
}
fn opt_string(options: &Fields, name: &str) -> String {
    String::try_from(options[name].clone()).unwrap()
}
fn caller(header: &Header<'_>) -> String {
    header
        .sender()
        .unwrap()
        .as_str()
        .strip_prefix(':')
        .unwrap()
        .replace('.', "_")
}
fn assert_keys(options: &Fields, expected: &[&str]) {
    let mut actual = options.keys().map(String::as_str).collect::<Vec<_>>();
    actual.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(actual, expected);
}
fn test_value(s: &str) -> OwnedValue {
    OwnedValue::try_from(Value::from(s)).unwrap()
}
impl ScreenMock {
    async fn response(
        &self,
        conn: &Connection,
        header: &Header<'_>,
        opts: &Fields,
        code: u32,
        results: Fields,
        emit: bool,
    ) -> OwnedObjectPath {
        let path = handle(
            "request",
            &caller(header),
            &opt_string(opts, "handle_token"),
        )
        .unwrap();
        conn.object_server()
            .at(path.clone(), RequestMock(self.0.clone()))
            .await
            .unwrap();
        if emit {
            // Emit before the method return to verify pre-subscription.
            conn.emit_signal(
                Some(header.sender().unwrap().as_str()),
                path.as_str(),
                REQUEST,
                "Response",
                &(code, results),
            )
            .await
            .unwrap();
        }
        path
    }
}
#[interface(name = "org.freedesktop.portal.ScreenCast")]
impl ScreenMock {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        6
    }
    #[zbus(property)]
    fn available_source_types(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn available_cursor_modes(&self) -> u32 {
        3
    }

    async fn create_session(
        &self,
        options: Fields,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        assert_keys(&options, &["handle_token", "session_handle_token"]);
        self.0.event("create");
        let path = handle(
            "session",
            &caller(&header),
            &opt_string(&options, "session_handle_token"),
        )
        .unwrap();
        conn.object_server()
            .at(path.clone(), SessionMock(self.0.clone()))
            .await
            .unwrap();
        let actual = if self.0.mode.load(Ordering::SeqCst) == 4 {
            "/wrong/session"
        } else {
            path.as_str()
        };
        self.response(
            conn,
            &header,
            &options,
            0,
            Fields::from([("session_handle".into(), test_value(actual))]),
            true,
        )
        .await
    }
    async fn select_sources(
        &self,
        session: OwnedObjectPath,
        options: Fields,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        assert!(session
            .as_str()
            .starts_with(&format!("{DESKTOP}/session/{}/", caller(&header))));
        assert_keys(
            &options,
            &[
                "handle_token",
                "types",
                "multiple",
                "cursor_mode",
                "persist_mode",
            ],
        );
        assert_eq!(u32::try_from(&options["types"]).unwrap(), 2);
        assert!(!bool::try_from(&options["multiple"]).unwrap());
        assert_eq!(u32::try_from(&options["cursor_mode"]).unwrap(), 1);
        assert_eq!(u32::try_from(&options["persist_mode"]).unwrap(), 0);
        self.0.event("select");
        self.response(conn, &header, &options, 0, Fields::new(), true)
            .await
    }
    async fn start(
        &self,
        session: OwnedObjectPath,
        parent: String,
        options: Fields,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        assert!(session
            .as_str()
            .starts_with(&format!("{DESKTOP}/session/{}/", caller(&header))));
        assert!(parent.is_empty());
        assert_keys(&options, &["handle_token"]);
        self.0.event("start");
        let mode = self.0.mode.load(Ordering::SeqCst);
        let mut properties = Fields::from([
            (
                "source_type".into(),
                OwnedValue::from(if mode == 1 { 1u32 } else { 2u32 }),
            ),
            ("pipewire-serial".into(), OwnedValue::from(987u64)),
        ]);
        if mode == 9 {
            properties.remove("pipewire-serial");
        }
        let mut streams = vec![(42u32, properties.clone())];
        if mode == 5 {
            streams.push((43, properties));
        }
        let mut result = Fields::from([(
            "streams".into(),
            OwnedValue::try_from(Value::from(streams)).unwrap(),
        )]);
        if mode == 6 {
            result.insert("restore_token".into(), test_value("unexpected-token"));
        }
        if mode == 8 {
            conn.emit_signal(
                Some(header.sender().unwrap().as_str()),
                session.as_str(),
                SESSION,
                "Closed",
                &(Fields::new(),),
            )
            .await
            .unwrap();
        }
        let response = self
            .response(
                conn,
                &header,
                &options,
                if mode == 2 { 1 } else { 0 },
                result,
                mode != 3 && mode != 8,
            )
            .await;
        if mode == 7 {
            OwnedObjectPath::try_from("/wrong/request").unwrap()
        } else {
            response
        }
    }
}
// Production rejects TCP. This cfg(test)-only transport permits an
// isolated loopback D-Bus fixture where sandbox policy forbids AF_UNIX.
fn fixture_builder(addr: Address) -> Result<Builder<'static>> {
    match addr.transport() {
        Transport::Unix(u) if matches!(u.path(),UnixSocket::File(p) if p.starts_with("/tmp") && p.file_name().and_then(|n|n.to_str())==Some("litshop-cua-private-test.sock")) => {
            Ok(Builder::address(addr)?)
        }
        Transport::Tcp(t)
            if t.host() == "127.0.0.1" && t.port() != 0 && t.nonce_file().is_none() =>
        {
            assert!(
                validate_local_address(&addr).is_err(),
                "production must deny fixture TCP"
            );
            Ok(Builder::address(addr)?.auth_mechanism(zbus::AuthMechanism::Anonymous))
        }
        _ => bail!("Explicit isolated fixture bus required"),
    }
}
async fn fixture_connect(addr: Address, b: &Budget<'_>) -> Result<Connection> {
    b.wait(async {
        Ok(fixture_builder(addr)?
            .max_queued(16)
            .method_timeout(Duration::from_secs(2))
            .build()
            .await?)
    })
    .await
}
/// Run only with an explicitly started isolated synthetic bus. Never use
/// ambient DBUS_SESSION_BUS_ADDRESS (the fixture takes portal service names).
#[test]
#[ignore = "requires isolated private D-Bus daemon; see Linux adapter README"]
fn private_bus_real_wire_portal_scope_and_cleanup() -> Result<()> {
    let addr: Address = std::env::var("LITSHOP_CUA_TEST_PRIVATE_BUS")?.parse()?;
    fixture_builder(addr.clone())?;
    async_io::block_on(async {
        let current = || true;
        let b = Budget::new(Duration::from_secs(2), &current);
        let conn = fixture_connect(addr.clone(), &b).await?;
        let absent = diagnostics(&conn, &b).await?;
        assert_eq!(absent.session_bus, ProbeState::Present);
        assert_eq!(absent.desktop_portal, ProbeState::Unavailable);
        assert!(!absent.window_selection_candidate);
        assert!(selection(&conn, &b).await.is_err());
        conn.close().await?;

        let state = Arc::new(State::default());
        let service = fixture_builder(addr.clone())?
            .name(PORTAL)?
            .name(A11Y)?
            .serve_at(DESKTOP, ScreenMock(state.clone()))?
            .serve_at(DESKTOP, RemoteMock)?
            .serve_at(A11Y_PATH, A11yMock)?
            .build()
            .await?;
        let conn =
            fixture_connect(addr.clone(), &Budget::new(Duration::from_secs(2), &current)).await?;
        let report = diagnostics(&conn, &Budget::new(Duration::from_secs(2), &current)).await?;
        assert_eq!(report.desktop_portal, ProbeState::Present);
        assert!(report.window_selection_candidate);
        assert_eq!(
            report.screen_cast,
            Some(PortalVersion {
                version: 6,
                available_types: 3
            })
        );
        assert_eq!(
            report.remote_desktop,
            Some(PortalVersion {
                version: 2,
                available_types: 3
            })
        );
        assert_eq!(report.accessibility_enabled, Some(true));
        assert!(
            state.events.lock().unwrap().is_empty(),
            "diagnostics must not start permission requests"
        );
        let rcpt = selection(&conn, &Budget::new(Duration::from_secs(2), &current)).await?;
        assert_eq!(rcpt.node_id, 42);
        assert_eq!(rcpt.serial, Some(987));
        assert!(rcpt.window_selected_and_closed());
        assert_eq!(
            *state.events.lock().unwrap(),
            vec!["create", "select", "start", "session-close"]
        );
        conn.close().await?;

        // Monitor substitution, owner cancellation, missing Response,
        // wrong session, multiple streams and persistence all fail closed.
        for mode in [1, 2, 3, 4, 5, 6, 7, 8, 9] {
            state.mode.store(mode, Ordering::SeqCst);
            state.events.lock().unwrap().clear();
            let conn =
                fixture_connect(addr.clone(), &Budget::new(Duration::from_secs(2), &current))
                    .await?;
            let maximum = if mode == 3 {
                Duration::from_millis(200)
            } else {
                Duration::from_secs(2)
            };
            assert!(
                selection(&conn, &Budget::new(maximum, &current))
                    .await
                    .is_err(),
                "mode {mode}"
            );
            let e = state.events.lock().unwrap().clone();
            assert!(e.contains(&"session-close"), "{mode}: {e:?}");
            if mode == 3 {
                assert!(e.contains(&"request-close"), "{e:?}");
            }
            if mode == 4 {
                assert!(!e.contains(&"select") && !e.contains(&"start"));
            }
            conn.close().await?;
        }
        state.mode.store(3, Ordering::SeqCst);
        state.events.lock().unwrap().clear();
        let conn =
            fixture_connect(addr.clone(), &Budget::new(Duration::from_secs(2), &current)).await?;
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let live = || !cancelled.load(Ordering::SeqCst);
        let b = Budget::new(Duration::from_secs(2), &live);
        let (result, _) = future::zip(selection(&conn, &b), async {
            // Revoke only after actual Start is observed.
            for _ in 0..40 {
                if state.events.lock().unwrap().contains(&"start") {
                    break;
                }
                Timer::after(Duration::from_millis(10)).await;
            }
            cancelled.store(true, Ordering::SeqCst);
        })
        .await;
        assert!(result.is_err());
        let e = state.events.lock().unwrap().clone();
        assert!(
            e.contains(&"start") && e.contains(&"request-close") && e.contains(&"session-close"),
            "{e:?}"
        );
        conn.close().await?;
        service.close().await?;
        Ok(())
    })
}
