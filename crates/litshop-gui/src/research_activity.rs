//! Bounded local display projection. Never an authority or dispatch path.
use litshop_plugins::acp::{NativeResearchPhase,NativeResearchReceipt};
use serde_json::Value;
const MAX_CARDS:usize=256;
const MAX_TOTAL:usize=1024*1024;
const MAX_VALUE:usize=32*1024;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Origin {Native,Xml}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Phase {Pending,Running,ReviewResult,Returned,Committed,Denied,Withheld,Uncertain}
impl Phase {
    pub fn key(self)->&'static str {match self{
        Self::Pending=>"research.card.pending",Self::Running=>"research.card.running",
        Self::ReviewResult=>"research.card.review-result",Self::Returned=>"research.card.returned",Self::Committed=>"research.references.committed",
        Self::Denied=>"research.card.denied",Self::Withheld=>"research.card.withheld",Self::Uncertain=>"research.card.uncertain",
    }}
}
#[derive(Debug)]
pub struct Card {
    pub anchor:usize,pub origin:Origin,pub id:String,pub name:String,pub phase:Phase,
    pub arguments:Option<Value>,pub result:Option<Value>,pub receipt:Option<NativeResearchReceipt>,pub limited:bool,pub expanded:bool,
}
#[derive(Default)]
pub struct ActivityStore {pub cards:Vec<Card>,bytes:usize}
impl ActivityStore {
    fn retain(&mut self,value:&Value)->Option<Value>{
        let size=serde_json::to_vec(value).ok()?.len();
        if size>MAX_VALUE||self.bytes.saturating_add(size)>MAX_TOTAL{return None;}
        self.bytes+=size;Some(value.clone())
    }
    pub fn native(&mut self,anchor:usize,id:String,name:String,phase:NativeResearchPhase){
        let phase=match phase{NativeResearchPhase::Running=>Phase::Running,NativeResearchPhase::Returned=>Phase::Returned,NativeResearchPhase::Denied=>Phase::Denied,NativeResearchPhase::DeniedOrUncertain=>Phase::Uncertain};
        if let Some(c)=self.cards.iter_mut().find(|c|c.origin==Origin::Native&&c.id==id){
            if c.phase==Phase::Running {c.phase=phase;} return;
        }
        if self.cards.len()<MAX_CARDS {
            self.cards.push(Card{anchor,origin:Origin::Native,id,name,phase,arguments:None,result:None,receipt:None,limited:false,expanded:false});
        }
    }
    pub fn native_lifecycle(&mut self,id:&str,name:&str,args:&Value){
        if litshop_plugins::lifecycle_wire::parse(name,args).is_err(){return;}
        if let Some(index)=self.cards.iter().position(|c|c.origin==Origin::Native&&c.phase==Phase::Returned&&c.id==id&&c.name==name&&c.arguments.is_none()){
            let args=self.retain(args);let c=&mut self.cards[index];c.limited=args.is_none();c.arguments=args;
        }
    }
    pub fn native_receipt(&mut self,id:&str,receipt:NativeResearchReceipt){
        if let Some(c)=self.cards.iter_mut().find(|c|c.origin==Origin::Native&&c.id==id&&c.phase==Phase::Returned){
            if c.receipt.is_none(){c.receipt=Some(receipt);}
        }
    }
    pub fn xml(&mut self,anchor:usize,id:String,name:String,args:&Value)->Option<usize>{
        if self.cards.len()>=MAX_CARDS{return None;}
        let arguments=self.retain(args);let limited=arguments.is_none();
        // If the exact args don't fit, keep the original message visible.
        if limited {return None;}
        let index=self.cards.len();
        self.cards.push(Card{anchor,origin:Origin::Xml,id,name,phase:Phase::Pending,arguments,result:None,receipt:None,limited,expanded:false});
        Some(index)
    }
    pub fn change(&mut self,index:Option<usize>,phase:Phase){if let Some(c)=index.and_then(|i|self.cards.get_mut(i)){if c.phase!=Phase::Committed{c.phase=phase;}}}
    pub fn result(&mut self,index:Option<usize>,value:&Value){
        if let Some(i)=index.filter(|i|*i<self.cards.len()){
            let result=self.retain(value);let c=&mut self.cards[i];c.limited|=result.is_none();c.result=result;c.phase=Phase::ReviewResult;
        }
    }
    pub fn committed_reference(&mut self,anchor:usize,origin:Origin,name:&str,value:&Value){
        // Tiny typed terminal receipts have a separate bounded reserve so a
        // previously exhausted untrusted tool-output budget cannot conceal a
        // confirmed owner mutation.
        let retained=serde_json::to_vec(value).ok().filter(|v|v.len()<=1024).map(|_|value.clone());
        let limited=retained.is_none();
        // The durable owner notice does not carry a validated ACP call ID.
        // It must never relabel an earlier same-name activity card. Keep a
        // distinct, exact committed receipt even if transport closes before
        // its matching Running/Returned event reaches the transcript.
        if self.cards.iter().any(|c|c.phase==Phase::Committed&&c.name==name&&c.origin==origin&&c.result.as_ref()==retained.as_ref()){return;}
        if self.cards.len()<MAX_CARDS+16{self.cards.push(Card{anchor,origin,id:"terminal-reference".into(),name:name.into(),phase:Phase::Committed,arguments:None,result:retained,receipt:None,limited,expanded:true});}
    }
    pub fn finish_native(&mut self){for card in &mut self.cards{if card.origin==Origin::Native&&card.phase==Phase::Running{card.phase=Phase::Uncertain;}}}
    pub fn hides(&self,index:usize)->bool{self.cards.iter().any(|c|c.origin==Origin::Xml&&c.anchor==index&&c.id!="terminal-reference")}
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test] fn terminal_reference_does_not_relabel_previous_same_tool(){
        let mut s=ActivityStore::default();
        s.native(0,"old".into(),"replace_study_reference".into(),NativeResearchPhase::Running);
        s.finish_native();
        let receipt=json!({"reference_id":"fixture","generation":3,"committed":true,"terminal":true,"requires_fresh_scope":true});
        s.committed_reference(1,Origin::Native,"replace_study_reference",&receipt);
        s.committed_reference(1,Origin::Native,"replace_study_reference",&receipt);
        assert_eq!(s.cards.len(),2);
        assert_eq!(s.cards[0].phase,Phase::Uncertain);
        assert_eq!(s.cards[1].phase,Phase::Committed);
        let mut xml=ActivityStore::default();xml.committed_reference(2,Origin::Xml,"replace_study_reference",&receipt);
        assert!(!xml.hides(2));
    }
    #[test] fn native_is_status_only_and_missing_finish_is_uncertain(){
        let mut s=ActivityStore::default();s.native(0,"id".into(),"search_library".into(),NativeResearchPhase::Running);
        s.finish_native();assert_eq!(s.cards[0].phase,Phase::Uncertain);assert!(s.cards[0].arguments.is_none()&&s.cards[0].result.is_none());
        assert!(!s.hides(0));
    }
    #[test] fn xml_exact_values_and_budget(){
        let mut s=ActivityStore::default();let args=json!({"query":"a\u{202e}b","n":3});
        let i=s.xml(2,"a".into(),"search_library".into(),&args);assert!(s.hides(2));assert_eq!(s.cards[0].arguments.as_ref(),Some(&args));
        s.result(i,&json!({"content":"x".repeat(MAX_VALUE)}));assert!(s.cards[0].limited);assert!(s.cards[0].result.is_none());assert_eq!(s.cards[0].phase,Phase::ReviewResult);
        assert!(s.xml(3,"b".into(),"search_library".into(),&json!("x".repeat(MAX_VALUE))).is_none());assert!(!s.hides(3));
    }
    #[test] fn withheld_xml_result_remains_distinct_from_denied_call(){
        let mut s=ActivityStore::default();
        let index=s.xml(0,"xml".into(),"add_note".into(),&json!({"text":"owned review"}));
        s.result(index,&json!({"committed":true}));
        s.change(index,Phase::Withheld);
        assert_eq!(s.cards[0].phase,Phase::Withheld);
        assert_eq!(s.cards[0].result,Some(json!({"committed":true})));
        assert_ne!(Phase::Withheld.key(),Phase::Denied.key());
    }
    #[test] fn native_receipts_are_bound_to_returned_native_card(){
        let mut s=ActivityStore::default();
        let receipt=NativeResearchReceipt{result_bytes:123,returned_entries:Some(2),count_kind:Some(litshop_plugins::acp::NativeResearchCountKind::Entries),text_bytes:None,more_text:None,tool_reported_error:false,committed:None,artifact:None};
        s.native(0,"id".into(),"search_library".into(),NativeResearchPhase::Running);
        s.native_receipt("id",receipt.clone());assert!(s.cards[0].receipt.is_none());
        s.native(0,"id".into(),"search_library".into(),NativeResearchPhase::Returned);
        s.native_receipt("unknown",receipt.clone());assert!(s.cards[0].receipt.is_none());
        s.native_receipt("id",receipt.clone());assert_eq!(s.cards[0].receipt,Some(receipt));
        assert!(s.cards[0].arguments.is_none()&&s.cards[0].result.is_none());
    }
    #[test] fn lifecycle_body_bound_to_exact_returned_native_call_only(){
        let mut s=ActivityStore::default();
        let a=json!({"outcome":"completed","report":"Finished","checklist":[],"dependencies":[]});
        s.native(0,"x".into(),"complete".into(),NativeResearchPhase::Running);
        s.native_lifecycle("x","complete",&a);assert!(s.cards[0].arguments.is_none());
        s.native(0,"x".into(),"complete".into(),NativeResearchPhase::Returned);
        s.native_lifecycle("y","complete",&a);s.native_lifecycle("x","phase_report",&a);
        assert!(s.cards[0].arguments.is_none());
        s.native_lifecycle("x","complete",&a);assert_eq!(s.cards[0].arguments.as_ref(),Some(&a));
        s.native_lifecycle("x","complete",&json!({"outcome":"completed","report":"Overwritten","checklist":[],"dependencies":[]}));
        assert_eq!(s.cards[0].arguments.as_ref(),Some(&a));
    }
    #[test] fn native_cap_is_fixed(){let mut s=ActivityStore::default();for i in 0..300{s.native(0,i.to_string(),"get_item".into(),NativeResearchPhase::Running);}assert_eq!(s.cards.len(),256);}
}
