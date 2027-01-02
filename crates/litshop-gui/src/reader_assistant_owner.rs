//! Private owned-dialog projection and exact command offer. Not a browser
//! route, and never a source of approval or model configuration.
use anyhow::{ensure,Result};
use litshop_research::reader_assistant_runtime::ReaderRequestId;
use serde::{Deserialize,Serialize};
use uuid::Uuid;

const MAX_WIRE:usize=128*1024;
pub(super) const MAX_QUESTION:usize=16*1024;
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum Offer{None,Send,Stop(ReaderRequestId)}
#[derive(Clone,Copy,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) struct CommandOffer{
    pub send:bool,pub stop:bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope{version:u32,scope:Uuid,revision:String,command:WireCommand}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="kebab-case",deny_unknown_fields)]
enum WireCommand{Send{question:String},Stop}
pub(super) enum Command{Send(String),Stop(ReaderRequestId)}
pub(super) struct Gate{scope:Uuid,revision:u64,offer:Offer,retired:bool}
impl Gate{
    pub fn scope(&self)->Uuid{self.scope}
    pub fn new()->Self{Self{scope:Uuid::new_v4(),revision:1,offer:Offer::None,retired:false}}
    pub fn invalidate(&mut self){
        if let Some(next)=self.revision.checked_add(1){self.revision=next;}else{self.retired=true;}
        self.offer=Offer::None;
    }
    pub fn retire(&mut self){self.retired=true;self.offer=Offer::None;}
    pub fn snapshot(&mut self,offer:Offer)->Result<(Uuid,String,CommandOffer)>{
        ensure!(!self.retired,"Reading dialog owner retired");
        if self.offer!=offer{self.invalidate();self.offer=offer;}
        ensure!(!self.retired,"Reading dialog owner retired");
        Ok((self.scope,self.revision.to_string(),CommandOffer{send:offer==Offer::Send,stop:matches!(offer,Offer::Stop(_))}))
    }
    pub fn consume(&mut self,actual:Offer,raw:&[u8])->Result<Command>{
        ensure!(!self.retired&&raw.len()<=MAX_WIRE,"Reading dialog intent unavailable");
        let e:Envelope=serde_json::from_slice(raw)?;
        ensure!(e.version==1&&e.scope==self.scope&&e.revision==self.revision.to_string()&&actual==self.offer,"Reading dialog offer expired");
        let cmd=match (self.offer,e.command){
            (Offer::Send,WireCommand::Send{question})=>{
                let q=question.trim().to_owned();
                ensure!(!q.is_empty()&&q.len()<=MAX_QUESTION&&!q.contains('\0'),"Invalid reading question");
                Command::Send(q)
            },
            (Offer::Stop(id),WireCommand::Stop)=>Command::Stop(id),
            _=>anyhow::bail!("Reading dialog action unavailable"),
        };
        // One use before any side effect. A failed send requires a fresh
        // explicit click after a new authoritative projection.
        self.invalidate();Ok(cmd)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::{json,to_vec};
    fn wire(scope:Uuid,revision:&str,command:serde_json::Value)->Vec<u8>{
        to_vec(&json!({"version":1,"scope":scope,"revision":revision,"command":command})).unwrap()
    }
    fn request()->ReaderRequestId{ReaderRequestId{session:Uuid::new_v4(),request:Uuid::new_v4(),turn:1}}
    #[test]
    fn exact_send_is_single_use_and_requires_live_current_offer()->Result<()>{
        let mut g=Gate::new();let(s,r,o)=g.snapshot(Offer::Send)?;
        assert!(o.send&&!o.stop);assert_eq!(g.snapshot(Offer::Send)?.1,r);
        let bytes=wire(s,&r,json!({"kind":"send","question":" question "}));
        assert!(g.consume(Offer::None,&bytes).is_err());
        assert!(g.consume(Offer::Send,&wire(Uuid::new_v4(),&r,json!({"kind":"send","question":"x"}))).is_err());
        assert!(matches!(g.consume(Offer::Send,&bytes)?,Command::Send(q) if q=="question"));
        assert!(g.consume(Offer::Send,&bytes).is_err());
        let (_,new,_)=g.snapshot(Offer::Send)?;assert_ne!(new,r);
        g.retire();assert!(g.snapshot(Offer::Send).is_err());assert!(g.consume(Offer::Send,&bytes).is_err());Ok(())
    }
    #[test]
    fn stop_is_tied_to_actual_request_not_next_turn()->Result<()>{
        let mut g=Gate::new();let a=request();let b=request();let(s,r,o)=g.snapshot(Offer::Stop(a))?;
        assert!(o.stop&&!o.send);let bytes=wire(s,&r,json!({"kind":"stop"}));
        assert!(g.consume(Offer::Stop(b),&bytes).is_err());
        assert!(matches!(g.consume(Offer::Stop(a),&bytes)?,Command::Stop(id) if id==a));
        assert!(g.consume(Offer::Stop(a),&bytes).is_err());Ok(())
    }
    #[test]
    fn no_providers_paths_review_or_selection_in_intent()->Result<()>{
        let mut g=Gate::new();let(s,r,_)=g.snapshot(Offer::Send)?;
        for invalid in [json!({"kind":"send","question":"x","source":"/file"}),json!({"kind":"send","question":"x","profile":"a"}),json!({"kind":"approve"}),json!({"kind":"send","question":"   "}),json!({"kind":"send","question":"\0"}),json!({"kind":"send","question":"中".repeat(MAX_QUESTION)})]{
            assert!(g.consume(Offer::Send,&wire(s,&r,invalid)).is_err());
        }
        assert!(matches!(g.consume(Offer::Send,&wire(s,&r,json!({"kind":"send","question":"x"})))?,Command::Send(_)));Ok(())
    }
}
