use super::*;
use anyhow::{ensure,Result};
use std::{
    collections::BTreeSet,
    sync::{Arc,Mutex,Condvar,atomic::{AtomicBool,AtomicUsize,Ordering}},
    time::{Duration,Instant},
};
const TIME:Duration=Duration::from_secs(1);
fn caps()->Capabilities{
    Capabilities{screenshot:true,element_tree:true,element_click:true,element_set_text:true,element_scroll:true}
}
fn surface(seq:usize)->SurfaceIdentity{SurfaceIdentity::new(format!("NATIVE_WINDOW_PID_INCAR_1_LEASE_{seq}")).unwrap()}
fn sample_element()->BackendElement{
    BackendElement{key:"PRIVATE_NATIVE_UIA_HANDLE_42".into(),parent_key:None,role:"button".into(),label:"Owner-selected fixture".into(),
        enabled:true,clickable:true,editable:true,scrollable:true}
}
fn tiny_png()->Vec<u8>{
    let mut out=Vec::new();{
        let mut encoder=png::Encoder::new(&mut out,1,1);encoder.set_color(png::ColorType::Rgba);encoder.set_depth(png::BitDepth::Eight);
        let mut writer=encoder.write_header().unwrap();writer.write_image_data(&[1,2,3,255]).unwrap();
    }
    out
}
#[derive(Default)]
struct Fixture {
    unavailable:AtomicBool,stale_surface:AtomicBool,stale_element:AtomicBool,bad_image:AtomicBool,bad_tree:AtomicBool,
    effects:AtomicUsize,snapshots:AtomicUsize,validations:AtomicUsize,
    slow_validation:AtomicBool,validation_entered:AtomicBool,validation_release:Mutex<bool>,validation_wake:Condvar,
    lose_capability_during_validation:AtomicBool,
    slow:AtomicBool,entered:AtomicBool,release:Mutex<bool>,wake:Condvar,
    picker_seq:AtomicUsize,leases:Mutex<BTreeSet<String>>,released:AtomicUsize,
    slow_cleanup:AtomicBool,cleanup_entered:AtomicBool,cleanup_release:Mutex<bool>,cleanup_wake:Condvar,
}
impl CuaBackend for Fixture{
    fn capabilities(&self)->Capabilities{if self.unavailable.load(Ordering::Acquire){Capabilities::default()}else{caps()}}
    fn owner_surfaces(&self,ctx:&CallContext)->Result<Vec<SurfaceCandidate>>{
        ctx.check()?;
        let identity=surface(self.picker_seq.fetch_add(1,Ordering::AcqRel));
        self.leases.lock().unwrap().insert(identity.as_str().to_owned());
        Ok(vec![SurfaceCandidate{identity,label:"Owner surface".into(),application:"Fixture".into()}])
    }
    fn validate_surface(&self,identity:&SurfaceIdentity,ctx:&CallContext)->Result<SurfaceIdentity>{
        ctx.check()?;ensure!(self.leases.lock().unwrap().contains(identity.as_str()),"unexpected surface");
        self.validations.fetch_add(1,Ordering::AcqRel);
        if self.slow_validation.load(Ordering::Acquire){
            self.validation_entered.store(true,Ordering::Release);
            let release=self.validation_release.lock().unwrap();
            let _guard=self.validation_wake.wait_while(release,|r|!*r).unwrap();
        }
        ctx.check()?;
        if self.lose_capability_during_validation.load(Ordering::Acquire){self.unavailable.store(true,Ordering::Release);}
        if self.stale_surface.load(Ordering::Acquire){SurfaceIdentity::new("new process incarnation".into())}else{Ok(identity.clone())}
    }
    fn snapshot(&self,identity:&SurfaceIdentity,request:SnapshotRequest,ctx:&CallContext)->Result<BackendSnapshot>{
        ctx.check()?;ensure!(self.leases.lock().unwrap().contains(identity.as_str()),"unexpected surface");
        self.snapshots.fetch_add(1,Ordering::AcqRel);
        let mut elements=vec![];if request.element_tree{
            let mut e=sample_element();
            if self.stale_element.load(Ordering::Acquire){e.label="Different element now".into();}
            if self.bad_tree.load(Ordering::Acquire){e.parent_key=Some(e.key.clone());}
            elements.push(e);
        }
        let screenshot=request.screenshot.then(||BackendScreenshot{png:tiny_png(),width:if self.bad_image.load(Ordering::Acquire){2}else{1},height:1});
        Ok(BackendSnapshot{screenshot,elements})
    }
    fn perform(&self,identity:&SurfaceIdentity,action:&BackendAction,ctx:&CallContext)->Result<ActionOutcome>{
        ensure!(self.leases.lock().unwrap().contains(identity.as_str()),"unexpected surface");
        let key=match action{BackendAction::Click{key}|BackendAction::SetText{key,..}|BackendAction::Scroll{key,..}=>key};
        ensure!(key=="PRIVATE_NATIVE_UIA_HANDLE_42","unexpected native key");
        if self.slow.load(Ordering::Acquire){
            self.entered.store(true,Ordering::Release);
            let release=self.release.lock().unwrap();
            // Simulate an uninterruptible native call, but still check the
            // cancellation/deadline at its actual effect fence.
            let _guard=self.wake.wait_while(release,|r|!*r).unwrap();
        }
        ctx.check()?;
        self.effects.fetch_add(1,Ordering::AcqRel);
        Ok(ActionOutcome::Applied)
    }
    fn release_surface(&self,identity:&SurfaceIdentity){
        if self.slow_cleanup.load(Ordering::Acquire){
            self.cleanup_entered.store(true,Ordering::Release);
            let release=self.cleanup_release.lock().unwrap();
            let _guard=self.cleanup_wake.wait_while(release,|r|!*r).unwrap();
        }
        assert!(self.leases.lock().unwrap().remove(identity.as_str()),"candidate released more than once");
        self.released.fetch_add(1,Ordering::AcqRel);
    }
}
fn session(broker:&CuaBroker,grant:Grant)->CuaSession{
    let discovery=broker.discover(Cancellation::new(),TIME).unwrap();
    let id=discovery.surfaces()[0].id.clone();
    let review=broker.prepare_session(discovery,&id,grant).unwrap();
    broker.approve_session(review,true,Cancellation::new(),TIME).unwrap()
}
fn snap(session:&CuaSession)->Snapshot{
    session.snapshot(SnapshotRequest{element_tree:true,screenshot:false},Cancellation::new(),TIME).unwrap()
}
fn click(snapshot:&Snapshot)->ActionRequest{ActionRequest::Click{element_id:snapshot.elements[0].id.clone()}}
#[test]
fn unknown_capability_and_owner_denial_are_closed(){
    let fixture=Arc::new(Fixture::default());fixture.unavailable.store(true,Ordering::Release);
    let broker=CuaBroker::new(fixture.clone());
    let discovery=broker.discover(Cancellation::new(),TIME).unwrap();
    assert_eq!(discovery.capabilities(),Capabilities::default());assert!(discovery.surfaces().is_empty());
    assert!(broker.prepare_session(discovery,"invented",caps()).is_err());
    fixture.unavailable.store(false,Ordering::Release);
    let discovery=broker.discover(Cancellation::new(),TIME).unwrap();let id=discovery.surfaces()[0].id.clone();
    let review=broker.prepare_session(discovery,&id,caps()).unwrap();
    let other=CuaBroker::new(fixture.clone());assert!(other.approve_session(review,true,Cancellation::new(),TIME).is_err());
    let discovery=broker.discover(Cancellation::new(),TIME).unwrap();let id=discovery.surfaces()[0].id.clone();
    let review=broker.prepare_session(discovery,&id,caps()).unwrap();
    assert!(broker.approve_session(review,false,Cancellation::new(),TIME).is_err());
    assert_eq!(fixture.effects.load(Ordering::Acquire),0);
}
#[test]
fn opaque_read_only_snapshot_never_exposes_native_keys_or_actions(){
    let fixture=Arc::new(Fixture::default());let broker=CuaBroker::new(fixture.clone());
    let grant=Grant{screenshot:true,element_tree:true,..Default::default()};
    let s=session(&broker,grant);
    let got=s.snapshot(SnapshotRequest{screenshot:true,element_tree:true},Cancellation::new(),TIME).unwrap();
    assert_eq!(got.screenshot.as_ref().unwrap().width,1);
    assert_eq!(got.screenshot.as_ref().unwrap().sha256.len(),64);
    assert!(!got.elements[0].clickable&&!got.elements[0].editable&&!got.elements[0].scrollable);
    assert!(s.prepare_action(got.generation,click(&got)).is_err());
    let disclosure=s.prepare_disclosure(got).unwrap();
    let wire=s.approve_disclosure(disclosure,true,Cancellation::new()).unwrap();
    let json=serde_json::to_string(&wire).unwrap();
    assert!(wire.data_is_untrusted);
    assert!(!json.contains("PRIVATE_NATIVE_UIA_HANDLE_42")&&!json.contains("NATIVE_WINDOW_PID_INCAR_1"));
    s.revoke();assert!(!s.is_live());
    assert!(s.snapshot(SnapshotRequest{screenshot:false,element_tree:true},Cancellation::new(),TIME).is_err());
}
#[test]
fn exact_reviews_are_one_shot_scoped_and_revalidate_target(){
    let fixture=Arc::new(Fixture::default());let broker=CuaBroker::new(fixture.clone());
    let s=session(&broker,caps());
    let old=snap(&s);let review=s.prepare_action(old.generation,click(&old)).unwrap();
    let current=snap(&s);
    assert!(s.approve_action(review,true,Cancellation::new(),TIME).is_err());
    let a=s.prepare_action(current.generation,click(&current)).unwrap();
    let b=s.prepare_action(current.generation,click(&current)).unwrap();
    assert_eq!(s.approve_action(a,false,Cancellation::new(),TIME).unwrap(),ActionOutcome::Denied);
    assert_eq!(fixture.effects.load(Ordering::Acquire),0);
    assert_eq!(s.approve_action(b,true,Cancellation::new(),TIME).unwrap(),ActionOutcome::Applied);
    assert_eq!(fixture.effects.load(Ordering::Acquire),1);
    assert!(s.prepare_action(current.generation,click(&current)).is_err());
    let current=snap(&s);
    let review=s.prepare_action(current.generation,click(&current)).unwrap();
    fixture.stale_element.store(true,Ordering::Release);
    assert_eq!(s.approve_action(review,true,Cancellation::new(),TIME).unwrap(),ActionOutcome::Denied);
    assert_eq!(fixture.effects.load(Ordering::Acquire),1);
}
#[test]
fn stale_surface_malformed_snapshot_and_bounds_are_denied(){
    let f=Arc::new(Fixture::default());let broker=CuaBroker::new(f.clone());
    let s=session(&broker,caps());let saw=snap(&s);
    assert!(s.prepare_action(saw.generation,ActionRequest::SetText{element_id:saw.elements[0].id.clone(),text:"x".repeat(4097)}).is_err());
    assert!(s.prepare_action(saw.generation,ActionRequest::Scroll{element_id:saw.elements[0].id.clone(),delta:i32::MIN}).is_err());
    f.stale_surface.store(true,Ordering::Release);
    assert!(s.snapshot(SnapshotRequest{screenshot:false,element_tree:true},Cancellation::new(),TIME).is_err());
    assert!(!s.is_live());f.stale_surface.store(false,Ordering::Release);
    let s=session(&broker,caps());f.bad_image.store(true,Ordering::Release);
    assert!(s.snapshot(SnapshotRequest{screenshot:true,element_tree:false},Cancellation::new(),TIME).is_err());assert!(!s.is_live());
    f.bad_image.store(false,Ordering::Release);let s=session(&broker,caps());f.bad_tree.store(true,Ordering::Release);
    assert!(s.snapshot(SnapshotRequest{screenshot:false,element_tree:true},Cancellation::new(),TIME).is_err());assert!(!s.is_live());
}
#[test]
fn timeout_revokes_and_holds_global_gate_until_real_worker_returns(){
    let f=Arc::new(Fixture::default());let broker=CuaBroker::new(f.clone());let s=session(&broker,caps());
    let current=snap(&s);let review=s.prepare_action(current.generation,click(&current)).unwrap();
    f.slow.store(true,Ordering::Release);
    let before=Instant::now();
    let got=s.approve_action(review,true,Cancellation::new(),Duration::from_millis(80)).unwrap();
    let elapsed=before.elapsed();
    // Release the fixture worker before making assertions, including if an
    // assertion fails. This exercises cancellation at the native effect fence.
    let entered=f.entered.load(Ordering::Acquire);
    let busy=broker.discover(Cancellation::new(),TIME).is_err();
    {let mut release=f.release.lock().unwrap();*release=true;f.wake.notify_all();}
    assert!(entered&&busy);
    assert_eq!(got,ActionOutcome::Uncertain);assert!(elapsed<Duration::from_secs(1));assert!(!s.is_live());
    let deadline=Instant::now()+TIME;
    while broker.discover(Cancellation::new(),TIME).is_err(){assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(5));}
    assert_eq!(f.effects.load(Ordering::Acquire),0);
}

