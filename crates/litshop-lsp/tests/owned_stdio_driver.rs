//! Independent test-only Linux driver experiment for real reviewed LSP stdio.
//! Never registered as a production server backend. The regular cases use
//! the exact controlled peer. The separate ignored fortls acceptance requires
//! an explicitly reviewed installed launcher and digest, no discovery or install.
//! Production process-tree containment is separate.
#![cfg(target_os="linux")]
use anyhow::{bail,ensure,Context,Result};
use litshop_lsp::{editor_host::{EditorPort,EditorWorker,WorkerStatus,EditorRetirementFence},language_registry::*,launch_reservation::EditorLaunchSlot,service::*,read_frame,LspPhase};
use serde_json::json;
use sha2::{Digest,Sha256};
use std::{fs,io::{self,Cursor,Read,Write},os::{fd::AsRawFd,unix::fs::{MetadataExt,OpenOptionsExt}},path::{Path,PathBuf},process::{Child,ChildStdin,Command,Stdio},
    sync::{Arc,Mutex,atomic::{AtomicBool,Ordering},mpsc::{self,Receiver}},thread::{self,JoinHandle},time::{Duration,Instant}};
use uuid::Uuid;

const OLD:&str="int before = 1;\n";
const NEW:&str="int after = 2;\n";
const IDLE:Duration=Duration::from_millis(5);
const INIT_LIMIT:Duration=Duration::from_millis(1500);
const CLOSE_LIMIT:Duration=Duration::from_millis(250);
const WRITE_LIMIT:Duration=Duration::from_millis(180);
const JOIN_LIMIT:Duration=Duration::from_millis(900);
const MAX_PACKET:usize=litshop_lsp::MAX_FRAME_BYTES+litshop_lsp::MAX_HEADER_BYTES;

