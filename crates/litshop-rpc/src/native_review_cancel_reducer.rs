//! Test-only staged ingress port for native reviewed cancellation. Not a
//! production parser/dispatcher, startup mode, domain gate or write endpoint.
//! The future adapter must bind the actual move-only owner's cancellation
//! token and separately validate/approve the full reverse typed decision.
//! No capability or existing synchronous serve path is changed.
use crate::{MAX_FRAME_BYTES, MAX_SAFE_ID};
use std::{
    collections::BTreeSet,
    io::{self, Read},
    sync::{Arc, Condvar, Mutex, MutexGuard},
};

const CANCEL_METHOD: u32 = 170; // proposed, not present in production proto
const RULES_COMMIT_METHOD: u32 = 169;
const RULES_DECISION: u32 = 168;
const MAX_REVIEW_IDS: usize = 8192;
const MAX_CANCEL_PAYLOAD: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault { Malformed, Protocol, Poisoned }
pub(super) type Wire<T> = Result<T, Fault>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Id([u8; 36]);
impl Id {
    pub(super) fn as_bytes(&self)->&[u8;36]{&self.0}
    pub(super) fn parse(v: &[u8]) -> Wire<Self> {
        let bytes: [u8; 36] = v.try_into().map_err(|_| Fault::Malformed)?;
        if !bytes.iter().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) { *b == b'-' }
            else { b.is_ascii_digit() || matches!(*b, b'a'..=b'f') }
        }) || bytes[14] != b'4' || !matches!(bytes[19], b'8' | b'9' | b'a' | b'b') {
            return Err(Fault::Malformed);
        }
        Ok(Self(bytes))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Digest([u8; 64]);