#[test]
fn cross_session_review_and_active_revocation_do_not_dispatch(){
    let f=Arc::new(Fixture::default());let broker=CuaBroker::new(f.clone());
    let a=Arc::new(session(&broker,caps()));let b=session(&broker,caps());
    let av=snap(&a);let bv=snap(&b);
    let wrong=a.prepare_action(av.generation,click(&av)).unwrap();
    assert!(b.approve_action(wrong,true,Cancellation::new(),TIME).is_err());
    assert!(a.prepare_action(av.generation,click(&bv)).is_err());
    let review=a.prepare_action(av.generation,click(&av)).unwrap();
    f.slow.store(true,Ordering::Release);
    let owner=a.clone();
    let operation=std::thread::spawn(move||owner.approve_action(review,true,Cancellation::new(),TIME));
    let deadline=Instant::now()+TIME;
    while !f.entered.load(Ordering::Acquire)&&Instant::now()<deadline{std::thread::sleep(Duration::from_millis(2));}
    let entered=f.entered.load(Ordering::Acquire);
    a.revoke();
    let outcome=operation.join().unwrap().unwrap();
    {let mut release=f.release.lock().unwrap();*release=true;f.wake.notify_all();}
    assert!(entered&&!a.is_live());
    assert_eq!(outcome,ActionOutcome::Uncertain);
    let deadline=Instant::now()+TIME;
    while broker.discover(Cancellation::new(),TIME).is_err(){assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(5));}
    assert_eq!(f.effects.load(Ordering::Acquire),0);
}