/// The real strict parser reads once on an independent pump; recording
/// preserves exactly the raw accepted packet for the existing service parser.
/// No alternative Content-Length or JSON grammar and no partial frame event.
struct Recording<'a>{pipe:&'a mut dyn Read,bytes:Vec<u8>}
impl Read for Recording<'_>{
    fn read(&mut self,buf:&mut [u8])->io::Result<usize>{
        let n=self.pipe.read(buf)?;
        if self.bytes.len().saturating_add(n)>MAX_PACKET{return Err(io::Error::new(io::ErrorKind::InvalidData,"frame byte limit"));}
        self.bytes.extend_from_slice(&buf[..n]);Ok(n)
    }
}
enum PumpEvent{Packet(Vec<u8>),Eof,Malformed}
#[derive(Default)]
struct Proof{reaped:AtomicBool,clean_exit:AtomicBool,pump_joined:AtomicBool,forced:AtomicBool,overflow:AtomicBool}
struct FrameReader{current:Arc<Mutex<Cursor<Vec<u8>>>>}
impl Read for FrameReader{
    fn read(&mut self,buf:&mut [u8])->io::Result<usize>{self.current.lock().map_err(|_|io::Error::other("frame inbox poisoned"))?.read(buf)}
}
/// Linux fixture pipe only. Every service io() arms one bounded write
/// deadline for the whole frame; a blocked child cannot stall owner closure.
struct DeadlineWriter{pipe:ChildStdin,deadline:Instant}
impl DeadlineWriter{
    fn new(pipe:ChildStdin)->Result<Self>{let fd=pipe.as_raw_fd();let flags=unsafe{libc::fcntl(fd,libc::F_GETFL)};
        ensure!(flags>=0&&unsafe{libc::fcntl(fd,libc::F_SETFL,flags|libc::O_NONBLOCK)}==0,"Cannot make fixture stdin nonblocking");
        Ok(Self{pipe,deadline:Instant::now()+WRITE_LIMIT})}
}
impl Write for DeadlineWriter{
    fn write(&mut self,buf:&[u8])->io::Result<usize>{loop{
        if Instant::now()>=self.deadline{return Err(io::Error::new(io::ErrorKind::TimedOut,"fixture LSP write deadline"));}
        match self.pipe.write(buf){
            Ok(n)=>return Ok(n),Err(e) if e.kind()==io::ErrorKind::Interrupted=>{},
            Err(e) if e.kind()==io::ErrorKind::WouldBlock=>{
                let mut fd=libc::pollfd{fd:self.pipe.as_raw_fd(),events:libc::POLLOUT,revents:0};
                let left=self.deadline.saturating_duration_since(Instant::now());
                let millis=left.as_millis().max(1).min(i32::MAX as u128) as i32;
                let ready=unsafe{libc::poll(&mut fd,1,millis)};
                if ready<0&&io::Error::last_os_error().kind()!=io::ErrorKind::Interrupted{return Err(io::Error::last_os_error());}
            },Err(e)=>return Err(e),
        }
    }}
    fn flush(&mut self)->io::Result<()>{self.pipe.flush()}
}
struct FixtureTransport{child:Child,reader:FrameReader,writer:DeadlineWriter,pump:Option<JoinHandle<()>>,proof:Arc<Proof>,natural_exit_limit:Duration}
impl FixtureTransport{
    fn start(spec:&LaunchSpec,staged:Arc<Mutex<Cursor<Vec<u8>>>>,sender:mpsc::SyncSender<PumpEvent>,proof:Arc<Proof>,natural_exit_limit:Duration)->Result<Self>{
        // Test-only transport. The caller supplies an exact reviewed plan.
        // No shell, inherited PATH/HOME, model callback or production factory.
        let mut child=Command::new(spec.executable()).args(spec.args()).current_dir(spec.working_directory())
            .env_clear().env("PATH","/usr/bin:/bin").env("HOME",spec.working_directory()).env("PYTHONNOUSERSITE","1").env("PYTHONDONTWRITEBYTECODE","1")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
        let writer=match child.stdin.take().context("Missing fixture stdin").and_then(DeadlineWriter::new){Ok(w)=>w,Err(e)=>{let _=child.kill();let _=child.wait();return Err(e);}};
        let mut pipe=match child.stdout.take(){Some(p)=>p,None=>{let _=child.kill();let _=child.wait();bail!("Missing fixture stdout")}};
        let pump_proof=proof.clone();let spawned=thread::Builder::new().name("lsp-test-strict-pump".into()).spawn(move||loop{
            let mut record=Recording{pipe:&mut pipe,bytes:Vec::new()};
            let event=match read_frame(&mut record){Ok(Some(_))=>PumpEvent::Packet(record.bytes),Ok(None)=>PumpEvent::Eof,Err(_)=>PumpEvent::Malformed};
            let terminal=!matches!(&event,PumpEvent::Packet(_));
            match sender.try_send(event){Ok(()) if !terminal=>{},Err(mpsc::TrySendError::Full(_))=>{pump_proof.overflow.store(true,Ordering::Release);break;},_=>break}
        });
        let pump=match spawned{Ok(p)=>p,Err(e)=>{let _=child.kill();let _=child.wait();return Err(e.into());}};
        Ok(Self{child,reader:FrameReader{current:staged},writer,pump:Some(pump),proof,natural_exit_limit})
    }
    fn wait_child(&mut self,limit:Duration)->Result<bool>{let deadline=Instant::now()+limit;
        loop{if let Some(status)=self.child.try_wait()?{self.proof.clean_exit.store(status.success(),Ordering::Release);self.proof.reaped.store(true,Ordering::Release);return Ok(true);}
            if Instant::now()>=deadline{return Ok(false);}thread::sleep(IDLE);}}
}
impl OwnedLspStdio for FixtureTransport{
    type Reader=FrameReader;type Writer=DeadlineWriter;
    fn io(&mut self)->(&mut Self::Reader,&mut Self::Writer){self.writer.deadline=Instant::now()+WRITE_LIMIT;(&mut self.reader,&mut self.writer)}
    fn retire(&mut self)->Result<()>{
        if !self.proof.reaped.load(Ordering::Acquire)&&!self.wait_child(self.natural_exit_limit)?{
            // Only this exact owned test fixture, never a user's process or a child tree.
            self.child.kill()?;self.proof.forced.store(true,Ordering::Release);
            ensure!(self.wait_child(JOIN_LIMIT)?,"Fixture process retirement uncertain");
        }
        let deadline=Instant::now()+JOIN_LIMIT;
        while self.pump.as_ref().is_some_and(|p|!p.is_finished()){
            ensure!(Instant::now()<deadline,"Fixture reader retirement uncertain");thread::sleep(IDLE);
        }
        if let Some(p)=self.pump.take(){p.join().map_err(|_|anyhow::anyhow!("Fixture reader panicked"))?;}
        self.proof.pump_joined.store(true,Ordering::Release);Ok(())
    }
}
impl Drop for FixtureTransport{fn drop(&mut self){let _=self.retire();}}