impl Digest {
    pub(super) fn as_bytes(&self)->&[u8;64]{&self.0}
    pub(super) fn parse(v: &[u8]) -> Wire<Self> {
        let bytes: [u8; 64] = v.try_into().map_err(|_| Fault::Malformed)?;
        if !bytes.iter().all(|b| b.is_ascii_digit() || matches!(*b,b'a'..=b'f')) { return Err(Fault::Malformed); }
        Ok(Self(bytes))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation { OwnerRulesEdit }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ReviewKey {
    pub(super) owner: Id, pub(super) operation: Operation, pub(super) application: u64, pub(super) reverse: u64,
    pub(super) review: Id, pub(super) request_sha: Digest, pub(super) review_sha: Digest, pub(super) edit_view: Id,
}
fn request_id(v: u64) -> Wire<u64> {
    if (1..=MAX_SAFE_ID).contains(&v) { Ok(v) } else { Err(Fault::Malformed) }
}

// Check ORIGINAL nested bytes before any prost merging. This tiny staged
// decoder admits only the proposed fixed control and existing strict envelope
// shape; legacy production decoding remains framing.rs. Normal/reverse
// contents stay opaque for the owner to validate, never authorize here.
fn varint(input: &mut &[u8]) -> Wire<u64> {
    let mut value = 0u64;
    for i in 0..10 {
        let (&byte, rest) = input.split_first().ok_or(Fault::Malformed)?;
        *input = rest;
        if i == 9 && byte > 1 { return Err(Fault::Malformed); }
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            if i > 0 && byte == 0 { return Err(Fault::Malformed); } // noncanonical
            return Ok(value);
        }
    }
    Err(Fault::Malformed)
}
fn key(input: &mut &[u8]) -> Wire<(u32,u8)> {
    let v = varint(input)?;
    let tag = u32::try_from(v >> 3).map_err(|_| Fault::Malformed)?;
    let typ = (v & 7) as u8;
    if tag == 0 || tag > 0x1fff_ffff || !matches!(typ,0|2) { return Err(Fault::Malformed); }
    Ok((tag,typ))
}
fn bytes<'a>(input: &mut &'a [u8]) -> Wire<&'a [u8]> {
    let n = usize::try_from(varint(input)?).map_err(|_| Fault::Malformed)?;
    if n > input.len() { return Err(Fault::Malformed); }
    let (v,rest)=input.split_at(n);*input=rest;Ok(v)
}
fn parse_review_key(mut input: &[u8]) -> Wire<ReviewKey> {
    let(mut owner,mut operation,mut app,mut reverse,mut review,mut req,mut rev,mut edit)=(None,None,None,None,None,None,None,None);
    while !input.is_empty() {
        match key(&mut input)? {
            (1,2) if owner.is_none()=>owner=Some(Id::parse(bytes(&mut input)?)?),
            (2,0) if operation.is_none()=>{if varint(&mut input)?!=1{return Err(Fault::Malformed)}operation=Some(Operation::OwnerRulesEdit);},
            (3,0) if app.is_none()=>app=Some(request_id(varint(&mut input)?)?),
            (4,0) if reverse.is_none()=>reverse=Some(request_id(varint(&mut input)?)?),
            (5,2) if review.is_none()=>review=Some(Id::parse(bytes(&mut input)?)?),
            (6,2) if req.is_none()=>req=Some(Digest::parse(bytes(&mut input)?)?),
            (7,2) if rev.is_none()=>rev=Some(Digest::parse(bytes(&mut input)?)?),
            (8,2) if edit.is_none()=>edit=Some(Id::parse(bytes(&mut input)?)?),
            _=>return Err(Fault::Malformed),
        }
    }
    Ok(ReviewKey{owner:owner.ok_or(Fault::Malformed)?,operation:operation.ok_or(Fault::Malformed)?,
        application:app.ok_or(Fault::Malformed)?,reverse:reverse.ok_or(Fault::Malformed)?,
        review:review.ok_or(Fault::Malformed)?,request_sha:req.ok_or(Fault::Malformed)?,
        review_sha:rev.ok_or(Fault::Malformed)?,edit_view:edit.ok_or(Fault::Malformed)?})
}
fn parse_cancel(mut input: &[u8]) -> Wire<ReviewKey> {
    if input.len()>MAX_CANCEL_PAYLOAD || key(&mut input)?!=(1,2){return Err(Fault::Malformed)}
    let v=bytes(&mut input)?;
    if !input.is_empty(){return Err(Fault::Malformed)}
    parse_review_key(v)
}
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Envelope { pub(super) id: u64, pub(super) method: u32, pub(super) body: Vec<u8> }
#[derive(Debug, PartialEq, Eq)]
enum Incoming { Application(Envelope), Reverse(Envelope), Cancel{ id:u64, key:ReviewKey } }
fn parse_frame(mut input: &[u8]) -> Wire<Incoming> {
    if input.is_empty()||input.len()>MAX_FRAME_BYTES{return Err(Fault::Malformed)}
    let (direction,typ)=key(&mut input)?;
    if !matches!(direction,1|4)||typ!=2{return Err(Fault::Malformed)}
    let mut body=bytes(&mut input)?;
    if !input.is_empty(){return Err(Fault::Malformed)}
    let(mut id,mut method)=(None,None);
    while !body.is_empty(){
        match key(&mut body)?{
            (1,0) if id.is_none()=>id=Some(request_id(varint(&mut body)?)?),
            (tag,2) if tag>=2&&method.is_none()=>method=Some((tag,bytes(&mut body)?)),
            _=>return Err(Fault::Malformed),
        }
    }
    let id=id.ok_or(Fault::Malformed)?;
    let (method,payload)=method.ok_or(Fault::Malformed)?;
    if direction==1&&method==CANCEL_METHOD{return Ok(Incoming::Cancel{id,key:parse_cancel(payload)?})}
    let e=Envelope{id,method,body:payload.to_vec()};
    Ok(if direction==1{Incoming::Application(e)}else{Incoming::Reverse(e)})
}
fn receive_frame(input:&mut impl Read)->Wire<Option<Incoming>>{
    let mut header=[0u8;4];
    loop{
        match input.read(&mut header[..1]){
            Ok(0)=>return Ok(None),Ok(1)=>break,Err(e) if e.kind()==io::ErrorKind::Interrupted=>continue,
            _=>return Err(Fault::Malformed),
        }
    }
    input.read_exact(&mut header[1..]).map_err(|_|Fault::Malformed)?;
    let n=u32::from_be_bytes(header) as usize;
    if !(1..=MAX_FRAME_BYTES).contains(&n){return Err(Fault::Malformed)}
    let mut body=vec![0;n];input.read_exact(&mut body).map_err(|_|Fault::Malformed)?;
    parse_frame(&body).map(Some)
}

