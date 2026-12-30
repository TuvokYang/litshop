//! Bounded native picker lease retirement, independent of action worker.
use crate::{CuaBackend,SurfaceIdentity};
use anyhow::{anyhow,ensure,Result};
use std::{sync::{Arc,mpsc,atomic::{AtomicUsize,AtomicBool,Ordering}},thread};

const MAX_NATIVE_LEASES:usize=128;

#[derive(Clone)]
pub(crate) struct Releaser {
    sender:mpsc::SyncSender<SurfaceIdentity>,
    reserved:Arc<AtomicUsize>,
    faulted:Arc<AtomicBool>,
}
impl Releaser {
    pub(crate) fn new(backend:Arc<dyn CuaBackend>)->Result<Self>{
        let (sender,receiver)=mpsc::sync_channel(MAX_NATIVE_LEASES);
        let reserved=Arc::new(AtomicUsize::new(0));let counter=reserved.clone();
        let faulted=Arc::new(AtomicBool::new(false));let fault=faulted.clone();
        thread::Builder::new().name("litshop-cua-release".into()).spawn(move||{
            while let Ok(identity)=receiver.recv(){
                // Native resource shutdown is not allowed to stall the owner
                // caller. A blocking hook holds a slot, so total backlog stays
                // bounded and subsequent picker requests fail closed.
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(||backend.release_surface(&identity))).is_err(){
                    fault.store(true,Ordering::Release);
                }
                counter.fetch_sub(1,Ordering::AcqRel);
            }
        }).map_err(|_|anyhow!("CUA cleanup worker unavailable"))?;
        Ok(Self{sender,reserved,faulted})
    }
    pub(crate) fn available(&self)->bool{!self.faulted.load(Ordering::Acquire)}
    pub(crate) fn reserve(&self,count:usize)->Result<Reservation>{
        ensure!(!self.faulted.load(Ordering::Acquire),"CUA native cleanup unavailable");
        self.reserved.fetch_update(Ordering::AcqRel,Ordering::Acquire,|old|old.checked_add(count).filter(|n|*n<=MAX_NATIVE_LEASES))
            .map_err(|_|anyhow!("CUA native cleanup or picker capacity busy"))?;
        Ok(Reservation{releaser:self.clone(),remaining:count})
    }
}
pub(crate) struct Reservation {
    releaser:Releaser,
    remaining:usize,
}
impl Reservation {
    pub(crate) fn lease(&mut self,identity:SurfaceIdentity)->NativeLease{
        assert!(self.remaining>0,"CUA lease reservation invariant");
        self.remaining-=1;
        NativeLease{identity,releaser:self.releaser.clone(),released:AtomicBool::new(false)}
    }
}
impl Drop for Reservation {
    fn drop(&mut self){
        self.releaser.reserved.fetch_sub(self.remaining,Ordering::AcqRel);
    }
}
pub(crate) struct NativeLease {
    identity:SurfaceIdentity,
    releaser:Releaser,
    released:AtomicBool,
}
impl NativeLease {
    pub(crate) fn identity(&self)->&SurfaceIdentity{&self.identity}
    pub(crate) fn release(&self){
        if self.released.swap(true,Ordering::AcqRel){return;}
        // Every message retains its reservation until the callback returns.
        // <=MAX_NATIVE_LEASES reserved slots includes queued and in-flight;
        // try_send must therefore have space. Never block in Drop.
        if self.releaser.sender.try_send(self.identity.clone()).is_err(){
            self.releaser.faulted.store(true,Ordering::Release);
            self.releaser.reserved.fetch_sub(1,Ordering::AcqRel);
            // A failed queue is uncertain cleanup. No new picker approvals.
        }
    }
}
impl Drop for NativeLease {
    fn drop(&mut self){self.release();}
}