/// Driver receives only a complete packet admitted by the strict pump.
/// Empty polling, partial/truncated packets and deadlines are never LSP results.
fn stage(packet:PumpEvent,staged:&Arc<Mutex<Cursor<Vec<u8>>>>)->Result<()>{match packet{
    PumpEvent::Packet(bytes)=>{let mut cursor=staged.lock().map_err(|_|anyhow::anyhow!("Fixture frame inbox poisoned"))?;
        ensure!(cursor.position() as usize==cursor.get_ref().len(),"Previous frame was not fully consumed");*cursor=Cursor::new(bytes);Ok(())},
    PumpEvent::Eof=>bail!("Fixture stdout ended before a protocol terminal"),PumpEvent::Malformed=>bail!("Malformed or truncated fixture frame"),
}}
#[derive(Debug,PartialEq,Eq)]
enum Outcome{Graceful,InitDeadline,CloseDeadline,CancelledBeforeAttach}
struct Driver{port:Receiver<EditorPort>,go:mpsc::SyncSender<()>,thread:JoinHandle<Result<Outcome>>,proof:Arc<Proof>,root:tempfile::TempDir,id:Uuid,path:PathBuf,slot:EditorLaunchSlot}
fn start_driver(mode:&str)->Result<Driver>{
    let root=tempfile::tempdir()?;let base=root.path().canonicalize()?;
    let path=base.join("selected.h");fs::write(&path,OLD)?;
    let script=base.join("controlled_peer.py");fs::write(&script,include_str!("fixtures/owned_driver_peer.py"))?;
    let python=Path::new("/usr/bin/python3").canonicalize()?;
    let mut registry=LanguageServerRegistry::default();
    registry.put(ServerProfile{id:"controlled".into(),label:"Owned driver fixture".into(),kind:ServerKind::Custom,enabled:true,
        languages:vec![LanguageId::Cpp],program:python,args:vec![script.to_str().context("Fixture path")?.into(),mode.into()],initialization_options:json!({"fixture":true}),settings:json!({})})?;
    let launch=registry.review_launch("controlled",LanguageId::Cpp,&[base])?.approve(&registry,true,true)?;
    let id=Uuid::new_v4();let proof=Arc::new(Proof::default());let owned_proof=proof.clone();
    let mut slot=EditorLaunchSlot::default();let mut reservation=slot.reserve(id,&path,LanguageId::Cpp,OLD)?;
    assert!(slot.reserve(id,&path,LanguageId::C,OLD).is_err());
    reservation.begin_start(&launch,&registry)?;assert!(!slot.clear_to_review());
    let cancel_mode=mode=="cancelled-ready";
    let (port_tx,port)=mpsc::sync_channel(1);let (go,go_rx)=mpsc::sync_channel(1);
    let (frame_tx,frames)=mpsc::sync_channel(3);let staged=Arc::new(Mutex::new(Cursor::new(Vec::new())));let reader=staged.clone();
    let thread=thread::Builder::new().name("lsp-test-owner".into()).spawn(move||->Result<Outcome>{
        reservation.start_current(&launch,&registry)?;
        let mut service=LspService::start(launch,&registry,|spec|FixtureTransport::start(spec,reader,frame_tx,owned_proof.clone(),Duration::from_millis(70)))?;
        let first=match frames.recv_timeout(INIT_LIMIT){Ok(v)=>v,Err(mpsc::RecvTimeoutError::Timeout)=>{reservation.retire_unattached(&mut service)?;return Ok(Outcome::InitDeadline);},Err(_)=>{reservation.retire_unattached(&mut service)?;bail!("Fixture pump disconnected before initialize")}};
        stage(first,&staged)?;ensure!(matches!(service.receive(&registry)?,ServiceEvent::Initialized(_)),"Missing actual fixture initialize");
        if cancel_mode{
            // Test harness delays didOpen so the exact native owner can
            // invalidate the real already-initialized launch in flight.
            go_rx.recv_timeout(INIT_LIMIT)?;
            ensure!(EditorWorker::attach_reserved(service,&registry,&mut reservation,1,OLD.into()).is_err(),"Invalidated launch must not perform didOpen or return a port");
            return Ok(Outcome::CancelledBeforeAttach)
        }
        let (mut worker,owner_port)=EditorWorker::attach_reserved(service,&registry,&mut reservation,1,OLD.into())?;
        ensure!(reservation.bind_actual_port(&owner_port)?,"Actual reserved fixture actor changed");
        ensure!(port_tx.send(owner_port).is_ok(),"Fixture owner retired before attach");
        // Barrier only for deterministic coalescing in the test. No actual
        // product scheduler/launch readiness implied by this test gate.
        if go_rx.recv_timeout(INIT_LIMIT).is_err(){worker.retire()?;bail!("Fixture did not release owner loop")}
        let mut closing=None;let absolute=Instant::now()+Duration::from_secs(5);
        loop{
            if owned_proof.overflow.load(Ordering::Acquire){worker.retire()?;bail!("Fixture frame inbox overflow")}
            if Instant::now()>=absolute{worker.retire()?;bail!("Fixture owner test deadline")}
            worker.commands(&registry)?;
            if worker.phase()==LspPhase::ShuttingDown&&closing.is_none(){closing=Some(Instant::now()+CLOSE_LIMIT);}
            if closing.is_some_and(|d|Instant::now()>=d){worker.retire()?;return Ok(Outcome::CloseDeadline);}
            match frames.recv_timeout(IDLE){
                Ok(packet)=>{if let Err(e)=stage(packet,&staged){worker.retire()?;return Err(e)}
                    match worker.receive(&registry)?{ServiceEvent::Shutdown=>return Ok(Outcome::Graceful),ServiceEvent::Failed=>bail!("Actual fixture service failed"),_=>{}}},
                Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(_)=>{worker.retire()?;bail!("Fixture frame pump ended")},
            }
        }
    })?;
    Ok(Driver{port,go,thread,proof,root,id,path,slot})
}
fn join(driver:Driver)->Result<Outcome>{let deadline=Instant::now()+Duration::from_secs(7);
    while !driver.thread.is_finished(){ensure!(Instant::now()<deadline,"Owned fixture driver failed to join");thread::sleep(IDLE);}
    let outcome=driver.thread.join().map_err(|_|anyhow::anyhow!("Fixture owner panicked"))??;
    assert!(driver.proof.reaped.load(Ordering::Acquire));assert!(driver.proof.pump_joined.load(Ordering::Acquire));
    assert_eq!(driver.proof.forced.load(Ordering::Acquire),outcome!=Outcome::Graceful);
    assert_eq!(driver.proof.clean_exit.load(Ordering::Acquire),outcome==Outcome::Graceful);
    assert!(!driver.proof.overflow.load(Ordering::Acquire));assert!(driver.slot.clear_to_review(),"Actual reserved worker must physically retire before another review");
    if outcome==Outcome::CancelledBeforeAttach{assert!(!driver.root.path().join("opened-after-cancel").exists(),"Invalidated launch disclosed ordinary buffer");}
    Ok(outcome)
}
fn wait_marker(root:&Path,name:&str)->Result<()>{let deadline=Instant::now()+Duration::from_secs(2);
    while !root.join(name).exists(){ensure!(Instant::now()<deadline,"Missing owned fixture marker {name}");thread::sleep(IDLE);}Ok(())}

