//! Test-only timings at actual native request boundaries, never in responses.
use std::{cell::RefCell,collections::BTreeMap,sync::{Arc,Mutex},time::Duration};
pub(crate) type Trace=BTreeMap<String,u64>;
pub(crate) type Probe=Arc<Mutex<Vec<Trace>>>;
thread_local!{static ACTIVE:RefCell<Option<Trace>>=const{RefCell::new(None)};}
pub(crate) fn begin(){ACTIVE.with(|v|*v.borrow_mut()=Some(Trace::new()));}
pub(crate) fn record(name:&str,duration:Duration){
    ACTIVE.with(|v|if let Some(trace)=v.borrow_mut().as_mut(){
        *trace.entry(name.into()).or_default()+=duration.as_nanos().min(u64::MAX as u128) as u64;
    });
}
thread_local!{static FETCH_COUNTS:RefCell<Option<(usize,usize)>>=const{RefCell::new(None)};}
pub(crate) fn begin_fetch_counts(){FETCH_COUNTS.with(|v|*v.borrow_mut()=Some((0,0)));}
pub(crate) fn fetch(source:bool){FETCH_COUNTS.with(|v|if let Some(counts)=v.borrow_mut().as_mut(){if source{counts.1+=1;}else{counts.0+=1;}});}
pub(crate) fn end_fetch_counts()->(usize,usize){FETCH_COUNTS.with(|v|v.borrow_mut().take().unwrap_or_default())}
pub(crate) fn set_id(id:u64){ACTIVE.with(|v|if let Some(trace)=v.borrow_mut().as_mut(){trace.insert("rpc_id".into(),id);});}
pub(crate) fn end()->Trace{ACTIVE.with(|v|v.borrow_mut().take().unwrap_or_default())}
