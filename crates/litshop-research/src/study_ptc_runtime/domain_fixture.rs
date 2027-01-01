//! Test-only composition witness for the future executable PTC runtime.
//!
//! Uses the real reviewed local project dispatcher, actual broker and Unix
//! stream pair. The peer is a bounded Rust fixture, not a worker/interpreter.
//! This does not construct IsolatedWorker, compile, execute code, register
//! a PTC tool or claim containment. The guard fences below describe the
//! required future adapter contract; production invoke_checked is unchanged.

use super::Admission;
use crate::{study_project::StudyProject, study_tools::StudyToolReview, ResearchSessionLease};
use anyhow::{ensure, Context, Result};
use litshop_plugins::{
    acp::OwnedTurnGuard,
    execution_result_guard::{ResultGuard, Withheld},
    ptc_program_wire::{self, Broker},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    thread,
    time::{Duration, Instant},
};

const READ: &str = "get_study_project";
const PROJECT_NAME: &str = "PTC synthetic domain witness";
const PRIVATE_NAME: &str = "PTC fixture confidential marker";
const NUMERIC: u64 = 918_273_645;

struct Fixture {
    _dir: tempfile::TempDir,
    project: StudyProject,
    foreign: StudyProject,
}

impl Fixture {
    fn new(name: &str) -> Result<Self> {
        // Same ordinary canonical filesystem requirement as the existing
        // WorkspaceLease integration fixtures. Never open a real library.
        let dir = tempfile::tempdir_in(std::env::current_dir()?.canonicalize()?)?;
        let library = dir.path().join("library");
        litshop_core::Library::open(&library)?;
        let base = dir.path().join("projects");
        let project = StudyProject::create(&base, &library, name, "Synthetic fixture only")?;
        let foreign = StudyProject::create(&base, &library, "Foreign synthetic witness", "")?;
        Ok(Self { _dir: dir, project, foreign })
    }

    fn lease(project: &StudyProject, name: &str) -> Result<ResearchSessionLease> {
        let names = BTreeSet::from([name.to_owned()]);
        let actual = StudyToolReview::prepare(project, "synthetic PTC domain", &names)?
            .approve(true)?;
        ResearchSessionLease::new(None, Some(actual))
    }
}

fn active() -> OwnedTurnGuard {
    Arc::new(|| true)
}

fn guard_matching(needle: &'static [u8]) -> ResultGuard {
    let guard = ResultGuard::default();
    guard.replace_matcher(Arc::new(move |bytes| {
        bytes.windows(needle.len()).any(|window| window == needle)
    }));
    guard
}

/// Only a test-side opening composition, not an admission API. Enforce the
/// same physical/project binding used by invoke_checked and the additional
/// disclosure fence needed before the actual broker's first bytes.
fn prepare(
    project: &StudyProject,
    session: &ResearchSessionLease,
    guard: &ResultGuard,
    turn: &OwnedTurnGuard,
    input: &Value,
) -> Result<(Broker, Vec<u8>)> {
    ensure!(turn() && session.authorized(), "inactive fixture session");
    project.revalidate()?;
    let snapshot = project.snapshot()?;
    ensure!(
        session.project_root() == Some(project.root())
            && session.project_binding() == Some((snapshot.id.as_str(), snapshot.generation)),
        "foreign fixture project binding"
    );
    guard.check_json(input)?;
    Broker::start(&[READ.to_owned()], session.tool_names(), input, Instant::now())
}

struct Observation {
    result: Result<Value>,
    dispatch_attempts: usize,
    actual_reads: usize,
}