#[test]
#[ignore="explicit controlled Linux fixture process; not a production language-server backend"]
fn actual_quiet_stdio_driver_accepts_latest_edit_and_reaps_after_shutdown()->Result<()>{
    let mut driver=start_driver("normal")?;let mut port=driver.port.recv_timeout(Duration::from_secs(3))?;
    assert!(!driver.slot.clear_to_review());assert!(driver.slot.reserve(driver.id,&driver.path,LanguageId::Cpp,OLD).is_err());
    assert!(port.matches_owner(driver.id,&driver.path,LanguageId::Cpp,OLD));assert!(!port.matches_owner(driver.id,&driver.path,LanguageId::C,OLD));
    assert!(port.submit_text("int intermediate = 0;\n".into())?);assert!(port.submit_text(NEW.into())?);
    driver.go.send(())?;
    let deadline=Instant::now()+Duration::from_secs(2);
    let observed_epoch=loop{if let Some(delivery)=port.take_current(NEW){
        assert_eq!(delivery.status,DiagnosticStatus::Observed);
        let EditorUpdate::Diagnostics{items:Some(items)}=delivery.frame.update else{bail!("Missing real diagnostics")};
        assert_eq!(items[0].message,"Exact latest diagnostic");break delivery.frame.stamp.server_epoch;
    }ensure!(Instant::now()<deadline,"Quiet peer failed actual latest edit delivery");thread::sleep(IDLE);};
    wait_marker(driver.root.path(),"changed-once")?;assert_eq!(fs::read_to_string(&driver.path)?,OLD);
    let watch=port.retirement_watch();let mut fence=EditorRetirementFence::default();fence.track(watch.clone());
    assert_eq!(watch.key(),port.key());assert_eq!(watch.document(),driver.id);assert_eq!(watch.epoch(),observed_epoch);assert!(!fence.clear_to_review());
    port.close();assert!(port.take_current(NEW).is_none());drop(port);
    assert_eq!(join(driver)?,Outcome::Graceful);assert_eq!(watch.status(),Some(WorkerStatus::Retired));
    assert!(fence.clear_to_review());Ok(())
}
#[test]
#[ignore="explicit controlled Linux fixture process; not a production language-server backend"]
fn actual_partial_header_and_body_do_not_block_close_or_fake_diagnostics()->Result<()>{
    for mode in ["half-header","half-body"]{
        let driver=start_driver(mode)?;let mut port=driver.port.recv_timeout(Duration::from_secs(3))?;
        wait_marker(driver.root.path(),"partial-ready")?;driver.go.send(())?;
        let watch=port.retirement_watch();let mut fence=EditorRetirementFence::default();fence.track(watch.clone());assert!(!fence.clear_to_review());
        let start=Instant::now();port.close();assert!(port.take_current(OLD).is_none());drop(port);
        assert_eq!(join(driver)?,Outcome::CloseDeadline);assert!(start.elapsed()<Duration::from_secs(2));
        assert_eq!(watch.status(),Some(WorkerStatus::Retired));assert!(fence.clear_to_review());
    }Ok(())
}
#[test]
#[ignore="explicit controlled Linux fixture process; not a production language-server backend"]
fn actual_partial_initialize_times_out_without_exposing_native_port()->Result<()>{
    let driver=start_driver("startup-half")?;wait_marker(driver.root.path(),"partial-ready")?;
    assert!(driver.port.recv_timeout(Duration::from_secs(3)).is_err());assert_eq!(join(driver)?,Outcome::InitDeadline);Ok(())
}

