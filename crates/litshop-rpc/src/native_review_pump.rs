//! Native Rules-only selectable stdin pump. Exactly one blocking stdin
//! reader, one serial owner/sole domain writer, and one stdout writer.
//! The reader owns only bounded frame identities and actual cancel-only
//! review handles; it cannot call owner actions or write any response.
use crate::{frame::Direction,application_request::Method,application_response::Result as Reply,
    host_request::Method as HostMethod,server::{ServerTransport,WireResult,reply},native_rules_wire,*};
use anyhow::{bail,ensure,Context,Result};
use litshop_research::owner_rule_policy::OwnerRuleEditCancellation;
use std::{io::{self,Write},sync::{Arc,Condvar,Mutex,MutexGuard},thread::{self,JoinHandle},time::Instant};

type CancelReply=(u64,NativeReviewCancelResult);
struct Registered{key:NativeReviewCancellationKey,token:OwnerRuleEditCancellation}
struct Pending{
    id:u64,reverse:Option<u64>,answer:Option<HostResponse>,registered:Option<Registered>,
    cancel_used:bool,cancel_reply:Option<CancelReply>,cancel_wakeup:bool,
}
struct Tombstone{key:NativeReviewCancellationKey}
#[derive(Default)]
struct Inbox{
    pending:Option<Pending>,queued:Option<ApplicationRequest>,tombstone:Option<Tombstone>,
    idle_cancel_used:bool,idle_cancel:Option<CancelReply>,last_id:u64,
    cancel_enabled:bool,closed:Option<bool>, // Some(false)=EOF, Some(true)=failed protocol/output
}
impl Inbox{
    fn stop(&mut self,fault:bool){
        self.closed=Some(self.closed.unwrap_or(false)||fault);
        if let Some(p)=self.pending.as_ref(){if let Some(r)=p.registered.as_ref(){r.token.cancel();}}
        self.queued=None; // no unopened successor can act after connection closes
    }
    fn ingest(&mut self,frame:Frame)->Result<()>{
        ensure!(self.closed.is_none(),"Native Rules connection closed");
        match frame.direction{
            Some(Direction::ApplicationRequest(req))=>{
                ensure!(req.request_id>self.last_id,"Native Rules request ID must increase");
                self.last_id=req.request_id;
                if let Some(Method::CancelNativeReview(cancel))=req.method.as_ref(){
                    ensure!(self.cancel_enabled,"Native review cancellation not negotiated");
                    let key=cancel.key.as_ref().filter(|k|native_rules_wire::valid_key(k)).context("Invalid native cancellation identity")?;
                    let disp=if let Some(p)=self.pending.as_mut(){
                        ensure!(!p.cancel_used&&p.cancel_reply.is_none(),"Duplicate native review cancellation");
                        p.cancel_used=true;
                        let disp=match p.registered.as_ref().filter(|r|&r.key==key){
                            Some(r) if r.token.cancel()=>{p.cancel_wakeup=true;NativeReviewCancelDisposition::AcceptedBeforeCommit},
                            Some(_)=>NativeReviewCancelDisposition::TooLate,
                            None=>NativeReviewCancelDisposition::NotAvailable,
                        };
                        p.cancel_reply=Some((req.request_id,NativeReviewCancelResult{key:Some(key.clone()),disposition:disp as i32}));
                        return Ok(())
                    }else{
                        ensure!(!self.idle_cancel_used&&self.idle_cancel.is_none(),"Duplicate late native review cancellation");
                        self.idle_cancel_used=true;
                        if self.tombstone.as_ref().is_some_and(|t|&t.key==key){NativeReviewCancelDisposition::TooLate}
                        else{NativeReviewCancelDisposition::NotAvailable}
                    };
                    self.idle_cancel=Some((req.request_id,NativeReviewCancelResult{key:Some(key.clone()),disposition:disp as i32}));
                }else{
                    ensure!(self.pending.is_none()&&self.queued.is_none()&&self.idle_cancel.is_none(),"Concurrent application request not permitted");
                    self.tombstone=None;self.idle_cancel_used=false;
                    self.pending=Some(Pending{id:req.request_id,reverse:None,answer:None,registered:None,
                        cancel_used:false,cancel_reply:None,cancel_wakeup:false});
                    self.queued=Some(req);
                }
            }
            Some(Direction::HostResponse(answer))=>{
                let p=self.pending.as_mut().context("Unsolicited native reverse response")?;
                ensure!(p.reverse==Some(answer.request_id)&&p.answer.is_none(),"Unexpected or duplicate reverse response");
                p.answer=Some(answer);
            }
            _=>bail!("Unexpected native owner frame direction"),
        }
        Ok(())
    }
}
#[derive(Default)]
struct Shared{state:Mutex<Inbox>,wake:Condvar}
impl Shared{
    fn close(&self,fault:bool){
        let mut s=self.state.lock().unwrap_or_else(|e|e.into_inner());s.stop(fault);self.wake.notify_all();
    }
    fn lock(&self)->Result<MutexGuard<'_,Inbox>>{
        match self.state.lock(){Ok(s)=>Ok(s),Err(e)=>{let mut s=e.into_inner();s.stop(true);self.wake.notify_all();bail!("Native Rules ingress poisoned")}}
    }
    fn wait<'a>(&self,s:MutexGuard<'a,Inbox>,deadline:Option<Instant>)->Result<MutexGuard<'a,Inbox>>{
        if let Some(deadline)=deadline{
            match self.wake.wait_timeout(s,deadline.saturating_duration_since(Instant::now())){
                Ok((s,_))=>Ok(s),Err(e)=>{let(mut s,_)=e.into_inner();s.stop(true);self.wake.notify_all();bail!("Native Rules ingress poisoned")}
            }
        }else{
            match self.wake.wait(s){Ok(s)=>Ok(s),Err(e)=>{let mut s=e.into_inner();s.stop(true);self.wake.notify_all();bail!("Native Rules ingress poisoned")}}
        }
    }
    fn read_stdin(&self){
        let mut input=io::stdin().lock();
        loop{
            // A blocking read never holds an ingress lock. Existing bounded
            // raw-frame validation happens before decoded key comparison.
            match read_frame(&mut input){
                Ok(Some(frame))=>{
                    let Ok(mut s)=self.lock() else{return};
                    if s.ingest(frame).is_err(){s.stop(true);self.wake.notify_all();return}
                    self.wake.notify_all();
                }
                Ok(None)=>{self.close(false);return}
                Err(_)=>{self.close(true);return}
            }
        }
    }
}
pub(crate) struct PumpedTransport<W>{output:W,shared:Arc<Shared>,reader:Option<JoinHandle<()>>}
impl<W:Write> PumpedTransport<W>{
    /// Called only by dedicated native litshopd startup, before *any* stdin
    /// lock is acquired by the owner thread. The reader constructs its own.
    pub(crate) fn stdin(output:W)->Result<Self>{
        let shared=Arc::new(Shared::default());let worker=shared.clone();
        let reader=thread::Builder::new().name("native-rules-input".into()).spawn(move||{
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(||worker.read_stdin())).is_err(){worker.close(true);}
        })?;
        Ok(Self{output,shared,reader:Some(reader)})
    }
    fn write(&mut self,frame:&Frame)->Result<()>{
        if let Err(e)=write_frame(&mut self.output,frame){self.shared.close(true);return Err(e)}
        Ok(())
    }
    fn cancel_output(&mut self,(id,result):CancelReply)->Result<()>{
        self.write(&reply(id,Ok(Reply::NativeReviewCancelResult(result))))
    }
    fn receive_reverse(&mut self,id:u64,method:HostMethod,registered:Option<Registered>,deadline:Option<Instant>)->Result<Option<HostResponse>>{
        let rules=registered.is_some();
        if deadline.is_some_and(|at|Instant::now()>=at){if let Some(r)=registered.as_ref(){r.token.cancel();}return Ok(None)}
        {
            let mut s=self.shared.lock()?;
            if let Some(fault)=s.closed{
                if let Some(r)=registered.as_ref(){r.token.cancel();}
                if fault||!rules{bail!("Host disconnected during reverse request")}
                return Ok(None)
            }
            let enabled=s.cancel_enabled;
            let p=s.pending.as_mut().context("No current native application request")?;
            ensure!(p.reverse.is_none()&&p.answer.is_none()&&p.registered.is_none(),"Reverse review already outstanding");
            if let Some(r)=registered.as_ref(){
                ensure!(enabled&&r.key.application_request_id==p.id&&r.key.reverse_request_id==id
                    &&native_rules_wire::valid_key(&r.key),"Wrong native cancellation registration");
            }
            // Register the actual domain token before any challenge bytes
            // can be sent, including during a blocked output write.
            p.reverse=Some(id);p.registered=registered;
        }
        self.write(&Frame{direction:Some(Direction::HostRequest(HostRequest{request_id:id,method:Some(method)}))})?;
        let mut s=self.shared.lock()?;
        loop{
            let closed=s.closed;
            let p=s.pending.as_mut().context("Native application review disappeared")?;
            ensure!(p.reverse==Some(id),"Native reverse request changed");
            let expired=deadline.is_some_and(|at|Instant::now()>=at);
            if closed==Some(true){bail!("Native owner transport failed during review")}
            if rules&&(closed==Some(false)||expired||p.cancel_wakeup){
                if let Some(r)=p.registered.as_ref(){r.token.cancel();}
                p.reverse=None;p.answer=None;return Ok(None)
            }
            if closed.is_some(){bail!("Host disconnected during reverse request")}
            if let Some(answer)=p.answer.take(){p.reverse=None;return Ok(Some(answer))}
            s=self.shared.wait(s,deadline)?;
        }
    }
}
impl<W> Drop for PumpedTransport<W>{
    fn drop(&mut self){
        self.shared.close(true);
        // The actual daemon may exit after owner cleanup even if the peer
        // refused to end stdin on output failure. Never block owner reap on
        // joining a blocked stdin reader. No provider/domain state lives
        // on this thread; the process exit retires the single input reader.
        if self.reader.as_ref().is_some_and(JoinHandle::is_finished){
            if let Some(reader)=self.reader.take(){let _=reader.join();}
        }
    }
}
impl<W:Write> ServerTransport for PumpedTransport<W>{
    fn rules_transport(&self)->bool{true}
    fn admit_rules_cancellation(&mut self)->Result<()>{
        let mut s=self.shared.lock()?;ensure!(s.closed.is_none()&&!s.cancel_enabled,"Native cancellation admission unavailable");
        s.cancel_enabled=true;Ok(())
    }
    fn abort(&mut self){self.shared.close(true);}
    fn next_application(&mut self)->Result<Option<ApplicationRequest>>{
        loop{
            let late={
                let mut s=self.shared.lock()?;
                loop{
                    if s.closed==Some(true){bail!("Native owner ingress failed")}
                    if let Some(late)=s.idle_cancel.take(){break late}
                    if s.closed.is_some(){return Ok(None)}
                    if let Some(req)=s.queued.take(){return Ok(Some(req))}
                    s=self.shared.wait(s,None)?;
                }
            };
            // Single owner writer drains any allowed late control receipt.
            self.cancel_output(late)?;
        }
    }
    fn reverse(&mut self,id:u64,method:HostMethod,disconnected:&'static str,_mismatched:&'static str)->Result<HostResponse>{
        self.receive_reverse(id,method,None,None)?.context(disconnected)
    }
    fn reverse_rules(&mut self,id:u64,method:HostMethod,key:NativeReviewCancellationKey,token:OwnerRuleEditCancellation,deadline:Instant)->Result<Option<HostResponse>>{
        self.receive_reverse(id,method,Some(Registered{key,token}),Some(deadline))
    }
    fn application_reply(&mut self,id:u64,result:WireResult<Reply>)->Result<()>{
        {
            let mut s=self.shared.lock()?;
            if s.closed==Some(true){bail!("Native owner transport failed")}
            let p=s.pending.take().context("No current native application response")?;
            ensure!(p.id==id&&s.queued.is_none()&&p.reverse.is_none()&&p.answer.is_none()&&s.idle_cancel.is_none(),"Native owner reply identity changed");
            s.tombstone=p.registered.map(|r|Tombstone{key:r.key});
            s.idle_cancel_used=p.cancel_used;s.idle_cancel=p.cancel_reply;
            // Reserve the next ingress slot before the peer can observe
            // the last awaited reply. If a cancel is queued, normal input
            // stays blocked until the owner detaches that final receipt.
        }
        self.write(&reply(id,result))?;
        let late={let mut s=self.shared.lock()?;if s.closed==Some(true){bail!("Native owner transport failed")};s.idle_cancel.take()};
        if let Some(late)=late{self.cancel_output(late)?}
        Ok(())
    }
}
