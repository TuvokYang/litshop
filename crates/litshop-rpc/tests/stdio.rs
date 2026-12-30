use anyhow::Result;
use litshop_rpc::{
    application_request::Method,
    application_response::Result as Reply,
    client::{Client, SpawnOptions},
    frame::Direction,
    *,
};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
struct Host(Arc<AtomicUsize>);
impl HostBridge for Host {
    fn capabilities(&self) -> HostCapabilities {
        HostCapabilities {
            preview_capability: true,
            ..Default::default()
        }
    }
    fn preview_capability(&mut self, kind: DocumentKind) -> PreviewAvailability {
        assert_eq!(kind, DocumentKind::Pdf);
        self.0.fetch_add(1, Ordering::SeqCst);
        PreviewAvailability::Supported
    }
}
fn daemon() -> PathBuf {
    env!("CARGO_BIN_EXE_litshopd").into()
}
#[test]
fn owner_child_real_library_and_reverse_protobuf_host_request() -> Result<()> {
    let t = tempfile::tempdir()?;
    let lib = t.path().join("library");
    let studies = t.path().join("research");
    let outside = t.path().join("outside");
    let mut writer = litshop_core::Library::open(&lib)?;
    let first = writer.create("Alpha visible evidence")?;
    let second = writer.create("Beta sample")?;
    let mut unrelated = litshop_core::Library::open(&outside)?;
    let outside_id = unrelated.create("Unauthorized other library")?;
    drop(unrelated);
    let project = litshop_research::study_project::StudyProject::create(
        &studies,
        &lib,
        "Owner study",
        "Private description",
    )?;
    let manifest = writer.load(&first)?;
    drop(writer);
    let calls = Arc::new(AtomicUsize::new(0));
    let mut opts = SpawnOptions::new(daemon(), lib.clone(), "test-host");
    opts.research_base = Some(studies.clone());
    let mut c = Client::connect_with_host(opts, Box::new(Host(calls.clone())))?;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        c.capabilities().host_pdf_preview,
        PreviewAvailability::Supported as i32
    );
    assert!(!c.capabilities().mutation);
    let page = c.list(ListItems {
        after: None,
        limit: 1,
    })?;
    assert_eq!(page.items[0].id, first);
    assert_eq!(
        c.list(ListItems {
            after: page.next,
            limit: 1
        })?
        .items[0]
            .id,
        second
    );
    let hit = c.search(SearchItems {
        query: "visible evidence".into(),
        after: None,
        limit: 16,
    })?;
    assert_eq!(hit.items.len(), 1);
    assert_eq!(hit.items[0].id, first);
    let detail = c.get(GetItem { id: first.clone() })?;
    assert_eq!(detail.summary.unwrap().title, manifest.title);
    let projects = c.research_list(ListResearch {
        after: None,
        limit: 8,
    })?;
    assert_eq!(projects.projects[0].id, project.snapshot()?.id);
    assert!(c.get(GetItem { id: outside_id }).is_err());
    assert!(c
        .get(GetItem {
            id: "../../secret".into()
        })
        .is_err());
    assert!(c
        .list(ListItems {
            after: None,
            limit: MAX_PAGE + 1
        })
        .is_err());
    c.abort_handle().cancel();
    assert!(c
        .list(ListItems {
            after: None,
            limit: 1
        })
        .is_err());
    c.stop();
    if let (Some(node), Some(script)) = (
        std::env::var_os("LITSHOP_TEST_RPC_NODE"),
        std::env::var_os("LITSHOP_TEST_RPC_TS_SCRIPT"),
    ) {
        let status = Command::new(node)
            .arg("--experimental-transform-types")
            .arg(script)
            .arg(daemon())
            .arg(&lib)
            .arg(&studies)
            .status()?;
        assert!(status.success(), "generated TS ↔ Rust RPC fixture failed");
    }
    assert_eq!(
        litshop_core::LibraryReader::open(&lib)?.load(&first)?,
        manifest
    );
    Ok(())
}
fn code(res: Reply) -> i32 {
    match res {
        Reply::Error(e) => e.code,
        _ => panic!("expected a typed protocol error"),
    }
}
#[test]
fn ids_version_scope_and_directions() -> Result<()> {
    let t = tempfile::tempdir()?;
    let lib = t.path().join("library");
    drop(litshop_core::Library::open(&lib)?);
    let mut child = Command::new(daemon())
        .arg("--library")
        .arg(&lib)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let mut exchange = |id, method| -> Result<Reply> {
        write_frame(
            &mut input,
            &Frame {
                direction: Some(Direction::ApplicationRequest(ApplicationRequest {
                    request_id: id,
                    method: Some(method),
                })),
            },
        )?;
        let frame = read_frame(&mut output)?.expect("response");
        let Some(Direction::ApplicationResponse(reply)) = frame.direction else {
            panic!("wrong direction")
        };
        assert_eq!(reply.request_id, id);
        Ok(reply.result.unwrap())
    };
    assert_eq!(
        code(exchange(
            1,
            Method::ListLibrary(ListItems {
                after: None,
                limit: 1
            })
        )?),
        -32002
    );
    assert_eq!(
        code(exchange(
            2,
            Method::Initialize(Initialize {
                protocol_version: 999,
                client_name: "test".into(),
                host: None
            })
        )?),
        -32001
    );
    let ok = exchange(
        3,
        Method::Initialize(Initialize {
            protocol_version: 1,
            client_name: "test".into(),
            host: None,
        }),
    )?;
    assert!(matches!(
        ok,
        Reply::Capabilities(Capabilities {
            protocol_version: 1,
            ..
        })
    ));
    assert_eq!(code(exchange(3, Method::Capabilities(Empty {}))?), -32600);
    assert_eq!(
        code(exchange(
            4,
            Method::ListResearch(ListResearch {
                after: None,
                limit: 2
            })
        )?),
        -32003
    );
    assert_eq!(
        code(exchange(
            5,
            Method::GetItem(GetItem {
                id: "../../secret".into()
            })
        )?),
        -32602
    );
    // Direction confusion is fail-closed: no actual host operations executed.
    drop(exchange);
    write_frame(
        &mut input,
        &Frame {
            direction: Some(Direction::HostRequest(HostRequest {
                request_id: 6,
                method: Some(host_request::Method::OpenDocument(OpenDocument {
                    document: Some(DocumentRef {
                        opaque_uri: "file:///tmp/secret".into(),
                        kind: DocumentKind::Pdf as i32,
                    }),
                    mode: OpenMode::Edit as i32,
                })),
            })),
        },
    )?;
    drop(input);
    assert!(read_frame(&mut output)?.is_none());
    assert!(!child.wait()?.success());
    Ok(())
}