#[test]
#[ignore="explicit controlled Linux fixture process; not a production language-server backend"]
fn actual_invalidated_initialized_launch_never_attaches_and_reaps_exact_actor()->Result<()>{
    let mut driver=start_driver("cancelled-ready")?;wait_marker(driver.root.path(),"initialized-ready")?;
    driver.slot.invalidate();assert!(!driver.slot.clear_to_review());
    assert!(driver.slot.reserve(driver.id,&driver.path,LanguageId::Cpp,OLD).is_err());
    driver.go.send(())?;assert!(driver.port.recv_timeout(Duration::from_secs(3)).is_err());
    assert_eq!(join(driver)?,Outcome::CancelledBeforeAttach);Ok(())
}


// The opt-in installed server case is intentionally separate from the regular
// controlled-peer suite. No environment selection -> explicit failure when
// named, not a successful fake run or silent fallback to the Python peer.
const FORTLS_TEXT:&str="program probe\n  implicit none\n  integer :: item\n  integer :: item\nend program probe\n";
const FORTLS_EDIT:&str="program probe\n  implicit none\n  integer :: item\n  integer :: next\nend program probe\n";
const FORTLS_LIMIT:Duration=Duration::from_secs(8);
const FORTLS_OBSERVE:Duration=Duration::from_secs(2);

