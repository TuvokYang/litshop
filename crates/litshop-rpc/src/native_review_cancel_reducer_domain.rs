//! Isolated Unix full-duplex fixture for the staged ingress reducer and
//! *real* guarded owner Rules review. This is NOT a litshopd startup, native
//! production challenge schema, write endpoint or provider/UI action.
//! The actual native host must still independently validate its formal
//! reverse consent, then wire this exact domain cancel-only token.
use super::native_review_cancel_reducer as wire;
use anyhow::{anyhow,ensure,Context,Result};
use litshop_plugins::execution_result_guard::ResultGuard;
use litshop_research::owner_rule_policy::{
    OwnerRuleEditCancellation,OwnerRuleEditFailure,OwnerRuleEditReceipt,OwnerRuleEditReview,
};
use sha2::{Digest as _,Sha256};
use std::{
    io::{Read,Write},net::Shutdown,os::unix::net::UnixStream,path::{Path,PathBuf},
    sync::{Arc,Mutex,atomic::{AtomicUsize,Ordering},mpsc::sync_channel},
    thread::{self,JoinHandle},time::Duration,
};
const DEADLINE:Duration=Duration::from_secs(10);
const COMMIT:u32=169;const REVIEW:u32=168;const CANCEL:u32=170;
const OLD:&str="Review original source";
const DRAFT:&str="Record exact supporting evidence";

// Actual production domain token, not a second transport admission flag.
// Reader invokes only this pure atomic cancel-only method; the real review's
// SQLite commit path owns the only admission decision.
impl wire::CancelOnly for OwnerRuleEditCancellation{
    fn cancel(&self)->bool{OwnerRuleEditCancellation::cancel(self)}
}
fn w<T>(r:wire::Wire<T>)->Result<T>{r.map_err(|e|anyhow!("Fixture wire fault: {e:?}"))}
fn fixed_id(n:u64)->wire::Id{wire::Id::parse(format!("00000000-0000-4000-8000-{n:012x}").as_bytes()).expect("canonical fixture UUID")}
fn digest(data:&[u8])->wire::Digest{
    wire::Digest::parse(format!("{:x}",Sha256::digest(data)).as_bytes()).expect("canonical fixture digest")
}
fn varint(mut n:u64,out:&mut Vec<u8>){while n>=128{out.push((n as u8&0x7f)|128);n>>=7;}out.push(n as u8);}
fn num(tag:u32,n:u64,out:&mut Vec<u8>){varint(u64::from(tag)<<3,out);varint(n,out)}
fn bytes(tag:u32,v:&[u8],out:&mut Vec<u8>){varint((u64::from(tag)<<3)|2,out);varint(v.len() as u64,out);out.extend_from_slice(v)}
fn frame(direction:u32,id:u64,method:u32,body:&[u8])->Vec<u8>{
    let mut envelope=vec![];num(1,id,&mut envelope);bytes(method,body,&mut envelope);
    let mut payload=vec![];bytes(direction,&envelope,&mut payload);
    let mut framed=(payload.len() as u32).to_be_bytes().to_vec();framed.extend(payload);framed
}
fn key_body(k:wire::ReviewKey)->Vec<u8>{
    let mut v=vec![];bytes(1,k.owner.as_bytes(),&mut v);num(2,1,&mut v);num(3,k.application,&mut v);num(4,k.reverse,&mut v);
    bytes(5,k.review.as_bytes(),&mut v);bytes(6,k.request_sha.as_bytes(),&mut v);bytes(7,k.review_sha.as_bytes(),&mut v);bytes(8,k.edit_view.as_bytes(),&mut v);v
}
fn request_body(review:&OwnerRuleEditReview)->Vec<u8>{
    let mut request=vec![];num(1,review.expected_revision(),&mut request);
    for v in review.current_rules(){bytes(2,v.as_bytes(),&mut request)}
    for v in review.proposed_rules(){bytes(3,v.as_bytes(),&mut request)}
    request
}
fn challenge_for(review:&OwnerRuleEditReview)->(wire::ReviewKey,Vec<u8>,Vec<u8>){
    // Fixture-local typed old/new payload derived from the actual held
    // domain review, not a fabricated revision/default Rules row. Exact
    // ordered protobuf bytes/digests are verified before calling approve.
    // This is deliberately not the future production authoring wire schema.
    let request=request_body(review);
    let mut key=wire::ReviewKey{owner:fixed_id(1),operation:wire::Operation::OwnerRulesEdit,application:1,reverse:1,
        review:fixed_id(2),request_sha:digest(&request),review_sha:digest(&[]),edit_view:fixed_id(3)};
    let mut challenge=vec![];bytes(1,key.owner.as_bytes(),&mut challenge);num(2,key.application,&mut challenge);num(3,key.reverse,&mut challenge);
    bytes(4,key.review.as_bytes(),&mut challenge);bytes(5,key.edit_view.as_bytes(),&mut challenge);bytes(6,key.request_sha.as_bytes(),&mut challenge);
    bytes(7,&request,&mut challenge);key.review_sha=digest(&challenge);
    bytes(8,key.review_sha.as_bytes(),&mut challenge);
    (key,request,challenge)
}
fn approval(k:wire::ReviewKey)->Vec<u8>{let mut v=vec![];bytes(1,&key_body(k),&mut v);num(2,1,&mut v);v}
fn cancel_frame(k:wire::ReviewKey)->Vec<u8>{let mut v=vec![];bytes(1,&key_body(k),&mut v);frame(1,2,CANCEL,&v)}

