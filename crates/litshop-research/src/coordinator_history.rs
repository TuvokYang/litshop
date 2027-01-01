//! Owner selected Coordinator conversation history, using the existing
//! immutable ACP visible transcript (not wire prompts, tool bodies, or
//! reconstructed answers). Epochs come solely from the verified scheduler
//! activation journal, including historical closed/recovered actors.
use crate::{research_progress_service::ArchiveAvailability,study_scheduler::{CoordinatorActor,CoordinatorProgress}};
use anyhow::{ensure,Result,Context};
use litshop_plugins::{
    turn_transcript::{FrozenTranscriptTurn,TurnTranscriptStore},
    turn_telemetry::{TurnTelemetryStore,TurnStatistics,TurnOutcome},
};
use serde::{Serialize,Deserialize};
use std::collections::BTreeMap;

pub(crate) const MAX_CHUNK:usize=8192;
pub const MAX_HISTORY_PAGE:usize=8;

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum HistoryOrigin{Human,Assistant}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryCursor{pub turn_index:usize,pub origin:HistoryOrigin,pub byte_offset:usize}
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct HistoryTelemetry{
    pub receipt_id:String,
    /// Model name only if every recorded actual model-call receipt reports
    /// the same model. Configured selection and absent reports are not usage.
    pub reported_model:Option<String>,
    pub statistics:TurnStatistics,
}
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct HistoryChunk{
    pub turn_index:usize,
    pub session_epoch:String,pub turn:u64,pub project_generation:u64,pub profile_name:String,
    pub started_ms:u64,pub ended_ms:Option<u64>,pub outcome:Option<TurnOutcome>,
    pub origin:HistoryOrigin,pub byte_offset:usize,pub message_complete:bool,
    pub text:String,
    /// The source archive recorded truncated output. This is separate from
    /// paging chunks of a complete archived message.
    pub source_truncated:bool,
    pub telemetry:Option<HistoryTelemetry>,
}
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct CoordinatorHistoryPage{
    pub conversation_id:String,pub main_revision:u64,pub availability:ArchiveAvailability,
    pub total_turns:usize,pub chunks:Vec<HistoryChunk>,pub next:Option<HistoryCursor>,
}

pub(crate) struct CoordinatorHistory{
    actors:BTreeMap<String,CoordinatorActor>,
    ordered:Vec<(String,u64)>,
    store:Option<TurnTranscriptStore>,
    telemetry:Option<TurnTelemetryStore>,
    index:Option<Vec<FrozenTranscriptTurn>>,
    availability:ArchiveAvailability,
}
impl CoordinatorHistory{
    pub(crate) fn new(project:&str,generation:u64,main:&CoordinatorProgress,actors:Vec<CoordinatorActor>,
        archives:Result<(Option<TurnTelemetryStore>,Option<TurnTranscriptStore>)>)->Self{
        let (telemetry,store,mut availability)=match archives{
            Ok((telemetry,Some(store)))=>(telemetry,Some(store),ArchiveAvailability::Available),
            Ok((_,None))=>(None,None,ArchiveAvailability::Missing),
            Err(_)=>(None,None,ArchiveAvailability::Unavailable),
        };
        let mut index=BTreeMap::new();let mut ordered=vec![];
        if actors.len()>1024{availability=ArchiveAvailability::Unavailable;}
        for actor in actors{
            if actor.project_id!=project||actor.conversation_id!=main.conversation_id||actor.project_generation==0||actor.project_generation>generation
                ||index.contains_key(&actor.session_epoch){
                availability=ArchiveAvailability::Unavailable;break;
            }
            ordered.push((actor.session_epoch.clone(),actor.project_generation));
            index.insert(actor.session_epoch.clone(),actor);
        }
        Self{actors:index,ordered,store,telemetry,index:None,availability}
    }