#[test]
fn disclosure_is_separately_reviewed_stale_cancelled_and_cross_session_denied(){
    let f=Arc::new(Fixture::default());let broker=CuaBroker::new(f.clone());
    let a=session(&broker,caps());let b=session(&broker,caps());
    let old=a.prepare_disclosure(snap(&a)).unwrap();
    let new=snap(&a);
    assert!(a.approve_disclosure(old,true,Cancellation::new()).is_err());
    assert!(b.prepare_disclosure(new).is_err());
    let wrong=a.prepare_disclosure(snap(&a)).unwrap();
    assert!(b.approve_disclosure(wrong,true,Cancellation::new()).is_err());
    let denied=a.prepare_disclosure(snap(&a)).unwrap();
    assert!(a.approve_disclosure(denied,false,Cancellation::new()).is_err());
    let cancelled=a.prepare_disclosure(snap(&a)).unwrap();let cancel=Cancellation::new();cancel.cancel();
    assert!(a.approve_disclosure(cancelled,true,cancel).is_err());
    let local=snap(&a);let generation=local.generation();let digest=local.digest().to_owned();
    let action=a.prepare_action(generation,click(&local)).unwrap();
    let disclosure=a.prepare_disclosure(local).unwrap();
    let disclosed=a.approve_disclosure(disclosure,true,Cancellation::new()).unwrap();
    assert_eq!(disclosed.digest,digest);
    assert_eq!(f.effects.load(Ordering::Acquire),0); // disclosure isn't action approval
    assert_eq!(a.approve_action(action,false,Cancellation::new(),TIME).unwrap(),ActionOutcome::Denied);
    let revoked=a.prepare_disclosure(snap(&a)).unwrap();a.revoke();
    assert!(a.approve_disclosure(revoked,true,Cancellation::new()).is_err());
}
#[test]
fn picker_lease_raii_is_once_only_and_blocked_cleanup_never_blocks_owner(){
    let f=Arc::new(Fixture::default());let broker=CuaBroker::new(f.clone());
    // Unselected picker, denied review and approved session each own a
    // distinct native selection lease, even though fixture window matches.
    let discovery=broker.discover(Cancellation::new(),TIME).unwrap();
    drop(discovery);
    let discovery=broker.discover(Cancellation::new(),TIME).unwrap();
    let id=discovery.surfaces()[0].id.clone();
    let review=broker.prepare_session(discovery,&id,caps()).unwrap();
    assert!(broker.approve_session(review,false,Cancellation::new(),TIME).is_err());
    let deadline=Instant::now()+TIME;
    while f.released.load(Ordering::Acquire)!=2{assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(2));}
    let s=session(&broker,caps());
    assert_eq!(f.leases.lock().unwrap().len(),1); // transferred, not prematurely retired
    f.slow_cleanup.store(true,Ordering::Release);
    let start=Instant::now();s.revoke();s.revoke();drop(s);
    let elapsed=start.elapsed();
    let deadline=Instant::now()+TIME;
    while !f.cleanup_entered.load(Ordering::Acquire)&&Instant::now()<deadline{std::thread::sleep(Duration::from_millis(2));}
    let entered=f.cleanup_entered.load(Ordering::Acquire);
    // Unblock native cleanup even if an assertion would fail.
    {let mut release=f.cleanup_release.lock().unwrap();*release=true;f.cleanup_wake.notify_all();}
    assert!(entered&&elapsed<Duration::from_millis(200));
    let deadline=Instant::now()+TIME;
    while f.released.load(Ordering::Acquire)!=3{assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(2));}
    assert!(f.leases.lock().unwrap().is_empty());
}