struct Case{
    _temp:tempfile::TempDir,registry:PathBuf,review:OwnerRuleEditReview,guard:ResultGuard,
}
impl Case{
    fn new()->Result<Self>{
        let temp=tempfile::tempdir()?;let registry=temp.path().canonicalize()?.join("agent-profiles.json");
        let guard=ResultGuard::default();
        let initial=OwnerRuleEditReview::prepare_global(&registry,vec![OLD.into()],&guard)?.approve_global_guarded(true,&guard)?;
        assert_eq!(initial,OwnerRuleEditReceipt{revision:1,changed:true});
        let review=OwnerRuleEditReview::prepare_global(&registry,vec![DRAFT.into()],&guard)?;
        assert_eq!(review.expected_revision(),1);assert_eq!(review.current_rules(),&[OLD.to_owned()]);assert_eq!(review.proposed_rules(),&[DRAFT.to_owned()]);
        Ok(Self{_temp:temp,registry,review,guard})
    }
}
fn saved(registry:&Path,expected_revision:u64,expected:&str)->Result<()>{
    let guard=ResultGuard::default();
    let reopened=OwnerRuleEditReview::prepare_global(registry,vec![],&guard)?;
    assert_eq!(reopened.expected_revision(),expected_revision);
    assert_eq!(reopened.current_rules(),&[expected.to_owned()]);Ok(())
}