/// The production Broker owns framing, sequence, budgets and watchdog.
/// No fake dispatcher is used: the only callback is the real reviewed
/// ResearchSessionLease. Guard fences are explicit test-only composition.
fn exchange(
    project: &StudyProject,
    session: &ResearchSessionLease,
    guard: &ResultGuard,
    turn: OwnedTurnGuard,
    input: &Value,
    script: impl FnOnce(UnixStream) -> Result<()> + Send,
) -> Result<Observation> {
    let (mut broker, opening) = prepare(project, session, guard, &turn, input)?;
    let expiry = broker.deadline();
    let guarded: OwnedTurnGuard = Arc::new(move || turn() && Instant::now() < expiry);
    let live = || guarded() && session.authorized();
    let (host, peer) = UnixStream::pair()?;
    // The broker watchdog owns host pipe shutdown. Bound the fixture peer's
    // own time too: a failed assertion must not block a test forever.
    peer.set_read_timeout(Some(Duration::from_secs(5)))?;
    peer.set_write_timeout(Some(Duration::from_secs(5)))?;
    let killed = AtomicBool::new(false);
    let mut dispatch_attempts = 0;
    let mut actual_reads = 0;
    let result = thread::scope(|scope| -> Result<Result<Value>> {
        let fixture_peer = scope.spawn(move || script(peer));
        let result = ptc_program_wire::serve_io(
            &mut broker,
            &opening,
            &host,
            &host,
            &live,
            &|| {
                killed.store(true, Ordering::Release);
                let _ = host.shutdown(Shutdown::Both);
            },
            |name, args| {
                // Child arguments must be screened before any domain callback.
                guard.check_json(args)?;
                dispatch_attempts += 1;
                let value = session.call_tool_owned_guarded(name, args, guarded.clone())?;
                actual_reads += 1;
                // Actual source-derived result, screened before entering the
                // broker's outbound frame. No redaction pretending success.
                guard.check_json(&value)?;
                Ok(value)
            },
        );
        let result = result.and_then(|value| {
            ensure!(live(), "fixture scope retired before terminal result");
            guard.check_json(&value)?;
            Ok(value)
        });
        fixture_peer.join().map_err(|_| anyhow::anyhow!("fixture peer panicked"))??;
        Ok(result)
    })?;
    ensure!(killed.load(Ordering::Acquire), "broker watchdog did not close the actual pipe");
    Ok(Observation { result, dispatch_attempts, actual_reads })
}

struct Peer {
    io: BufReader<UnixStream>,
}

impl Peer {
    fn opening(stream: UnixStream, input: &Value) -> Result<Self> {
        let mut p = Self { io: BufReader::new(stream) };
        ensure!(p.read()? == json!({"v":1,"op":"run","input":input}),
            "wrong real broker opening frame");
        Ok(p)
    }

    fn read(&mut self) -> Result<Value> {
        let mut frame = String::new();
        let len = self.io.read_line(&mut frame)?;
        ensure!(len > 0 && len <= ptc_program_wire::FRAME_BYTES + 1 && frame.ends_with('\n'),
            "missing or oversized fixture frame");
        Ok(serde_json::from_str(&frame)?)
    }

    fn send(&mut self, value: &Value) -> Result<()> {
        let mut frame = serde_json::to_vec(value)?;
        frame.push(b'\n');
        self.io.get_mut().write_all(&frame)?;
        self.io.get_mut().flush()?;
        Ok(())
    }

    fn call(&mut self, args: &Value) -> Result<()> {
        self.send(&json!({"op":"call","seq":1,"name":READ,"args":args}))
    }

    fn expect_shutdown(&mut self) -> Result<()> {
        let mut extra = String::new();
        ensure!(self.io.read_line(&mut extra)? == 0,
            "unexpected broker reply after terminal/denial");
        Ok(())
    }
}

#[test]
fn actual_reviewed_project_read_round_trip_and_terminal_scope() -> Result<()> {
    assert_eq!(super::admission(), Admission::Unavailable);
    let f = Fixture::new(PROJECT_NAME)?;
    let s = Fixture::lease(&f.project, READ)?;
    let snap = f.project.snapshot()?;
    let expected_generation = snap.generation;
    let guard = ResultGuard::default();
    let input = json!({"metric":5.25});
    let observed = exchange(&f.project, &s, &guard, active(), &input, move |stream| {
        let mut p = Peer::opening(stream, &json!({"metric":5.25}))?;
        p.call(&json!({}))?;
        let reply = p.read()?;
        ensure!(reply["op"] == "result" && reply["seq"] == 1
            && reply["data"]["name"] == PROJECT_NAME
            && reply["data"]["generation"] == expected_generation
            && reply["data"]["reference_count"] == 0
            && reply["data"]["data_is_untrusted"] == true,
            "reviewed real project read did not arrive");
        p.send(&json!({"op":"done","seq":2,"data":{"name":reply["data"]["name"],"metric":5.25}}))?;
        p.expect_shutdown()
    })?;
    assert_eq!(observed.dispatch_attempts, 1);
    assert_eq!(observed.actual_reads, 1);
    assert_eq!(observed.result?, json!({"data_is_untrusted":true,"data":{"name":PROJECT_NAME,"metric":5.25}}));
    assert_eq!(f.project.snapshot()?.generation, expected_generation);
    assert!(s.authorized());
    s.revoke()?;
    Ok(())
}