#[test]
fn disclosure_revalidates_selected_surface_and_current_permission_without_recapture(){
    for mode in 0..3{
        let f=Arc::new(Fixture::default());let broker=CuaBroker::new(f.clone());
        let s=session(&broker,Grant{screenshot:true,element_tree:true,..Default::default()});
        let snapshot=s.snapshot(SnapshotRequest{screenshot:true,element_tree:true},Cancellation::new(),TIME).unwrap();
        let review=s.prepare_disclosure(snapshot).unwrap();
        let validations=f.validations.load(Ordering::Acquire);
        match mode{
            0=>f.stale_surface.store(true,Ordering::Release), // same picker, new native incarnation
            1=>f.unavailable.store(true,Ordering::Release), // OS permission removed since capture
            _=>f.lose_capability_during_validation.store(true,Ordering::Release), // changes during revalidation
        }
        assert!(s.approve_disclosure(review,true,Cancellation::new()).is_err());
        assert!(!s.is_live());
        assert_eq!(f.snapshots.load(Ordering::Acquire),1); // no new pixels/text
        assert_eq!(f.effects.load(Ordering::Acquire),0);
        assert_eq!(f.validations.load(Ordering::Acquire),validations+(mode!=1) as usize);
        let deadline=Instant::now()+TIME;
        while f.released.load(Ordering::Acquire)==0&&Instant::now()<deadline{std::thread::sleep(Duration::from_millis(2));}
        assert_eq!(f.released.load(Ordering::Acquire),1);
    }
    let f=Arc::new(Fixture::default());let broker=CuaBroker::new(f.clone());let s=session(&broker,caps());
    let snapshot=snap(&s);let digest=snapshot.digest().to_owned();let review=s.prepare_disclosure(snapshot).unwrap();
    let validations=f.validations.load(Ordering::Acquire);
    let result=s.approve_disclosure(review,true,Cancellation::new()).unwrap();
    assert_eq!(result.digest,digest);
    assert_eq!(f.validations.load(Ordering::Acquire),validations+1);
    assert_eq!(f.snapshots.load(Ordering::Acquire),1);
    assert_eq!(f.effects.load(Ordering::Acquire),0);
}