// An internal cancel-only port; the production implementation must wrap
// the actual domain-owned token (not a mirrored transport flag or callback).
// The implementations remain test-only: a deterministic gate and the
// sibling controlled fixture wrapping the actual domain token.
pub(super) trait CancelOnly: Send+Sync { fn cancel(&self)->bool; }

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum CancelDisposition { AcceptedBeforeCommit, TooLate, NotAvailable }
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct CancelReceipt { pub(super) id:u64, pub(super) key:ReviewKey, pub(super) disposition:CancelDisposition }
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum CloseCause{Eof,Fault(Fault)}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct Closed { pub(super) cause:CloseCause, pub(super) cancellation_won:Option<bool> }
struct ActiveReview{
    key:ReviewKey, gate:Arc<dyn CancelOnly>,
    reverse_slot:Option<Envelope>, reverse_seen:bool, reverse_taken:bool,cancelled:bool,
}
struct Pending{
    id:u64,method:u32,application_slot:Option<Envelope>,taken:bool,review:Option<ActiveReview>,
}
struct Tombstone{key:ReviewKey,late_available:bool}
struct State{
    owner:Id,last_app:u64,last_reverse:u64,used_reviews:BTreeSet<Id>,
    pending:Option<Pending>,receipt:Option<CancelReceipt>,tombstone:Option<Tombstone>,
    closed:Option<Closed>,
}
impl State{
    fn new(owner:Id)->Self{Self{owner,last_app:0,last_reverse:0,used_reviews:BTreeSet::new(),
        pending:None,receipt:None,tombstone:None,closed:None}}
    fn close(&mut self,cause:CloseCause)->Closed{
        if let Some(c)=self.closed{return c}
        let mut cancellation_won=None;
        if let Some(p)=self.pending.as_mut(){
            p.application_slot=None;
            if let Some(r)=p.review.as_mut(){
                cancellation_won=Some(r.gate.cancel());r.reverse_slot=None;
            }
        }
        self.receipt=None;self.tombstone=None;
        let c=Closed{cause,cancellation_won};self.closed=Some(c);c
    }
    fn ingest(&mut self,incoming:Incoming)->Wire<()>{
        if self.closed.is_some(){return Err(Fault::Protocol)}
        match incoming{
            Incoming::Application(e)=>{
                if e.id<=self.last_app||self.pending.is_some()||self.receipt.is_some(){return Err(Fault::Protocol)}
                self.last_app=e.id;self.tombstone=None;
                self.pending=Some(Pending{id:e.id,method:e.method,application_slot:Some(e),taken:false,review:None});
            }
            Incoming::Reverse(e)=>{
                let r=self.pending.as_mut().and_then(|p|p.review.as_mut()).ok_or(Fault::Protocol)?;
                if r.cancelled||r.reverse_seen||e.id!=r.key.reverse||e.method!=RULES_DECISION{return Err(Fault::Protocol)}
                r.reverse_seen=true;r.reverse_slot=Some(e);
            }
            Incoming::Cancel{id,key}=>{
                if id<=self.last_app||self.receipt.is_some(){return Err(Fault::Protocol)}
                let disposition=if let Some(p)=self.pending.as_mut(){
                    match p.review.as_mut(){
                        Some(r) if r.key==key=>{
                            if r.gate.cancel(){r.cancelled=true;r.reverse_slot=None;CancelDisposition::AcceptedBeforeCommit}
                            else{CancelDisposition::TooLate}
                        }
                        // A well-formed wrong identity does not revoke the
                        // good review or redirect a cancel to a successor.
                        _=>CancelDisposition::NotAvailable,
                    }
                }else{
                    // Narrow idle exception only for the just-finished exact
                    // review; one late receipt, never a generic idle cancel.
                    let t=self.tombstone.as_mut().ok_or(Fault::Protocol)?;
                    if t.key!=key||!t.late_available{return Err(Fault::Protocol)}
                    t.late_available=false;CancelDisposition::TooLate
                };
                self.last_app=id;self.receipt=Some(CancelReceipt{id,key,disposition});
            }
        }
        Ok(())
    }
    fn register(&mut self,key:ReviewKey,gate:Arc<dyn CancelOnly>)->Wire<()>{
        let p=self.pending.as_mut().ok_or(Fault::Protocol)?;
        if self.closed.is_some()||!p.taken||p.review.is_some()||p.id!=key.application||
            p.method!=RULES_COMMIT_METHOD||key.owner!=self.owner||key.operation!=Operation::OwnerRulesEdit||
            self.last_reverse.checked_add(1)!=Some(key.reverse)||key.reverse>MAX_SAFE_ID||
            self.used_reviews.len()>=MAX_REVIEW_IDS||self.used_reviews.contains(&key.review){
            return Err(Fault::Protocol)
        }
        self.last_reverse=key.reverse;self.used_reviews.insert(key.review);
        p.review=Some(ActiveReview{key,gate,reverse_slot:None,reverse_seen:false,reverse_taken:false,cancelled:false});Ok(())
    }
    fn finish(&mut self,application:u64)->Wire<Option<CancelReceipt>>{
        let p=self.pending.as_ref().ok_or(Fault::Protocol)?;
        if !p.taken||p.id!=application{return Err(Fault::Protocol)}
        if let Some(r)=p.review.as_ref(){
            if self.closed.is_none()&&!r.reverse_taken&&!r.cancelled{return Err(Fault::Protocol)}
        }
        let p=self.pending.take().ok_or(Fault::Protocol)?;
        let receipt=self.receipt.take();
        if self.closed.is_none(){
            self.tombstone=p.review.map(|r|Tombstone{key:r.key,late_available:receipt.is_none()});
        }
        Ok(receipt)
    }
}
struct Shared{state:Mutex<State>,changed:Condvar}
impl Shared{
    fn lock(&self)->Wire<MutexGuard<'_,State>>{self.state.lock().map_err(|_|Fault::Poisoned)}
    fn wait<'a>(&self,s:MutexGuard<'a,State>)->Wire<MutexGuard<'a,State>>{self.changed.wait(s).map_err(|_|Fault::Poisoned)}
}
// Separate non-clone ports. Only ReaderPort::run owns the input; no owner
// path reads the same stream. Owner never writes via this reducer.
pub(super) struct ReaderPort(Arc<Shared>);
pub(super) struct OwnerPort(Arc<Shared>);
pub(super) fn mailbox(owner:Id)->(ReaderPort,OwnerPort){
    let shared=Arc::new(Shared{state:Mutex::new(State::new(owner)),changed:Condvar::new()});
    (ReaderPort(shared.clone()),OwnerPort(shared))
}
impl ReaderPort{
    pub(super) fn run(self,mut input:impl Read)->Wire<Closed>{
        loop{
            let incoming=receive_frame(&mut input);
            let mut state=self.0.lock()?;
            let cause=match incoming{
                Ok(Some(frame))=>match state.ingest(frame){Ok(())=>{self.0.changed.notify_all();continue},Err(e)=>CloseCause::Fault(e)},
                Ok(None)=>CloseCause::Eof,Err(e)=>CloseCause::Fault(e),
            };
            let result=state.close(cause);self.0.changed.notify_all();return Ok(result)
        }
    }
}
#[derive(Debug,PartialEq,Eq)]
pub(super) enum OwnerEvent{Application(Envelope),LateCancel(CancelReceipt),Closed(Closed)}
#[derive(Debug,PartialEq,Eq)]
pub(super) enum ReverseEvent{Response(Envelope),Cancelled,Closed(Closed)}
impl OwnerPort{
    pub(super) fn next(&self)->Wire<OwnerEvent>{
        let mut s=self.0.lock()?;
        loop{
            if let Some(c)=s.closed{return Ok(OwnerEvent::Closed(c))}
            if s.pending.is_none(){
                if let Some(r)=s.receipt.take(){return Ok(OwnerEvent::LateCancel(r))}
            }
            if let Some(p)=s.pending.as_mut(){
                if let Some(e)=p.application_slot.take(){p.taken=true;return Ok(OwnerEvent::Application(e))}
                return Err(Fault::Protocol) // one normal request at a time
            }
            s=self.0.wait(s)?;
        }
    }
    pub(super) fn register(&self,key:ReviewKey,gate:Arc<dyn CancelOnly>)->Wire<()>{
        // On error the owner must discard its unregistered prepared effect;
        // the reducer cannot cancel an arbitrary, not-yet-bound token.
        self.0.lock()?.register(key,gate)
    }
    pub(super) fn reverse(&self,key:ReviewKey)->Wire<ReverseEvent>{
        let mut s=self.0.lock()?;
        loop{
            if let Some(c)=s.closed{return Ok(ReverseEvent::Closed(c))}
            let r=s.pending.as_mut().and_then(|p|p.review.as_mut()).ok_or(Fault::Protocol)?;
            if r.key!=key||r.reverse_taken{return Err(Fault::Protocol)}
            if r.cancelled{return Ok(ReverseEvent::Cancelled)}
            if let Some(e)=r.reverse_slot.take(){r.reverse_taken=true;return Ok(ReverseEvent::Response(e))}
            s=self.0.wait(s)?;
        }
    }
    pub(super) fn finish(&self,application:u64)->Wire<Option<CancelReceipt>>{
        self.0.lock()?.finish(application)
    }
    // Controlled fixture observers; not production dispatch or UI polling.
    pub(super) fn wait_cancel(&self)->Wire<CancelReceipt>{
        let mut s=self.0.lock()?;
        loop{
            if s.closed.is_some(){return Err(Fault::Protocol)}
            if let Some(r)=s.receipt{return Ok(r)}
            s=self.0.wait(s)?;
        }
    }
    pub(super) fn wait_closed(&self)->Wire<Closed>{
        let mut s=self.0.lock()?;
        loop{if let Some(c)=s.closed{return Ok(c)}s=self.0.wait(s)?;}
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{sync::{atomic::{AtomicU8,Ordering},mpsc::{sync_channel,Receiver,SyncSender},Barrier},thread::{self,JoinHandle}};
    // Actual CAS race in fixture; not a claim to have committed a Rules row.
    #[derive(Default)]
    struct Gate(AtomicU8);
    impl Gate{fn admit(&self)->bool{self.0.compare_exchange(0,2,Ordering::AcqRel,Ordering::Acquire).is_ok()}}
    impl CancelOnly for Gate{fn cancel(&self)->bool{match self.0.compare_exchange(0,1,Ordering::AcqRel,Ordering::Acquire){Ok(_)=>true,Err(s)=>s==1}}}
    fn uid(n:u64)->Id{Id::parse(format!("00000000-0000-4000-8000-{n:012x}").as_bytes()).unwrap()}
    fn identity(application:u64,reverse:u64,number:u64)->ReviewKey{
        ReviewKey{owner:uid(1),operation:Operation::OwnerRulesEdit,application,reverse,review:uid(number+10),
            request_sha:Digest([b'a';64]),review_sha:Digest([b'b';64]),edit_view:uid(number+100)}
    }
    fn put_varint(mut n:u64,out:&mut Vec<u8>){while n>=128{out.push((n as u8&0x7f)|128);n>>=7;}out.push(n as u8);}
    fn put_num(tag:u32,n:u64,out:&mut Vec<u8>){put_varint(u64::from(tag)<<3,out);put_varint(n,out)}
    fn put_bytes(tag:u32,v:&[u8],out:&mut Vec<u8>){put_varint((u64::from(tag)<<3)|2,out);put_varint(v.len() as u64,out);out.extend_from_slice(v)}
    fn key_bytes(k:ReviewKey)->Vec<u8>{
        let mut v=vec![];put_bytes(1,&k.owner.0,&mut v);put_num(2,1,&mut v);put_num(3,k.application,&mut v);
        put_num(4,k.reverse,&mut v);put_bytes(5,&k.review.0,&mut v);put_bytes(6,&k.request_sha.0,&mut v);
        put_bytes(7,&k.review_sha.0,&mut v);put_bytes(8,&k.edit_view.0,&mut v);v
    }
    fn cancel_body(k:ReviewKey)->Vec<u8>{let mut body=vec![];put_bytes(1,&key_bytes(k),&mut body);body}
    fn raw(direction:u32,id:u64,method:u32,body:&[u8])->Vec<u8>{
        let mut m=vec![];put_num(1,id,&mut m);put_bytes(method,body,&mut m);
        let mut v=vec![];put_bytes(direction,&m,&mut v);let mut framed=(v.len() as u32).to_be_bytes().to_vec();framed.extend(v);framed
    }
    // Controlled receiver chunks provide actual blocking Read and EOF, even
    // on platforms without UnixStream. Only one worker owns this reader.
    struct Chunks{receiver:Receiver<Vec<u8>>,pending:io::Cursor<Vec<u8>>}
    impl Read for Chunks{
        fn read(&mut self,buf:&mut [u8])->io::Result<usize>{
            loop{let n=self.pending.read(buf)?;if n>0||buf.is_empty(){return Ok(n)}
                match self.receiver.recv(){Ok(bytes)=>self.pending=io::Cursor::new(bytes),Err(_)=>return Ok(0)}
            }
        }
    }
    struct Fixture{owner:OwnerPort,tx:Option<SyncSender<Vec<u8>>>,thread:JoinHandle<Wire<Closed>>}
    impl Fixture{
        fn new()->Self{
            let(reader,owner)=mailbox(uid(1));let(tx,receiver)=sync_channel(4);
            let thread=thread::spawn(move||reader.run(Chunks{receiver,pending:io::Cursor::new(vec![])}));
            Self{owner,tx:Some(tx),thread}
        }
        fn frame(&self,bytes:Vec<u8>){self.tx.as_ref().unwrap().send(bytes).unwrap();}
        fn request(&self,id:u64){self.frame(raw(1,id,RULES_COMMIT_METHOD,&[1]));assert!(matches!(self.owner.next().unwrap(),OwnerEvent::Application(e) if e.id==id));}
        fn review(&self,k:ReviewKey)->Arc<Gate>{
            self.request(k.application);let gate=Arc::new(Gate::default());self.owner.register(k,gate.clone()).unwrap();gate
        }
        fn decision(&self,k:ReviewKey){self.frame(raw(4,k.reverse,RULES_DECISION,&[8,1]));assert!(matches!(self.owner.reverse(k).unwrap(),ReverseEvent::Response(e) if e.body==[8,1]));}
        fn cancel(&self,id:u64,k:ReviewKey){self.frame(raw(1,id,CANCEL_METHOD,&cancel_body(k)));}
        fn eof(&mut self)->Closed{drop(self.tx.take());self.owner.wait_closed().unwrap()}
        fn join(mut self)->Closed{drop(self.tx.take());self.thread.join().unwrap().unwrap()}
    }

    #[test]
    fn exact_raw_cancel_rejects_duplicate_unknown_wrong_type_and_truncation(){
        let k=identity(1,1,1);let body=cancel_body(k);
        assert_eq!(parse_frame(&raw(1,2,CANCEL_METHOD,&body)[4..]),Ok(Incoming::Cancel{id:2,key:k}));
        let mut duplicate=key_bytes(k);put_bytes(1,&uid(2).0,&mut duplicate);
        let mut unknown=key_bytes(k);put_num(9,1,&mut unknown);
        let mut wrong_type=key_bytes(k);put_bytes(4,&[1],&mut wrong_type);
        let mut invalid_id=key_bytes(k);invalid_id[2]=b'X';
        let mut noncanonical=key_bytes(k);noncanonical.splice(0..1,[0x8a,0]);
        let mut missing=key_bytes(k);missing.truncate(missing.len()-38); // edit view missing
        let mut invalid_enum=key_bytes(k);invalid_enum[39]=2; // exact operation tag/value after owner
        let mut bad_digest=k;bad_digest.review_sha=Digest([b'A';64]);
        for invalid in [duplicate,unknown,wrong_type,invalid_id,noncanonical,missing,invalid_enum,key_bytes(bad_digest)]{
            let mut msg=vec![];put_bytes(1,&invalid,&mut msg);assert_eq!(parse_frame(&raw(1,2,CANCEL_METHOD,&msg)[4..]),Err(Fault::Malformed));
        }
        let mut duplicate_outer=body.clone();duplicate_outer.extend_from_slice(&body);
        assert!(parse_frame(&raw(1,2,CANCEL_METHOD,&duplicate_outer)[4..]).is_err());
        let mut truncated=raw(1,2,CANCEL_METHOD,&body);truncated.pop();assert_eq!(receive_frame(&mut truncated.as_slice()),Err(Fault::Malformed));
        assert_eq!(receive_frame(&mut [].as_slice()),Ok(None));
        let too_big=((MAX_FRAME_BYTES+1) as u32).to_be_bytes();assert_eq!(receive_frame(&mut too_big.as_slice()),Err(Fault::Malformed));
        assert!(parse_frame(&raw(1,MAX_SAFE_ID+1,CANCEL_METHOD,&body)[4..]).is_err());
        assert!(parse_frame(&raw(3,2,CANCEL_METHOD,&body)[4..]).is_err());
        let mut duplicate_id=vec![];put_num(1,2,&mut duplicate_id);put_num(1,3,&mut duplicate_id);put_bytes(CANCEL_METHOD,&body,&mut duplicate_id);
        let mut outer=vec![];put_bytes(1,&duplicate_id,&mut outer);assert!(parse_frame(&outer).is_err());
        let mut multiple_methods=vec![];put_num(1,2,&mut multiple_methods);put_bytes(CANCEL_METHOD,&body,&mut multiple_methods);put_bytes(3,&[],&mut multiple_methods);
        let mut outer=vec![];put_bytes(1,&multiple_methods,&mut outer);assert!(parse_frame(&outer).is_err());
    }
    #[test]
    fn actual_reader_cancel_before_reverse_wakes_owner_and_consumes_once(){
        let mut f=Fixture::new();let k=identity(1,1,1);let gate=f.review(k);
        f.cancel(2,k);assert_eq!(f.owner.reverse(k).unwrap(),ReverseEvent::Cancelled);
        assert!(!gate.admit());
        assert_eq!(f.owner.finish(1).unwrap().unwrap().disposition,CancelDisposition::AcceptedBeforeCommit);
        assert_eq!(f.eof().cause,CloseCause::Eof);f.join();
    }
    #[test]
    fn positive_reverse_then_eof_and_exact_cancel_before_admission(){
        let mut f=Fixture::new();let k=identity(1,1,1);let gate=f.review(k);f.decision(k);
        assert_eq!(f.eof(),Closed{cause:CloseCause::Eof,cancellation_won:Some(true)});
        assert!(!gate.admit());assert!(f.owner.finish(1).unwrap().is_none());f.join();
        let mut f=Fixture::new();let gate=f.review(k);f.decision(k);f.cancel(2,k);
        assert_eq!(f.owner.wait_cancel().unwrap().disposition,CancelDisposition::AcceptedBeforeCommit);
        assert!(!gate.admit());assert_eq!(f.owner.finish(1).unwrap().unwrap().id,2);f.eof();f.join();
    }
    #[test]
    fn late_cancel_receipt_and_eof_cannot_retract_admitted_gate(){
        let mut f=Fixture::new();let k=identity(1,1,1);let gate=f.review(k);f.decision(k);assert!(gate.admit());
        f.cancel(2,k);assert_eq!(f.owner.wait_cancel().unwrap().disposition,CancelDisposition::TooLate);
        assert_eq!(f.eof(),Closed{cause:CloseCause::Eof,cancellation_won:Some(false)});
        f.owner.finish(1).unwrap();f.join();
        let mut f=Fixture::new();let gate=f.review(k);f.decision(k);assert!(gate.admit());assert!(f.owner.finish(1).unwrap().is_none());
        f.cancel(2,k);assert!(matches!(f.owner.next().unwrap(),OwnerEvent::LateCancel(r) if r.id==2&&r.disposition==CancelDisposition::TooLate));
        let successor=identity(3,2,2);let next=f.review(successor);f.cancel(4,k);
        assert_eq!(f.owner.wait_cancel().unwrap().disposition,CancelDisposition::NotAvailable);
        f.decision(successor);assert!(next.admit());assert_eq!(f.owner.finish(3).unwrap().unwrap().disposition,CancelDisposition::NotAvailable);f.eof();f.join();
    }
    #[test]
    fn cross_scope_cancel_and_protocol_faults_never_reassign_a_review(){
        let mut f=Fixture::new();let k=identity(1,1,1);let gate=f.review(k);
        let mut wrong=k;wrong.owner=uid(9);f.cancel(2,wrong);
        assert_eq!(f.owner.wait_cancel().unwrap().disposition,CancelDisposition::NotAvailable);
        f.decision(k);assert!(gate.admit());f.owner.finish(1).unwrap();
        f.request(3);let mut reused=identity(3,2,2);reused.review=k.review;
        let unused=Arc::new(Gate::default());assert_eq!(f.owner.register(reused,unused.clone()),Err(Fault::Protocol));
        let good=identity(3,2,2);f.owner.register(good,unused.clone()).unwrap();
        // A concurrent normal app is not queued; it faults this connection
        // and revokes only the currently registered pending gate.
        f.frame(raw(1,4,RULES_COMMIT_METHOD,&[]));
        assert_eq!(f.owner.wait_closed().unwrap(),Closed{cause:CloseCause::Fault(Fault::Protocol),cancellation_won:Some(true)});
        assert!(!unused.admit());f.join();
        // Cancel accepted before reverse, then an unsolicited late positive
        // response is a fault, not authority to reenter the spent review.
        let f=Fixture::new();let gate=f.review(k);f.cancel(2,k);
        assert_eq!(f.owner.reverse(k).unwrap(),ReverseEvent::Cancelled);
        f.frame(raw(4,1,RULES_DECISION,&[8,1]));assert_eq!(f.owner.wait_closed().unwrap().cause,CloseCause::Fault(Fault::Protocol));
        assert!(!gate.admit());f.join();
    }
    #[test]
    fn every_cancel_key_field_must_match_the_registered_review(){
        let k=identity(1,1,1);
        for field in 0..7{
            let mut wrong=k;
            match field{
                0=>wrong.owner=uid(2),1=>wrong.application=2,2=>wrong.reverse=2,
                3=>wrong.review=uid(9),4=>wrong.request_sha=Digest([b'c';64]),
                5=>wrong.review_sha=Digest([b'd';64]),6=>wrong.edit_view=uid(8),_=>unreachable!(),
            }
            let mut f=Fixture::new();let gate=f.review(k);f.cancel(2,wrong);
            let receipt=f.owner.wait_cancel().unwrap();assert_eq!(receipt.key,wrong);
            assert_eq!(receipt.disposition,CancelDisposition::NotAvailable);
            f.decision(k);assert!(gate.admit());assert_eq!(f.owner.finish(1).unwrap(),Some(receipt));f.eof();f.join();
        }
    }
    #[test]
    fn duplicate_cancel_id_or_reverse_frame_faults_only_the_current_pending_gate(){
        let k=identity(1,1,1);
        let f=Fixture::new();let gate=f.review(k);f.cancel(2,k);assert_eq!(f.owner.reverse(k).unwrap(),ReverseEvent::Cancelled);
        f.cancel(2,k);assert_eq!(f.owner.wait_closed().unwrap().cause,CloseCause::Fault(Fault::Protocol));
        assert!(!gate.admit());f.join();
        let f=Fixture::new();let gate=f.review(k);f.decision(k);
        f.frame(raw(4,1,RULES_DECISION,&[8,1]));assert_eq!(f.owner.wait_closed().unwrap().cause,CloseCause::Fault(Fault::Protocol));
        assert!(!gate.admit());f.join();
    }
    #[test]
    fn reader_truncated_eof_revokes_active_pending_but_not_future_registration(){
        let f=Fixture::new();let k=identity(1,1,1);let gate=f.review(k);
        let mut incomplete=raw(1,2,CANCEL_METHOD,&cancel_body(k));incomplete.pop();f.frame(incomplete);
        let mut f=f;assert_eq!(f.eof(),Closed{cause:CloseCause::Fault(Fault::Malformed),cancellation_won:Some(true)});
        assert!(!gate.admit());f.join();
        let mut f=Fixture::new();f.request(1);let c=f.eof();assert_eq!(c.cancellation_won,None);
        // No registered gate could be revoked. Registration fails; the owner
        // must drop that held review rather than approving it after EOF.
        assert_eq!(f.owner.register(k,Arc::new(Gate::default())),Err(Fault::Protocol));f.join();
    }
    #[cfg(unix)]
    #[test]
    fn actual_os_stream_eof_after_reverse_revokes_pending_gate(){
        use std::{io::Write,net::Shutdown,os::unix::net::UnixStream};
        let (mut peer,input)=UnixStream::pair().unwrap();let(reader,owner)=mailbox(uid(1));
        let worker=thread::spawn(move||reader.run(input));
        let k=identity(1,1,1);let request=raw(1,1,RULES_COMMIT_METHOD,&[5]);
        // Exercise fragmented length/header and payload over a real OS
        // stream; this is not a litshopd launch or a Rules mutation.
        peer.write_all(&request[..2]).unwrap();peer.write_all(&request[2..]).unwrap();
        assert!(matches!(owner.next().unwrap(),OwnerEvent::Application(e) if e.body==[5]));
        let gate=Arc::new(Gate::default());owner.register(k,gate.clone()).unwrap();
        peer.write_all(&raw(4,1,RULES_DECISION,&[8,1])).unwrap();
        assert!(matches!(owner.reverse(k).unwrap(),ReverseEvent::Response(_)));
        peer.shutdown(Shutdown::Write).unwrap();
        assert_eq!(owner.wait_closed().unwrap(),Closed{cause:CloseCause::Eof,cancellation_won:Some(true)});
        assert!(!gate.admit());owner.finish(1).unwrap();assert_eq!(worker.join().unwrap().unwrap().cause,CloseCause::Eof);
    }
    #[test]
    fn actual_receiver_races_atomic_admission_with_cancel_never_both(){
        for _ in 0..16{
            let mut f=Fixture::new();let k=identity(1,1,1);let gate=f.review(k);f.decision(k);
            let b=Arc::new(Barrier::new(2));let other=b.clone();let g=gate.clone();
            let commit=thread::spawn(move||{other.wait();g.admit()});
            b.wait();f.cancel(2,k);
            let r=f.owner.wait_cancel().unwrap();let admitted=commit.join().unwrap();
            assert_eq!(admitted,r.disposition==CancelDisposition::TooLate);
            assert!(matches!(r.disposition,CancelDisposition::TooLate|CancelDisposition::AcceptedBeforeCommit));
            assert_eq!(f.owner.finish(1).unwrap(),Some(r));f.eof();f.join();
        }
    }
}