#[test]
fn actual_foreign_missing_revoked_and_opening_disclosure_refuse_before_pipe() -> Result<()> {
    let f = Fixture::new(PROJECT_NAME)?;
    let s = Fixture::lease(&f.project, READ)?;
    let other = Fixture::lease(&f.foreign, READ)?;
    let missing = Fixture::lease(&f.project, "list_study_references")?;
    let guard = ResultGuard::default();
    let input = json!({});
    assert!(prepare(&f.project, &other, &guard, &active(), &input).is_err());
    assert!(prepare(&f.project, &missing, &guard, &active(), &input).is_err());
    let stopped: OwnedTurnGuard = Arc::new(|| false);
    assert!(prepare(&f.project, &s, &guard, &stopped, &input).is_err());
    let sensitive = guard_matching(b"918273645");
    let denied = prepare(&f.project, &s, &sensitive, &active(), &json!({"numeric":NUMERIC}));
    assert!(denied.err().context("opening input unexpectedly admitted")?.is::<Withheld>());
    // The exact same live actual grant can still accept normal input.
    assert!(prepare(&f.project, &s, &sensitive, &active(), &json!({"metric":64})).is_ok());
    s.revoke()?;
    assert!(prepare(&f.project, &s, &guard, &active(), &input).is_err());
    other.revoke()?;
    missing.revoke()?;
    Ok(())
}

#[test]
fn actual_child_argument_and_dependency_denial_do_not_dispatch() -> Result<()> {
    let f = Fixture::new(PROJECT_NAME)?;
    let s = Fixture::lease(&f.project, READ)?;
    let guard = guard_matching(b"918273645");
    for message in [
        json!({"op":"call","seq":1,"name":READ,"args":{"metric":NUMERIC}}),
        json!({"op":"call","seq":1,"name":"write_workspace_file","args":{}}),
        json!({"op":"call","seq":1,"name":"list_study_references","args":{}}),
    ] {
        let o = exchange(&f.project, &s, &guard, active(), &json!({}), move |stream| {
            let mut p = Peer::opening(stream, &json!({}))?;
            p.send(&message)?;
            p.expect_shutdown()
        })?;
        assert_eq!(o.dispatch_attempts, 0);
        assert_eq!(o.actual_reads, 0);
        assert!(o.result.is_err());
    }
    assert!(s.authorized());
    s.revoke()?;
    Ok(())
}

#[test]
fn actual_domain_reply_and_final_worker_disclosure_are_withheld() -> Result<()> {
    let f = Fixture::new(PRIVATE_NAME)?;
    let s = Fixture::lease(&f.project, READ)?;
    let guard = guard_matching(PRIVATE_NAME.as_bytes());
    // This is not a mocked reply. The real project read returns the
    // registered fixture phrase; the test seam refuses it before the pipe.
    let o = exchange(&f.project, &s, &guard, active(), &json!({}), |stream| {
        let mut p = Peer::opening(stream, &json!({}))?;
        p.call(&json!({}))?;
        p.expect_shutdown()
    })?;
    assert_eq!(o.actual_reads, 1);
    assert!(o.result.is_err());
    let final_guard = guard_matching(b"918273645");
    let o = exchange(&f.project, &s, &final_guard, active(), &json!({}), |stream| {
        let mut p = Peer::opening(stream, &json!({}))?;
        p.call(&json!({}))?;
        let actual = p.read()?;
        ensure!(actual["data"]["name"] == PRIVATE_NAME && actual["op"] == "result",
            "actual ordinary project result missing");
        p.send(&json!({"op":"done","seq":2,"data":{"numeric":NUMERIC}}))?;
        p.expect_shutdown()
    })?;
    assert_eq!(o.actual_reads, 1);
    assert!(o.result.err().context("terminal disclosure unexpectedly released")?.is::<Withheld>());
    s.revoke()?;
    Ok(())
}

#[test]
fn actual_revocation_after_real_reply_blocks_terminal_and_closes_peer() -> Result<()> {
    let f = Fixture::new(PROJECT_NAME)?;
    let s = Fixture::lease(&f.project, READ)?;
    let guard = ResultGuard::default();
    let session = &s;
    let o = exchange(&f.project, session, &guard, active(), &json!({}), move |stream| {
        let mut p = Peer::opening(stream, &json!({}))?;
        p.call(&json!({}))?;
        ensure!(p.read()?["data"]["name"] == PROJECT_NAME, "actual reviewed read missing");
        // Deterministic causal boundary: revoke the same live authority
        // only after the real reply, not a timing-based fake turn.
        session.revoke()?;
        let _ = p.send(&json!({"op":"done","seq":2,"data":{"metric":12}}));
        p.expect_shutdown()
    })?;
    assert_eq!(o.actual_reads, 1);
    assert!(o.result.is_err());
    assert!(!s.authorized());
    assert_eq!(super::admission(), Admission::Unavailable);
    Ok(())
}