#[test]
fn disclosure_timeout_or_live_cancellation_revokes_and_never_releases_data(){
    for cancel_inflight in [false,true]{
        let f=Arc::new(Fixture::default());let broker=CuaBroker::new(f.clone());let s=Arc::new(session(&broker,caps()));
        let review=s.prepare_disclosure(snap(&s)).unwrap();
        f.slow_validation.store(true,Ordering::Release);
        let cancellation=Cancellation::new();let child_cancel=cancellation.clone();let owner=s.clone();
        let timeout=if cancel_inflight{TIME}else{Duration::from_millis(200)};
        let (finish,finished)=std::sync::mpsc::sync_channel(1);
        let operation=std::thread::spawn(move||{let _=finish.send(owner.approve_disclosure_with_timeout(review,true,child_cancel,timeout));});
        let deadline=Instant::now()+TIME;
        while !f.validation_entered.load(Ordering::Acquire)&&Instant::now()<deadline{std::thread::sleep(Duration::from_millis(2));}
        let entered=f.validation_entered.load(Ordering::Acquire);
        if cancel_inflight{cancellation.cancel();}
        let result=finished.recv_timeout(TIME+TIME);
        // Global backend busy gate must remain held until the actual native
        // call returns, even though no disclosure was delivered to owner.
        let busy=broker.discover(Cancellation::new(),TIME).is_err();
        // Always release synthetic worker, even when timeout regresses.
        {let mut release=f.validation_release.lock().unwrap();*release=true;f.validation_wake.notify_all();}
        operation.join().unwrap();
        assert!(entered&&busy&&result.is_ok_and(|r|r.is_err())&&!s.is_live());
        assert_eq!(f.snapshots.load(Ordering::Acquire),1);
        assert_eq!(f.effects.load(Ordering::Acquire),0);
        let deadline=Instant::now()+TIME;
        while f.released.load(Ordering::Acquire)==0&&Instant::now()<deadline{std::thread::sleep(Duration::from_millis(2));}
        assert_eq!(f.released.load(Ordering::Acquire),1);
        assert!(s.snapshot(SnapshotRequest{element_tree:true,screenshot:false},Cancellation::new(),TIME).is_err());
    }
}