/// Recheck actual selected launcher bytes and identity, including between the
/// immutable review and the actual test spawn. This is an identity check,
/// not authentication of its interpreter, libraries or OS containment.
fn verify_fortls_launcher(path:&Path,expected:&str)->Result<()>{
    ensure!(expected.len()==64&&expected.bytes().all(|b|matches!(b,b'0'..=b'9'|b'a'..=b'f')),"Expected reviewed lowercase SHA-256");
    ensure!(path.is_absolute()&&path.file_name().and_then(|p|p.to_str())==Some("fortls")
        &&path.canonicalize()?==path,"Select exact canonical installed fortls launcher");
    let mut file=fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(path)?;
    let stamp=|m:&fs::Metadata|(m.dev(),m.ino(),m.mode(),m.len(),m.mtime(),m.mtime_nsec(),m.ctime(),m.ctime_nsec());
    let before=file.metadata()?;
    ensure!(before.is_file()&&before.mode()&0o111!=0&&before.len()<=64*1024*1024,"Expected bounded executable fortls launcher");
    let mut h=Sha256::new();let mut n=0u64;let mut buf=[0u8;64*1024];
    loop{let read=file.read(&mut buf)?;if read==0{break}n+=read as u64;
        ensure!(n<=before.len(),"Reviewed launcher grew while hashing");h.update(&buf[..read]);}
    ensure!(n==before.len()&&stamp(&file.metadata()?)==stamp(&before)
        &&stamp(&fs::symlink_metadata(path)?)==stamp(&before)&&path.canonicalize()?==path,"Reviewed launcher changed while reading");
    ensure!(format!("{:x}",h.finalize())==expected,"Reviewed launcher digest changed");Ok(())
}