    pub(crate) fn page(&mut self,main:&CoordinatorProgress,cursor:Option<HistoryCursor>,limit:usize)->Result<CoordinatorHistoryPage>{
        ensure!((1..=MAX_HISTORY_PAGE).contains(&limit),"Invalid Coordinator history page");
        let mut page=CoordinatorHistoryPage{conversation_id:main.conversation_id.clone(),main_revision:main.revision,
            availability:self.availability,total_turns:0,chunks:vec![],next:None};
        if self.availability!=ArchiveAvailability::Available{
            ensure!(cursor.is_none(),"Invalid unavailable history cursor");return Ok(page);
        }
        let store=self.store.as_ref().context("Coordinator archive unavailable")?;
        if self.index.is_none(){
            match store.freeze_coordinator_turns(&main.conversation_id,&main.project_id,&self.ordered){
                Ok(index)=>self.index=Some(index),
                Err(_)=>{self.availability=ArchiveAvailability::Unavailable;page.availability=self.availability;ensure!(cursor.is_none(),"Invalid unavailable history cursor");return Ok(page);}
            }
        }
        let index=self.index.as_ref().unwrap();page.total_turns=index.len();
        let mut c=cursor.unwrap_or(HistoryCursor{turn_index:0,origin:HistoryOrigin::Human,byte_offset:0});
        if index.is_empty(){ensure!(c.turn_index==0&&c.origin==HistoryOrigin::Human&&c.byte_offset==0,"Invalid empty history cursor");return Ok(page);}
        ensure!(c.turn_index<index.len(),"Invalid Coordinator history cursor");
        while page.chunks.len()<limit&&c.turn_index<index.len(){
            let frozen=&index[c.turn_index];
            let r=store.read_frozen_coordinator_turn(frozen)?;
            let actor=self.actors.get(&r.start.session_epoch).context("Coordinator actor unavailable")?;
            let terminal=r.terminal.as_ref();
            let text=match c.origin{HistoryOrigin::Human=>r.start.user_text.as_str(),
                HistoryOrigin::Assistant=>terminal.context("Assistant terminal not archived")?.assistant_text.as_str()};
            ensure!(c.byte_offset<=text.len()&&text.is_char_boundary(c.byte_offset)&&(c.byte_offset<text.len()||text.is_empty()),"Invalid history byte cursor");
            let mut end=(c.byte_offset+MAX_CHUNK).min(text.len());
            while !text.is_char_boundary(end){end-=1;}
            let complete=end==text.len();
            // The stored user-facing request is not the provider prompt,
            // system/custom instructions, hidden reasoning or raw tool data.
            let telemetry=if c.origin==HistoryOrigin::Assistant&&c.byte_offset==0{
                terminal.and_then(|t|{
                    let id=t.telemetry_id.as_deref()?;
                    let receipt=self.telemetry.as_ref()?.read_exact(id,&frozen.epoch,frozen.turn).ok()?;
                    if receipt.local_session_id!=main.conversation_id||receipt.profile_id!=actor.agent.profile_id||
                        receipt.profile_revision!=actor.agent.profile_revision||receipt.executable_sha256!=actor.agent.executable_sha256||
                        receipt.outcome!=t.outcome{return None;}
                    let model=receipt.model_calls.first().and_then(|x|x.model.as_ref())
                        .filter(|m|!receipt.model_calls_truncated&&receipt.model_calls.len()==receipt.statistics.observed_model_calls
                            &&receipt.model_calls.iter().all(|c|c.model.as_ref()==Some(*m))).cloned();
                    Some(HistoryTelemetry{receipt_id:id.into(),reported_model:model,statistics:receipt.statistics})
                })
            }else{None};
            page.chunks.push(HistoryChunk{turn_index:c.turn_index,session_epoch:r.start.session_epoch.clone(),turn:r.start.turn,
                project_generation:actor.project_generation,profile_name:actor.agent.profile_name.clone(),started_ms:r.start.started_at_unix_ms,
                ended_ms:terminal.map(|t|t.ended_at_unix_ms),outcome:terminal.map(|t|t.outcome),origin:c.origin,
                byte_offset:c.byte_offset,message_complete:complete,text:text[c.byte_offset..end].to_owned(),
                source_truncated:c.origin==HistoryOrigin::Assistant&&terminal.is_some_and(|t|t.truncated),telemetry});
            if !complete{c.byte_offset=end;}
            else if c.origin==HistoryOrigin::Human&&terminal.is_some(){c.origin=HistoryOrigin::Assistant;c.byte_offset=0;}
            else{c.turn_index+=1;c.origin=HistoryOrigin::Human;c.byte_offset=0;}
        }
        if c.turn_index<index.len(){page.next=Some(c);}
        Ok(page)
    }
}