struct ApprovedFixture{
    peer:UnixStream,owner:wire::OwnerPort,reader:JoinHandle<wire::Wire<wire::Closed>>,key:wire::ReviewKey,
}
impl ApprovedFixture{
    fn prepare(review:&OwnerRuleEditReview)->Result<Self>{
        let (key,request,challenge)=challenge_for(review);
        let (mut peer,backend)=UnixStream::pair()?;peer.set_read_timeout(Some(DEADLINE))?;peer.set_write_timeout(Some(DEADLINE))?;
        // Duplicate stream endpoint is write-only by construction here:
        // ReaderPort alone owns inbound Read. Only the owner sends challenge.
        let mut output=backend.try_clone()?;output.set_write_timeout(Some(DEADLINE))?;
        let (reader,owner)=wire::mailbox(key.owner);let reader=thread::spawn(move||reader.run(backend));
        peer.write_all(&frame(1,key.application,COMMIT,&request))?;
        match w(owner.next())?{
            wire::OwnerEvent::Application(e)=>ensure!(e.id==key.application&&e.method==COMMIT&&e.body==request,"Wrong fixture request"),
            _=>return Err(anyhow!("Unexpected fixture owner event")),
        }
        // Pin the actual move-only review's shared cancel-only token BEFORE
        // emitting any approval challenge. The reader cannot commit or
        // prepare another review; it has only this one handle.
        w(owner.register(key,Arc::new(review.cancellation())))?;
        let outbound=frame(3,key.reverse,REVIEW,&challenge);
        output.write_all(&outbound)?;
        let mut received=vec![0u8;outbound.len()];peer.read_exact(&mut received)?;
        ensure!(received==outbound,"Exact fixture challenge changed");
        drop(output);Ok(Self{peer,owner,reader,key})
    }
    fn decide(&mut self,body:&[u8])->Result<()>{
        self.peer.write_all(&frame(4,self.key.reverse,REVIEW,body))?;
        match w(self.owner.reverse(self.key))?{
            // The reader intentionally forwards opaque bytes. It cannot
            // grant approval by seeing a correctly framed response.
            wire::ReverseEvent::Response(e)=>ensure!(e.id==self.key.reverse&&e.method==REVIEW&&e.body==approval(self.key),"Exact fixture decision changed"),
            _=>return Err(anyhow!("Unexpected fixture reverse result")),
        }
        Ok(())
    }
    fn exchange(review:&OwnerRuleEditReview)->Result<Self>{
        let mut f=Self::prepare(review)?;let exact=approval(f.key);f.decide(&exact)?;
        // Controlled fixture positive decision is validated exactly above.
        // There is still no row admission until the real domain call.
        Ok(f)
    }
    fn close(self)->Result<wire::Closed>{
        self.peer.shutdown(Shutdown::Write)?;
        w(self.reader.join().map_err(|_|anyhow!("Fixture reader panicked"))?)
    }
}

#[test]
fn actual_rules_transaction_eof_before_commit_preserves_exact_saved_row()->Result<()>{
    let Case{_temp,registry,review,guard}=Case::new()?;
    let hold=review.cancellation();
    let ApprovedFixture{peer,owner,reader,key}=ApprovedFixture::exchange(&review)?;
    // In the reviewed existing-row path, the domain checks the proposed
    // text once before BEGIN and again AFTER tx.execute, immediately before
    // its physical identity check and atomic row COMMIT admission. Old-row
    // validation uses different fixture text. Hold the second exact draft
    // check, with a bounded timeout, without creating a production hook.
    let (staged_tx,staged_rx)=sync_channel(1);let (resume_tx,resume_rx)=sync_channel(1);
    let seen=Arc::new(AtomicUsize::new(0));let calls=seen.clone();let resume=Mutex::new(resume_rx);
    guard.replace_matcher(Arc::new(move|bytes|{
        if bytes!=DRAFT.as_bytes(){return false}
        if calls.fetch_add(1,Ordering::AcqRel)==1{
            if staged_tx.send(()).is_err(){return true}
            return resume.lock().map_or(true,|r|r.recv_timeout(DEADLINE).is_err())
        }
        false
    }));
    let writer=thread::spawn(move||{
        let result=review.approve_global_guarded(true,&guard);
        let finished=owner.finish(key.application);
        (result,finished)
    });
    staged_rx.recv_timeout(DEADLINE).context("Actual transaction did not reach its post-UPDATE precommit fence")?;
    // Reader observes real OS half-close WHILE the SQLite transaction is
    // held before admission. Join reader before allowing the domain to
    // advance; outcome cannot be attributed to a test timing guess.
    peer.shutdown(Shutdown::Write)?;
    let observed=w(reader.join().map_err(|_|anyhow!("Fixture reader panicked"))?)?;
    assert_eq!(observed,wire::Closed{cause:wire::CloseCause::Eof,cancellation_won:Some(true)});
    resume_tx.send(())?;
    let (result,finish)=writer.join().map_err(|_|anyhow!("Fixture writer panicked"))?;
    assert_eq!(seen.load(Ordering::Acquire),2);
    assert_eq!(result,Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:false}));
    assert!(w(finish)?.is_none(),"EOF cannot invent a cancellation reply");
    assert!(!hold.cancel(),"consumed review cannot be cancelled/reused");
    saved(&registry,1,OLD)?;
    Ok(())
}