#[test]
fn fortls_fixture_refuses_wrong_digest_alias_and_same_size_replacement_before_spawn()->Result<()>{
    use std::os::unix::fs::{symlink,PermissionsExt};
    let root=tempfile::tempdir()?;let base=root.path().canonicalize()?;
    let exe=base.join("fortls");fs::write(&exe,b"fixture-not-executed")?;fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
    let sha=format!("{:x}",Sha256::digest(b"fixture-not-executed"));
    verify_fortls_launcher(&exe,&sha)?;
    let alias_dir=base.join("alias");fs::create_dir(&alias_dir)?;let alias=alias_dir.join("fortls");symlink(&exe,&alias)?;
    assert!(verify_fortls_launcher(&alias,&sha).is_err());assert!(verify_fortls_launcher(&exe,&"0".repeat(64)).is_err());
    fs::write(&exe,b"fixture-not-executeD")?;
    assert!(verify_fortls_launcher(&exe,&sha).is_err());Ok(())
}

fn observe_fortls(worker:&mut EditorWorker<FixtureTransport>,port:&mut EditorPort,registry:&LanguageServerRegistry,
    frames:&Receiver<PumpEvent>,staged:&Arc<Mutex<Cursor<Vec<u8>>>>,text:&str,epoch:Uuid,pull:bool,proof:&Proof)->Result<()>{
    worker.commands(registry)?;
    if pull{worker.request_diagnostics(registry)?;}
    let deadline=Instant::now()+FORTLS_OBSERVE;
    let mut observed=0usize;let mut unavailable=0usize;
    while Instant::now()<deadline{
        ensure!(!proof.overflow.load(Ordering::Acquire),"Installed server test frame inbox overflow");
        match frames.recv_timeout(IDLE){
            Ok(packet)=>{stage(packet,staged)?;ensure!(!matches!(worker.receive(registry)?,ServiceEvent::Failed|ServiceEvent::Shutdown),"Installed server terminated while observing");},
            Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(_)=>bail!("Installed server pump disconnected"),
        }
        if let Some(delivery)=port.take_current(text){
            assert_eq!(delivery.frame.stamp.server_epoch,epoch);
            let EditorUpdate::Diagnostics{items}=delivery.frame.update else{bail!("Unexpected diagnostic DTO")};
            match delivery.status{
                DiagnosticStatus::Observed=>{let items=items.context("Observed diagnostics missing their actual rows")?;
                    observed+=1;println!("Current version {}: {} actual diagnostics",delivery.frame.stamp.version,items.len());},
                DiagnosticStatus::Unavailable(reason)=>{assert!(items.is_none());unavailable+=1;println!("Current diagnostics unavailable: {reason:?}");},
                DiagnosticStatus::Awaiting=>bail!("Awaiting must not carry a diagnostic result"),
            }
        }
    }
    if observed==0&&unavailable==0{println!("No current diagnostic frame observed within the bounded interval; not zero diagnostics");}
    ensure!(!pull||observed+unavailable>0,"Negotiated diagnostic pull produced no current frame in the observation window");
    Ok(())
}

