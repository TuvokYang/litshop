//! Bounded, keyset-paged task transcript projection. The list keeps exact
//! immutable turn identities and short display text; full records remain in
//! the durable archive and are opened only via the existing receipt dialog.
use anyhow::{ensure,Result};
use gpui::{ListAlignment,ListOffset,ListState,px};
use litshop_plugins::turn_transcript::{TaskArchiveStamp,TranscriptRecord,TranscriptSummary,TurnTranscriptStore};
use litshop_research::{study_runner::LiveTaskTurn,study_scheduler::TaskStatus};
use std::{path::PathBuf,sync::mpsc,time::{Duration,Instant}};

const PAGE:usize=32;
const PREVIEW_BYTES:usize=8*1024;
const POLL:Duration=Duration::from_secs(3);

#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct ArchiveScope{
    pub root:PathBuf,pub project:String,pub task:String,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct TailSignature{pub run:Option<String>,pub status:TaskStatus,pub revision:u64,pub started:bool,pub live_turn:Option<LiveTaskTurn>}
#[derive(Clone)]
pub(super) struct ArchiveRow{
    pub summary:TranscriptSummary,pub prompt:String,pub response:String,
    pub preview:bool,pub truncated:bool,
}
fn clip(text:&str)->(String,bool){
    if text.len()<=PREVIEW_BYTES{return (text.into(),false)}
    let mut end=PREVIEW_BYTES;while !text.is_char_boundary(end){end-=1;}
    (text[..end].into(),true)
}
fn same_start(a:&TranscriptSummary,b:&TranscriptSummary)->bool{
    a.local_id==b.local_id&&a.session_epoch==b.session_epoch&&a.turn==b.turn&&a.scope==b.scope&&a.started_at_unix_ms==b.started_at_unix_ms
        &&(a.outcome.is_none()||(a.outcome==b.outcome&&a.telemetry_id==b.telemetry_id))
}
fn row(scope:&ArchiveScope,r:TranscriptRecord,selected:&TranscriptSummary)->Result<ArchiveRow>{
    let summary=r.summary();
    ensure!(same_start(selected,&summary)&&summary.scope.project_id.as_deref()==Some(scope.project.as_str())&&summary.scope.task_id.as_deref()==Some(scope.task.as_str())
        &&summary.scope.task_attempt_id.as_deref()==Some(summary.local_id.as_str()),"Task archive page identity changed");
    let (prompt,p)=clip(&r.start.user_text);
    let (response,q)=clip(r.terminal.as_ref().map_or("",|t|t.assistant_text.as_str()));
    Ok(ArchiveRow{summary,prompt,response,preview:p||q,truncated:r.terminal.as_ref().is_some_and(|t|t.truncated)})
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Direction{Initial,Older,Tail}
struct Request{direction:Direction,cursor:Option<TranscriptSummary>,pending:Vec<TranscriptSummary>,audit:Option<(TranscriptSummary,TaskArchiveStamp)>}
struct Page{direction:Direction,rows:Vec<ArchiveRow>,updates:Vec<ArchiveRow>,more:bool,stamp:TaskArchiveStamp,archive_changed:bool}
fn read_page(scope:ArchiveScope,request:Request)->Result<Page>{
    let Some(store)=TurnTranscriptStore::device_existing()? else{
        ensure!(request.cursor.is_none()&&request.pending.is_empty(),"Task archive disappeared");
        return Ok(Page{direction:request.direction,rows:vec![],updates:vec![],more:false,stamp:TaskArchiveStamp::default(),archive_changed:false})
    };
    let page=store.task_page_checked(&scope.project,&scope.task,PAGE,request.cursor.as_ref(),request.direction==Direction::Tail,
        request.audit.as_ref().map(|(s,stamp)|(s,*stamp)))?;
    if page.archive_changed{return Ok(Page{direction:request.direction,rows:vec![],updates:vec![],more:false,stamp:page.stamp,archive_changed:true})}
    let mut summaries=page.rows;
    if request.direction!=Direction::Tail{summaries.reverse();}
    let rows=summaries.iter().map(|s|row(&scope,store.read(&s.session_epoch,s.turn)?,s)).collect::<Result<Vec<_>>>()?;
    let updates=request.pending.iter().map(|s|row(&scope,store.read(&s.session_epoch,s.turn)?,s)).collect::<Result<Vec<_>>>()?;
    Ok(Page{direction:request.direction,rows,updates,more:page.more,stamp:page.stamp,archive_changed:false})
}
pub(super) struct TaskArchive{
    pub scope:ArchiveScope,
    pub list:ListState,
    pub records:Vec<ArchiveRow>,
    pub older:bool,
    pub error:bool,
    pub initialized:bool,
    pub refresh_required:bool,
    stamp:TaskArchiveStamp,
    rx:Option<(Direction,mpsc::Receiver<Result<Page>>)>,
    failed:Option<Direction>,
    signature:Option<TailSignature>,
    requested:Option<TailSignature>,
    next_poll:Instant,
    tail_more:bool,
    tail_display:Option<String>,
}
impl TaskArchive{
    pub fn new(scope:ArchiveScope)->Self{
        Self{scope,list:ListState::new(2,ListAlignment::Bottom,px(180.)),records:vec![],older:false,error:false,initialized:false,refresh_required:false,stamp:TaskArchiveStamp::default(),
            rx:None,failed:None,signature:None,requested:None,next_poll:Instant::now(),tail_more:false,tail_display:None}
    }
    pub fn loading(&self)->bool{self.rx.is_some()}
    pub fn run(&self)->Option<&str>{self.signature.as_ref().and_then(|s|s.run.as_deref())}
    pub fn started(&self)->bool{self.signature.as_ref().is_some_and(|s|s.started)}
    /// Only a finished receipt for this exact live prompt may hide the
    /// duplicate streaming response. Previous turns from the same attempt
    /// stay archived and must never hide a newer live response.
    pub fn completed_live_turn(&self,turn:&LiveTaskTurn)->bool{
        self.records.iter().rev().any(|r|{
            let s=&r.summary;
            s.local_id==turn.attempt_id&&s.scope.task_attempt_id.as_deref()==Some(turn.attempt_id.as_str())
                &&s.session_epoch==turn.session_epoch&&s.turn==turn.turn&&s.scope==turn.scope&&s.outcome.is_some()
                &&s.scope.project_id.as_deref()==Some(self.scope.project.as_str())&&s.scope.task_id.as_deref()==Some(self.scope.task.as_str())
        })
    }
    fn launch(&mut self,direction:Direction){
        if self.rx.is_some(){return}
        let cursor=match direction{Direction::Initial=>None,Direction::Older=>self.records.first().map(|r|r.summary.clone()),Direction::Tail=>self.records.last().map(|r|r.summary.clone())};
        if direction==Direction::Older&&cursor.is_none(){return}
        let pending=if direction==Direction::Tail{self.records.iter().rev().take(PAGE).filter(|r|r.summary.outcome.is_none()).map(|r|r.summary.clone()).collect()}else{vec![]};
        // Empty live history uses initial pagination semantics rather than
        // mistaking a newly published >PAGE burst for a gap-free append.
        let direction=if direction==Direction::Tail&&cursor.is_none(){Direction::Initial}else{direction};
        let audit=if direction!=Direction::Initial{self.records.last().map(|r|(r.summary.clone(),self.stamp))}else{None};
        let request=Request{direction,cursor,pending,audit};
        let scope=self.scope.clone();let(tx,rx)=mpsc::sync_channel(1);
        self.error=false;self.failed=None;self.list.splice(0..1,1);
        if std::thread::Builder::new().name("study-task-transcript-page".into()).spawn(move||{let _=tx.send(read_page(scope,request));}).is_err(){
            self.error=true;self.failed=Some(direction);
        }else{
            self.rx=Some((direction,rx));if direction!=Direction::Older{self.requested=self.signature.clone();}
        }
    }
    pub fn load_older(&mut self){
        if self.older&&!self.loading()&&!self.refresh_required&&!self.error{self.launch(Direction::Older);}
    }
    pub fn retry(&mut self){if let Some(d)=self.failed{self.launch(d);}}
    pub fn refresh(&mut self){*self=Self::new(self.scope.clone());}
    fn changed_tail(&mut self,value:Option<String>)->bool{
        if self.tail_display==value{return false}
        self.tail_display=value;
        let i=self.records.len()+1;self.list.splice(i..i+1,1);true
    }
    pub fn poll(&mut self,signature:TailSignature,tail_display:Option<String>)->bool{
        let mut changed=self.changed_tail(tail_display);
        // A new turn can have exactly the same empty or repeated text. Its
        // identity still invalidates the virtual tail and requests a page.
        if self.signature.as_ref()!=Some(&signature){
            let i=self.records.len()+1;self.list.splice(i..i+1,1);changed=true;
        }
        let active=signature.status.is_active();self.signature=Some(signature);
        if let Some((direction,rx))=&self.rx{
            let direction=*direction;
            match rx.try_recv(){
                Ok(result)=>{
                    self.rx=None;changed=true;
                    if let Ok(page)=result{
                        if self.apply(page).is_err(){self.error=true;self.failed=Some(direction);}
                    }else{self.error=true;self.failed=Some(direction);}
                    if self.error{self.list.splice(0..1,1);}
                }
                Err(mpsc::TryRecvError::Disconnected)=>{self.rx=None;self.error=true;self.failed=Some(direction);self.list.splice(0..1,1);changed=true;}
                Err(mpsc::TryRecvError::Empty)=>return changed,
            }
        }
        if !self.error&&!self.loading()&&!self.refresh_required{
            let now=Instant::now();
            let direction=if !self.initialized{Some(Direction::Initial)}
                else if self.tail_more||self.signature!=self.requested||(active&&now>=self.next_poll){Some(Direction::Tail)}else{None};
            if let Some(d)=direction{self.next_poll=now+POLL;self.launch(d);changed=true;}
        }
        changed
    }
    fn apply(&mut self,page:Page)->Result<()>{
        if page.archive_changed{
            self.refresh_required=true;self.tail_more=false;
            self.list.splice(0..1,1);let i=self.records.len()+1;self.list.splice(i..i+1,1);
            return Ok(())
        }
        let key=|r:&ArchiveRow|(r.summary.started_at_unix_ms,r.summary.session_epoch.clone(),r.summary.turn);
        ensure!(page.rows.windows(2).all(|w|key(&w[0])<key(&w[1])),"Task archive page order changed");
        match page.direction{
            Direction::Initial=>ensure!(self.records.is_empty(),"Unexpected initial task archive page"),
            Direction::Older=>ensure!(page.rows.last().zip(self.records.first()).is_none_or(|(new,old)|key(new)<key(old)),"Task archive older page overlaps"),
            Direction::Tail=>ensure!(self.records.last().zip(page.rows.first()).is_none_or(|(old,new)|key(old)<key(new)),"Task archive tail overlaps"),
        }
        // All updates must match an already loaded, exact immutable start.
        let mut changes=vec![];
        for u in page.updates{
            let i=self.records.binary_search_by_key(&key(&u),&key).map_err(|_|anyhow::anyhow!("Task archive update missing"))?;
            ensure!(same_start(&self.records[i].summary,&u.summary),"Task archive update identity changed");
            if self.records[i].summary!=u.summary||self.records[i].response!=u.response{changes.push((i,u));}
        }
        for (i,u) in changes{self.records[i]=u;self.list.splice(i+1..i+2,1);}
        let count=page.rows.len();
        if page.direction!=Direction::Older{self.stamp=page.stamp;}
        match page.direction{
            Direction::Initial=>{
                self.initialized=true;self.older=page.more;self.records=page.rows;
                self.list.splice(1..1,count);
            }
            Direction::Older=>{
                let anchor=self.list.logical_scroll_top();self.older=page.more;
                self.records.splice(0..0,page.rows);self.list.splice(1..1,count);
                // GPUI splice preserves current row + pixel offset. If the
                // user was on the top Load button itself, anchor the previous
                // first actual turn instead of jumping into older content.
                if count>0&&anchor.item_ix==0{
                    self.list.scroll_to(ListOffset{item_ix:count+1,offset_in_item:px(0.)});
                }
            }
            Direction::Tail=>{
                let at=self.records.len()+1;self.records.extend(page.rows);self.list.splice(at..at,count);self.tail_more=page.more;
            }
        }
        // Loading/error controls are row zero, terminal/live text last.
        self.list.splice(0..1,1);
        let i=self.records.len()+1;self.list.splice(i..i+1,1);
        Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn scope()->ArchiveScope{ArchiveScope{root:PathBuf::from("test"),project:"p".into(),task:"t".into()}}
    fn sample(n:u64)->ArchiveRow{
        ArchiveRow{summary:TranscriptSummary{local_id:"run".into(),session_epoch:"epoch".into(),turn:n,scope:litshop_plugins::turn_transcript::TranscriptScope{project_id:Some("p".into()),project_revision:Some(1),task_id:Some("t".into()),task_attempt_id:Some("run".into())},started_at_unix_ms:n,outcome:None,telemetry_id:None,request_preview:String::new()},prompt:format!("Turn {n}"),response:String::new(),preview:false,truncated:false}
    }
    #[test]
    fn prepend_preserves_exact_scrolled_record_and_tail_append_does_not_shift_it(){
        let mut a=TaskArchive::new(scope());
        a.apply(Page{direction:Direction::Initial,rows:(9..=40).map(sample).collect(),updates:vec![],more:true,stamp:TaskArchiveStamp::default(),archive_changed:false}).unwrap();
        a.list.scroll_to(ListOffset{item_ix:4,offset_in_item:px(5.)});
        a.apply(Page{direction:Direction::Older,rows:(1..=8).map(sample).collect(),updates:vec![],more:false,stamp:TaskArchiveStamp::default(),archive_changed:false}).unwrap();
        assert_eq!(a.list.logical_scroll_top().item_ix,12);assert_eq!(a.list.logical_scroll_top().offset_in_item,px(5.));
        assert_eq!(a.records[11].summary.turn,12);
        a.apply(Page{direction:Direction::Tail,rows:vec![sample(41)],updates:vec![],more:false,stamp:TaskArchiveStamp::default(),archive_changed:false}).unwrap();
        assert_eq!(a.list.logical_scroll_top().item_ix,12);assert_eq!(a.records.last().unwrap().summary.turn,41);
        assert_eq!(a.list.item_count(),43);
        assert!(a.apply(Page{direction:Direction::Older,rows:vec![sample(1)],updates:vec![],more:false,stamp:TaskArchiveStamp::default(),archive_changed:false}).is_err());
        assert_eq!(a.records.len(),41);
        a.apply(Page{direction:Direction::Tail,rows:vec![],updates:vec![],more:false,stamp:TaskArchiveStamp::default(),archive_changed:true}).unwrap();
        assert!(a.refresh_required);assert_eq!(a.records.len(),41);assert_eq!(a.list.logical_scroll_top().item_ix,12);
        a.refresh();assert!(a.records.is_empty()&&!a.refresh_required);
    }
    #[test]
    fn prior_attempt_turn_receipt_cannot_suppress_new_live_turn(){
        use litshop_plugins::turn_telemetry::TurnOutcome;
        let mut a=TaskArchive::new(scope());
        let mut first=sample(1);
        first.summary.outcome=Some(TurnOutcome::Completed);
        a.apply(Page{direction:Direction::Initial,rows:vec![first],updates:vec![],more:false,stamp:TaskArchiveStamp::default(),archive_changed:false}).unwrap();
        let one=LiveTaskTurn{attempt_id:"run".into(),session_epoch:"epoch".into(),turn:1,scope:a.records[0].summary.scope.clone()};
        let two=LiveTaskTurn{turn:2,..one.clone()};
        let another_epoch=LiveTaskTurn{session_epoch:"different".into(),..one.clone()};
        let another_attempt=LiveTaskTurn{attempt_id:"different".into(),..one.clone()};
        assert!(a.completed_live_turn(&one));
        assert!(!a.completed_live_turn(&two)); // next live text before archive catches up
        assert!(!a.completed_live_turn(&another_epoch)&&!a.completed_live_turn(&another_attempt));
        let another_generation=LiveTaskTurn{scope:litshop_plugins::turn_transcript::TranscriptScope{project_revision:Some(2),..one.scope.clone()},..one.clone()};
        assert!(!a.completed_live_turn(&another_generation));
        let mut pending=sample(2);
        a.apply(Page{direction:Direction::Tail,rows:vec![pending.clone()],updates:vec![],more:false,stamp:TaskArchiveStamp::default(),archive_changed:false}).unwrap();
        assert!(!a.completed_live_turn(&two)); // exact start alone is insufficient
        pending.summary.outcome=Some(TurnOutcome::Completed);
        a.apply(Page{direction:Direction::Tail,rows:vec![],updates:vec![pending],more:false,stamp:TaskArchiveStamp::default(),archive_changed:false}).unwrap();
        assert!(a.completed_live_turn(&two));
        a.scope.task="other".into();assert!(!a.completed_live_turn(&two));
        a.scope.task="t".into();a.scope.project="other".into();assert!(!a.completed_live_turn(&two));
        assert_eq!(a.records.len(),2);
    }
    #[test]
    fn unchanged_live_text_does_not_keep_old_turn_signature(){
        let mut a=TaskArchive::new(scope());
        // This pure virtual-list check deliberately holds page IO; production
        // unblocked polling also sees signature != requested and pages now.
        a.error=true;
        let first=TailSignature{run:Some("run".into()),status:TaskStatus::Running,revision:1,started:true,
            live_turn:Some(LiveTaskTurn{attempt_id:"run".into(),session_epoch:"epoch".into(),turn:1,scope:sample(1).summary.scope})};
        let mut next=first.clone();next.live_turn.as_mut().unwrap().turn=2;
        assert!(a.poll(first,Some("same text".into())));
        assert!(a.poll(next.clone(),Some("same text".into())));
        assert_eq!(a.signature.as_ref(),Some(&next));assert!(!a.poll(next,Some("same text".into())));
        assert_eq!(a.list.item_count(),2);
    }
    #[test]
    fn preview_is_bounded_utf8_and_task_scope_match_is_exact(){
        let value="文".repeat(PREVIEW_BYTES);
        let(s,clipped)=clip(&value);assert!(clipped&&s.len()<=PREVIEW_BYTES&&value.starts_with(&s));
        let mut a=sample(1).summary;let b=a.clone();a.scope.task_id=Some("other".into());assert!(!same_start(&a,&b));
    }
}
