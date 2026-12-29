//! Owner-only checklist journal viewer. It never opens a scheduler writer,
//! launches an agent, or estimates an actor or tool usage for a checklist row.
use super::*;
use crate::owned_dialog::{self,DialogSpec};
use litshop_research::study_scheduler::{StudyTodo,TodoHistoryReader,TodoHistoryPage,TodoHistoryEvent,TodoHistoryChange,TodoStatus};
const PAGE:usize=24;

fn time_label(ms:u64)->String{
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(i64::try_from(ms).unwrap_or(i64::MAX))
        .map(|d|d.format("%Y-%m-%d %H:%M:%S%.3f UTC").to_string()).unwrap_or_else(||format!("{ms} ms UTC"))
}
fn change_key(change:&TodoHistoryChange)->&'static str{
    match change{
        TodoHistoryChange::Created{..}=>"study.todo.history.created",
        TodoHistoryChange::Renamed{..}=>"study.todo.history.renamed",
        TodoHistoryChange::Status{status:TodoStatus::Running,..}=>"study.task.started-at",
        TodoHistoryChange::Status{status:TodoStatus::Done,..}=>"study.todo.history.completed",
        TodoHistoryChange::Status{status:TodoStatus::Pending,..}=>"study.todo.history.reopened",
        TodoHistoryChange::Status{status:TodoStatus::Invalidated,..}=>"study.task.invalidated-at",
    }
}
fn append_text(lines:&mut Vec<String>,key:&str,value:&str){
    // The complete journal text remains visible, including escaped controls.
    // Bound each virtual row rather than silently truncate a long reason.
    let value=format!("{}: {}",i18n::compact(key),approval_visible(value));
    let mut line=String::new();let mut width=0;
    for c in value.chars(){
        let w=if c.is_ascii(){1}else{2};
        if width+w>72&&!line.is_empty(){lines.push(std::mem::take(&mut line));width=0;}
        width+=w;line.push(c);
    }
    lines.push(line);
}
fn event_lines(e:&TodoHistoryEvent)->Vec<String>{
    let mut lines=vec![format!("#{}   {}   {}",e.seq,i18n::text(change_key(&e.change)),time_label(e.time))];
    match &e.change{
        TodoHistoryChange::Created{title}=>append_text(&mut lines,"study.task.title",title),
        TodoHistoryChange::Renamed{title,reason}=>{
            append_text(&mut lines,"study.task.title",title);
            append_text(&mut lines,"study.task.reason",reason);
        }
        TodoHistoryChange::Status{reason,..}=>append_text(&mut lines,"study.task.reason",reason),
    }
    if let Some(run)=&e.attempt{append_text(&mut lines,"agent.archive.attempt",run);}
    lines.push(String::new());lines
}
struct Loaded{reader:TodoHistoryReader,page:TodoHistoryPage,cursors:Vec<u64>}
struct TodoHistoryDialog{
    binding:project_review::ProjectBinding,library:PathBuf,item:StudyTodo,
    reader:Option<TodoHistoryReader>,cursors:Vec<u64>,next:Option<u64>,lines:Vec<String>,
    pending:Option<mpsc::Receiver<Result<Loaded>>>,failed:Option<Vec<u64>>,error:bool,
}
fn check_project(binding:&project_review::ProjectBinding,library:&Path)->Result<()>{
    let p=StudyProject::open(&binding.root,library)?;
    let s=p.snapshot()?;
    anyhow::ensure!(p.root()==binding.root.as_path()&&s.id==binding.id&&s.generation==binding.generation,"Reviewed project changed; reopen checklist history");
    Ok(())
}
impl TodoHistoryDialog{
    fn new(binding:project_review::ProjectBinding,library:PathBuf,item:StudyTodo,cx:&mut Context<Self>)->Self{
        let mut this=Self{binding,library,item,reader:None,cursors:vec![0],next:None,lines:vec![],pending:None,failed:None,error:false};
        this.load(vec![0],cx);this
    }
    fn load(&mut self,cursors:Vec<u64>,cx:&mut Context<Self>){
        if self.pending.is_some(){return}
        let Some(after)=cursors.last().copied()else{return};
        let binding=self.binding.clone();let library=self.library.clone();let item=self.item.clone();let reader=self.reader.clone();
        let requested=cursors.clone();let(tx,rx)=mpsc::sync_channel(1);
        self.error=false;self.failed=None;
        if std::thread::Builder::new().name("checklist-history-reader".into()).spawn(move||{
            let result=(||{
                check_project(&binding,&library)?;
                let reader=match reader{Some(r)=>r,None=>TodoHistoryReader::open(&binding.root.join("schedule"),item)?};
                let page=reader.page(after,PAGE)?;
                check_project(&binding,&library)?;
                Ok(Loaded{reader,page,cursors})
            })();let _=tx.send(result);
        }).is_err(){self.error=true;self.failed=Some(requested);cx.notify();return}
        self.pending=Some(rx);cx.notify();
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(Duration::from_millis(80)).await;
            let current=weak.update(cx,|this,cx|{
                let Some(rx)=this.pending.as_ref()else{return false};
                match rx.try_recv(){
                    Ok(Ok(loaded))=>{
                        this.reader=Some(loaded.reader);this.cursors=loaded.cursors;this.next=loaded.page.next_after;
                        this.lines=loaded.page.events.iter().flat_map(event_lines).collect();this.pending=None;this.failed=None;cx.notify();false
                    }
                    Ok(Err(_))|Err(mpsc::TryRecvError::Disconnected)=>{this.pending=None;this.error=true;this.failed=Some(requested.clone());cx.notify();false}
                    Err(mpsc::TryRecvError::Empty)=>true,
                }
            });if !matches!(current,Ok(true)){break}
        }).detach();
    }
}
impl Render for TodoHistoryDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let loading=self.pending.is_some();
        div().size_full().flex().flex_col().gap_2().p_3().bg(rgb(ds::SURFACE))
            .child(div().flex().items_center().gap_2()
                .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(approval_visible(&self.item.title)))
                .child(muted(format!("{}: {}",i18n::compact("study.task.tool-calls"),i18n::text("agent.live.unreported")))))
            .children(loading.then(||muted(i18n::compact("agent.archive.loading"))))
            .children(self.error.then(||div().text_sm().text_color(rgb(ds::DANGER)).child(i18n::text("study.todo.history.error"))))
            .child(div().flex_1().min_h_0().border_t_1().border_color(rgb(ds::LINE))
                .child(gpui::uniform_list(("todo-history-lines",self.cursors.last().copied().unwrap_or(0) as usize),self.lines.len(),cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,_|{
                    range.map(|i|div().h(px(22.)).w_full().px_2().text_sm().child(this.lines.get(i).cloned().unwrap_or_default())).collect::<Vec<_>>()
                })).size_full().min_h_0()))
            .child(div().flex().items_center().gap_2()
                .children((!loading&&!self.error&&self.cursors.len()>1).then(||ds::chat_action("todo-history-previous","chevron-left",i18n::action("study.previous"),true).on_click(cx.listener(|this,_,_,cx|{
                    let mut cursors=this.cursors.clone();cursors.pop();this.load(cursors,cx);
                }))))
                .children((!loading&&!self.error&&self.next.is_some()).then(||ds::chat_action("todo-history-next","chevron-right",i18n::action("study.next"),true).on_click(cx.listener(|this,_,_,cx|{
                    if let Some(next)=this.next{let mut cursors=this.cursors.clone();cursors.push(next);this.load(cursors,cx);}
                }))))
                .children((self.error&&!loading).then(||ds::chat_action("todo-history-retry","refresh",i18n::action("agent.refresh"),true).on_click(cx.listener(|this,_,_,cx|{
                    if let Some(cursors)=this.failed.clone(){this.load(cursors,cx);}
                }))))
                .child(div().flex_1())
                .child(button("todo-history-close",i18n::action("feedback.dismiss")).on_click(cx.listener(|_,_,window,_|window.remove_window()))))
    }
}
impl AgentWindow{
    pub(super) fn open_todo_history(&mut self,binding:project_review::ProjectBinding,item:StudyTodo,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.project_ui.current_binding().as_ref()==Some(&binding),"Project selection changed; reopen checklist history");
        let library=self.library_root.clone();
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("study.todo.history"),680.,480.).min_size(540.,340.),move|_,_,cx|TodoHistoryDialog::new(binding,library,item,cx)).map(|_|())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn checklist_history_labels_and_utc_precision(){
        assert_eq!(time_label(1234),"1970-01-01 00:00:01.234 UTC");
        assert_eq!(change_key(&TodoHistoryChange::Status{status:TodoStatus::Pending,reason:"why".into()}),"study.todo.history.reopened");
        assert_eq!(change_key(&TodoHistoryChange::Status{status:TodoStatus::Invalidated,reason:"why".into()}),"study.task.invalidated-at");
        let e=TodoHistoryEvent{seq:3,time:1234,task_revision:2,previous_revision:Some(1),attempt:Some("exact-run".into()),change:TodoHistoryChange::Renamed{title:"Retained title".into(),reason:format!("{} END-SENTINEL","reason ".repeat(1000))}};
        let rows=event_lines(&e);
        assert!(rows.iter().any(|r|r.contains("Retained title")));
        assert!(rows.join("").contains("END-SENTINEL"));
        assert!(rows.iter().any(|r|r.contains("exact-run")));
    }
}