#[test]
#[ignore="requires separately owner-reviewed installed fortls, exact canonical path and SHA-256; no automatic installation"]
fn actual_installed_fortls_reserved_owner_exchange()->Result<()>{
    // Explicit selection is mandatory even for this isolated test. No PATH
    // search, arbitrary argv, alternate language server or use of real projects.
    let program=PathBuf::from(std::env::var_os("LITSHOP_TEST_FORTLS").context("No reviewed installed fortls executable specified")?);
    let expected=std::env::var("LITSHOP_TEST_FORTLS_SHA256").context("No reviewed installed fortls SHA-256 specified")?;
    verify_fortls_launcher(&program,&expected)?;
    let root=tempfile::tempdir()?;let base=root.path().canonicalize()?;
    let path=base.join("selected.f90");fs::write(&path,FORTLS_TEXT)?;
    let mut registry=LanguageServerRegistry::default();
    let mut profile=ServerProfile::from_template(ServerKind::Fortls,"installed-fortls-test".into(),program)?;
    profile.enabled=true;registry.put(profile)?;
    let launch=registry.review_launch("installed-fortls-test",LanguageId::Fortran,&[base])?.approve(&registry,true,true)?;
    assert_eq!(launch.args(),&["--disable_autoupdate"]);
    let id=Uuid::new_v4();let mut slot=EditorLaunchSlot::default();
    let mut reservation=slot.reserve(id,&path,LanguageId::Fortran,FORTLS_TEXT)?;
    reservation.begin_start(&launch,&registry)?;assert!(!slot.clear_to_review());
    let proof=Arc::new(Proof::default());let (frame_tx,frames)=mpsc::sync_channel(8);
    let staged=Arc::new(Mutex::new(Cursor::new(Vec::new())));
    reservation.start_current(&launch,&registry)?;
    let mut service=LspService::start(launch,&registry,|spec|{
        verify_fortls_launcher(spec.executable(),&expected)?;
        FixtureTransport::start(spec,staged.clone(),frame_tx,proof.clone(),Duration::from_secs(2))
    })?;
    let deadline=Instant::now()+FORTLS_LIMIT;
    let capabilities=loop{
        let packet=frames.recv_timeout(deadline.saturating_duration_since(Instant::now())).context("No actual installed fortls initialize result")?;
        stage(packet,&staged)?;
        match service.receive(&registry)?{
            ServiceEvent::Initialized(c)=>break c,ServiceEvent::Failed|ServiceEvent::Shutdown=>bail!("Installed fortls initialization failed"),_=>{}
        }
        ensure!(Instant::now()<deadline,"Installed fortls initialize deadline");
    };
    println!("Actual initialize: {capabilities:?}");
    let epoch=service.server_epoch();
    let (mut worker,mut port)=EditorWorker::attach_reserved(service,&registry,&mut reservation,1,FORTLS_TEXT.into())?;
    ensure!(reservation.bind_actual_port(&port)?,"Installed server actor changed before owner attach");
    assert!(port.matches_owner(id,&path,LanguageId::Fortran,FORTLS_TEXT));
    observe_fortls(&mut worker,&mut port,&registry,&frames,&staged,FORTLS_TEXT,epoch,capabilities.pull_diagnostics,&proof)?;
    if capabilities.text_sync!=litshop_lsp::TextSync::None{
        assert!(port.submit_text(FORTLS_EDIT.into())?);
        assert!(port.take_current(FORTLS_TEXT).is_none());
        observe_fortls(&mut worker,&mut port,&registry,&frames,&staged,FORTLS_EDIT,epoch,capabilities.pull_diagnostics,&proof)?;
    }else{println!("Server did not negotiate document changes; no fabricated didChange acceptance");}
    assert_eq!(fs::read_to_string(&path)?,FORTLS_TEXT);
    let watch=port.retirement_watch();assert_eq!(watch.epoch(),epoch);
    assert!(!slot.clear_to_review());port.close();drop(port);
    worker.commands(&registry)?;
    let shutdown_deadline=Instant::now()+FORTLS_LIMIT;
    loop{
        let packet=frames.recv_timeout(shutdown_deadline.saturating_duration_since(Instant::now())).context("Installed fortls shutdown was not observed")?;
        stage(packet,&staged)?;
        match worker.receive(&registry)?{
            ServiceEvent::Shutdown=>break,ServiceEvent::Failed=>bail!("Installed fortls failed shutdown"),_=>{}
        }
        ensure!(Instant::now()<shutdown_deadline,"Installed fortls shutdown deadline");
    }
    assert_eq!(watch.status(),Some(WorkerStatus::Retired));assert!(slot.clear_to_review());
    assert!(proof.reaped.load(Ordering::Acquire)&&proof.pump_joined.load(Ordering::Acquire));
    assert!(proof.clean_exit.load(Ordering::Acquire)&&!proof.forced.load(Ordering::Acquire)&&!proof.overflow.load(Ordering::Acquire));
    println!("Actual reserved actor shutdown, clean process exit/reap and reader join observed");
    Ok(())
}