#[test]
fn actual_rules_exact_control_after_reverse_cancels_real_held_review()->Result<()>{
    let Case{_temp,registry,review,guard}=Case::new()?;
    let mut fixture=ApprovedFixture::exchange(&review)?;
    fixture.peer.write_all(&cancel_frame(fixture.key))?;
    let receipt=w(fixture.owner.wait_cancel())?;
    assert_eq!(receipt,wire::CancelReceipt{id:2,key:fixture.key,disposition:wire::CancelDisposition::AcceptedBeforeCommit});
    assert_eq!(review.approve_global_guarded(true,&guard),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:false}));
    assert_eq!(w(fixture.owner.finish(fixture.key.application))?,Some(receipt));
    assert_eq!(fixture.close()?.cause,wire::CloseCause::Eof);
    saved(&registry,1,OLD)?;
    Ok(())
}

#[test]
fn actual_rules_verified_sqlite_commit_is_not_retracted_by_late_control()->Result<()>{
    let Case{_temp,registry,review,guard}=Case::new()?;
    let cancellation=review.cancellation();
    let mut fixture=ApprovedFixture::exchange(&review)?;
    // Real SQLite transaction returned a verified durable receipt. No
    // fixture boolean substitutes for the domain result at this boundary.
    let saved_receipt=review.approve_global_guarded(true,&guard)?;
    assert_eq!(saved_receipt,OwnerRuleEditReceipt{revision:2,changed:true});
    assert!(!cancellation.cancel());
    fixture.peer.write_all(&cancel_frame(fixture.key))?;
    let control=w(fixture.owner.wait_cancel())?;
    assert_eq!(control,wire::CancelReceipt{id:2,key:fixture.key,disposition:wire::CancelDisposition::TooLate});
    assert_eq!(w(fixture.owner.finish(fixture.key.application))?,Some(control));
    assert_eq!(fixture.close()?.cause,wire::CloseCause::Eof);
    saved(&registry,2,DRAFT)?;
    Ok(())
}

#[test]
fn actual_rules_tampered_reverse_is_not_approval_and_wrong_control_is_not_authority()->Result<()>{
    let Case{_temp,registry,review,guard}=Case::new()?;
    let mut fixture=ApprovedFixture::prepare(&review)?;
    let mut altered=approval(fixture.key);*altered.last_mut().context("Missing fixture decision")?=0;
    assert!(fixture.decide(&altered).is_err(),"Opaque reverse envelope alone cannot approve");
    assert!(w(fixture.owner.finish(fixture.key.application))?.is_none());
    drop(review);assert_eq!(fixture.close()?.cause,wire::CloseCause::Eof);
    saved(&registry,1,OLD)?;

    // Wrong but well-formed cancel receipt must not revoke the good token
    // or confer an effect. The exact native fixture decision remains
    // independently required before a real guarded commit.
    let review=OwnerRuleEditReview::prepare_global(&registry,vec![DRAFT.into()],&guard)?;
    let mut fixture=ApprovedFixture::prepare(&review)?;
    let mut wrong=fixture.key;wrong.review_sha=digest(b"Wrong fixture review");
    fixture.peer.write_all(&cancel_frame(wrong))?;
    let control=w(fixture.owner.wait_cancel())?;
    assert_eq!(control,wire::CancelReceipt{id:2,key:wrong,disposition:wire::CancelDisposition::NotAvailable});
    let exact=approval(fixture.key);fixture.decide(&exact)?;
    assert_eq!(review.approve_global_guarded(true,&guard)?,OwnerRuleEditReceipt{revision:2,changed:true});
    assert_eq!(w(fixture.owner.finish(fixture.key.application))?,Some(control));
    assert_eq!(fixture.close()?.cause,wire::CloseCause::Eof);saved(&registry,2,DRAFT)?;
    Ok(())
}
