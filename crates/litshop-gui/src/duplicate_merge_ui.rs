//! Owner-local duplicate finder and exact native merge review. No automatic
//! choice of surviving item or source. All library access uses the sole
//! Workbench writer; the child window holds only read-only DTOs.
use super::*;
use anyhow::ensure;
use crate::owned_dialog::{self,DialogOwner,DialogSpec};
use litshop_core::{DuplicateGroup,MergePreview,MergeReport,ItemSummary};

const MAX_REVIEW_BYTES:usize=1024*1024;
const MAX_REVIEW_ROWS:usize=32768;
const MAX_SOURCES:usize=128;
enum Loaded{Groups(Vec<DuplicateGroup>),Review(MergePreview,Vec<String>),Applied(MergeReport)}
type Reply=mpsc::Receiver<std::result::Result<Loaded,String>>;
struct DuplicateDialog{
    owner:DialogOwner<Workbench>,
    root:PathBuf,
    groups:Vec<DuplicateGroup>,
    group:Option<usize>,
    target:Option<String>,
    sources:Vec<String>,
    review:Option<MergePreview>,
    rows:Vec<String>,
    seen:Vec<bool>,
    pending:Option<Reply>,
    applying:bool,
    error:Option<String>,
    report:Option<MergeReport>,
}
fn literal(s:&str)->String{
    let escaped=crate::native_research_review::exact_json(&serde_json::Value::String(s.to_owned()));
    escaped[1..escaped.len()-1].to_owned()
}
fn review_rows(preview:&MergePreview)->Result<Vec<String>>{
    let text=crate::native_research_review::exact_json(&serde_json::to_value(preview)?);
    ensure!(text.len()<=MAX_REVIEW_BYTES,crate::i18n::text("duplicate.review-large"));
    let mut head=format!("{}: {} · {} · r{}
",crate::i18n::text("duplicate.keep"),literal(&preview.target.title),preview.target.id,preview.target.revision);
    for (i,source) in preview.sources.iter().enumerate(){
        head.push_str(&format!("{} {}: {} · {} · r{}
",crate::i18n::text("duplicate.source"),i+1,literal(&source.title),source.id,source.revision));
    }
    head.push_str(&format!("{}: {}
",crate::i18n::text("duplicate.conflicts"),preview.conflicts.len()));
    for (key,values) in &preview.conflicts {
        head.push_str(&format!("{}: {}
",literal(key),crate::native_research_review::exact_json(&serde_json::to_value(values)?)));
    }
    ensure!(text.len().saturating_add(head.len())<=MAX_REVIEW_BYTES,crate::i18n::text("duplicate.review-large"));
    let mut rows=crate::native_research_review::lines(&head,68);
    rows.extend(crate::native_research_review::lines(&text,68));
    ensure!(!rows.is_empty()&&rows.len()<=MAX_REVIEW_ROWS,crate::i18n::text("duplicate.review-large"));
    Ok(rows)
}
fn scan_job(parent:&mut Workbench, root:PathBuf,cx:&mut Context<Workbench>)->Result<Reply>{
    ensure!(parent.job.is_none(),crate::i18n::text("duplicate.wait"));
    ensure!(parent.library.as_ref().is_some_and(|lib|lib.root()==root),crate::i18n::text("duplicate.changed"));
    let(tx,rx)=mpsc::sync_channel(1);
    parent.start_job(crate::i18n::text("duplicate.scanning"),false,move|lib,_|{
        let result=(||{ensure!(lib.root()==root,crate::i18n::text("duplicate.changed"));Ok(Loaded::Groups(lib.duplicate_groups()?))})()
            .map_err(|e:anyhow::Error|format!("{e:#}"));
        let _=tx.send(result);
        Ok(jobs::Outcome{skip_refresh:true,..Default::default()})
    },cx)?;
    Ok(rx)
}
impl DuplicateDialog{
    fn new(owner:DialogOwner<Workbench>,root:PathBuf,rx:Reply,window:&mut Window,cx:&mut Context<Self>)->Self{
        let weak=cx.weak_entity();
        window.on_window_should_close(cx,move|_,app|weak.update(app,|this,_|!this.applying).unwrap_or(true));
        let mut this=Self{owner,root,groups:vec![],group:None,target:None,sources:vec![],review:None,rows:vec![],seen:vec![],pending:None,applying:false,error:None,report:None};
        this.watch(rx,cx);this
    }
    fn watch(&mut self,rx:Reply,cx:&mut Context<Self>){
        self.pending=Some(rx);self.error=None;cx.notify();
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(Duration::from_millis(100)).await;
            let keep=weak.update(cx,|this,cx|{
                let Some(rx)=&this.pending else{return false;};
                let loaded=match rx.try_recv(){
                    Ok(result)=>result,
                    Err(mpsc::TryRecvError::Empty)=>return true,
                    Err(mpsc::TryRecvError::Disconnected)=>Err(crate::i18n::text("duplicate.worker-lost").into()),
                };
                let was_applying=this.applying;
                this.pending=None;this.applying=false;
                match loaded{
                    Ok(Loaded::Groups(groups))=>{this.groups=groups;this.group=None;this.target=None;this.sources.clear();this.report=None;this.review=None;},
                    Ok(Loaded::Review(preview,rows))=>{this.seen=vec![false;rows.len()];this.rows=rows;this.review=Some(preview);},
                    Ok(Loaded::Applied(report))=>{this.report=Some(report);this.review=None;this.rows.clear();this.seen.clear();this.group=None;this.groups.clear();},
                    Err(error)=>{this.error=Some(error);if was_applying{this.review=None;this.group=None;this.groups.clear();}},
                }
                cx.notify();false
            });
            if !matches!(keep,Ok(true)){break;}
        }).detach();
    }
    fn refresh(&mut self,cx:&mut Context<Self>)->Result<()>{
        ensure!(self.pending.is_none(),crate::i18n::text("duplicate.wait"));
        let root=self.root.clone();
        let rx=self.owner.update_entity(cx,move|parent,cx|scan_job(parent,root,cx))??;
        self.watch(rx,cx);Ok(())
    }
    fn candidates(&self)->&[ItemSummary]{
        self.group.and_then(|i|self.groups.get(i)).map(|g|g.candidates.as_slice()).unwrap_or(&[])
    }
    fn choose_group(&mut self,i:usize,cx:&mut Context<Self>){
        if self.pending.is_some()||i>=self.groups.len(){return;}
        self.group=Some(i);self.target=None;self.sources.clear();self.review=None;self.error=None;cx.notify();
    }
    fn choose_target(&mut self,id:String,cx:&mut Context<Self>){
        if self.pending.is_some()||!self.candidates().iter().any(|c|c.id==id){return;}
        self.sources.retain(|s|s!=&id);self.target=Some(id);self.review=None;cx.notify();
    }
    fn toggle_source(&mut self,id:String,cx:&mut Context<Self>){
        if self.pending.is_some()||self.target.as_deref()==Some(&id)||!self.candidates().iter().any(|c|c.id==id){return;}
        if let Some(i)=self.sources.iter().position(|v|v==&id){self.sources.remove(i);}
        else if self.sources.len()<MAX_SOURCES{self.sources.push(id);}
        self.review=None;cx.notify();
    }
    fn preview(&mut self,cx:&mut Context<Self>)->Result<()>{
        ensure!(self.pending.is_none()&&!self.sources.is_empty(),crate::i18n::text("duplicate.select"));
        let target=self.candidates().iter().find(|c|Some(&c.id)==self.target.as_ref()).cloned().context(crate::i18n::text("duplicate.select"))?;
        let sources=self.sources.iter().map(|id|self.candidates().iter().find(|c|&c.id==id).cloned().context(crate::i18n::text("duplicate.changed"))).collect::<Result<Vec<_>>>()?;
        let root=self.root.clone();
        let(tx,rx)=mpsc::sync_channel(1);
        self.owner.update_entity(cx,move|parent,cx|->Result<()>{
            ensure!(parent.job.is_none(),crate::i18n::text("duplicate.wait"));
            ensure!(parent.library.as_ref().is_some_and(|lib|lib.root()==root),crate::i18n::text("duplicate.changed"));
            parent.start_job(crate::i18n::text("duplicate.scanning"),false,move|lib,_|{
                let result=(||{
                    ensure!(lib.root()==root,crate::i18n::text("duplicate.changed"));
                    let preview=lib.preview_merge(&target.id,&sources.iter().map(|s|s.id.clone()).collect::<Vec<_>>())?;
                    ensure!(preview.target==target&&preview.sources==sources,crate::i18n::text("duplicate.changed"));
                    let rows=review_rows(&preview)?;Ok(Loaded::Review(preview,rows))
                })().map_err(|e:anyhow::Error|format!("{e:#}"));
                let _=tx.send(result);
                Ok(jobs::Outcome{skip_refresh:true,..Default::default()})
            },cx)
        })??;
        self.watch(rx,cx);Ok(())
    }
    fn apply(&mut self,cx:&mut Context<Self>)->Result<()>{
        ensure!(self.pending.is_none()&&!self.seen.is_empty()&&self.seen.iter().all(|seen|*seen),crate::i18n::text("workspace.review.remaining"));
        let preview=self.review.clone().context(crate::i18n::text("duplicate.changed"))?;
        let root=self.root.clone();let(tx,rx)=mpsc::sync_channel(1);
        self.owner.update_entity(cx,move|parent,cx|->Result<()>{
            ensure!(parent.job.is_none(),crate::i18n::text("duplicate.wait"));
            ensure!(parent.library.as_ref().is_some_and(|lib|lib.root()==root)&&parent.guard_switch(cx),crate::i18n::text("duplicate.changed"));
            parent.start_job(crate::i18n::text("duplicate.merging"),false,move|lib,_|{
                let result=(||{ensure!(lib.root()==root,crate::i18n::text("duplicate.changed"));Ok(Loaded::Applied(lib.merge_duplicates(&preview)?))})()
                    .map_err(|e:anyhow::Error|format!("{e:#}"));
                // Even an error may follow a successfully published target;
                // refresh from authoritative units and never replay blindly.
                let message=match &result{Ok(_)=>crate::i18n::text("duplicate.finished"),Err(_)=>crate::i18n::text("duplicate.inspect")};
                let _=tx.send(result);
                Ok(jobs::Outcome::message(message))
            },cx)
        })??;
        self.applying=true;self.watch(rx,cx);Ok(())
    }
    fn attempt(&mut self,result:Result<()>,cx:&mut Context<Self>){
        if let Err(error)=result{self.error=Some(format!("{error:#}"));cx.notify();}
    }
}
impl Render for DuplicateDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let busy=self.pending.is_some();
        let review=self.review.is_some();
        let all_seen=!self.seen.is_empty()&&self.seen.iter().all(|v|*v);
        let mut body=div().flex_1().min_h_0().w_full();
        if review{
            body=body.child(div().flex().flex_col().size_full().min_h_0()
                .child(muted(crate::i18n::text("duplicate.trash-notice")))
                .child(uniform_list("duplicate-reviewed-json",self.rows.len(),cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,cx|{
                    let was_complete=this.seen.iter().all(|v|*v);
                    for index in range.clone(){if let Some(v)=this.seen.get_mut(index){*v=true;}}
                    if !was_complete&&this.seen.iter().all(|v|*v){cx.notify();}
                    range.map(|i|div().h(px(20.)).w_full().text_xs().font_family("monospace").child(this.rows[i].clone())).collect::<Vec<_>>()
                })).size_full().min_h_0()));
        }else if let Some(report)=&self.report{
            body=body.child(div().id("duplicate-result").size_full().overflow_y_scroll().flex().flex_col().gap_2()
                .child(heading(crate::i18n::text("duplicate.finished")))
                .child(muted(crate::i18n::format_text("duplicate.result",&[("copied",report.merged_sources.len().to_string()),("trashed",report.tombstoned.len().to_string()),("errors",report.errors.len().to_string())])))
                .child(div().text_sm().child(report.target_id.clone()))
                .children(report.errors.iter().map(|(id,error)|div().text_sm().child(format!("{id}: {}",literal(error))))));
        }else if self.group.is_some(){
            body=body.child(div().flex().flex_col().size_full().min_h_0().gap_2()
                .child(muted(crate::i18n::text("duplicate.select")))
                .child(uniform_list("duplicate-members",self.candidates().len(),cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,cx|{
                    range.filter_map(|i|{
                        let item=this.candidates().get(i)?.clone();let id=item.id.clone();
                        let target=this.target.as_deref()==Some(&id);
                        let selected=this.sources.iter().position(|s|s==&id);
                        let mut row=div().h(px(58.)).px_1().border_b_1().border_color(rgb(BORDER)).flex().items_center().gap_2()
                            .child(div().flex_1().min_w_0().flex().flex_col()
                                .child(div().text_sm().truncate().child(literal(&item.title)))
                                .child(muted(format!("{} · r{}",item.id,item.revision))));
                        let id_target=id.clone();
                        let keep=button(("duplicate-target",i),i18n::selected(i18n::action("duplicate.keep"),target));
                        row=row.child(if this.pending.is_none(){keep.on_click(cx.listener(move|this,_,_,cx|this.choose_target(id_target.clone(),cx)))}else{keep.opacity(0.45)});
                        let add=button(("duplicate-source",i),i18n::selected(i18n::action(if selected.is_some(){"duplicate.selected"}else{"duplicate.source"}),selected.is_some()));
                        row=row.child(if !target&&this.pending.is_none(){add.on_click(cx.listener(move|this,_,_,cx|this.toggle_source(id.clone(),cx)))}else{add.opacity(0.45)});
                        row=row.child(div().w(px(22.)).text_xs().text_color(rgb(design_system::MUTED)).child(selected.map(|i|(i+1).to_string()).unwrap_or_default()));
                        Some(row)
                    }).collect::<Vec<_>>()
                })).size_full().min_h_0()));
        }else{
            body=body.child(div().flex().flex_col().size_full().min_h_0()
                .children((self.groups.is_empty()&&!busy).then(||muted(crate::i18n::text("duplicate.empty"))))
                .child(uniform_list("duplicate-groups",self.groups.len(),cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,cx|{
                    range.filter_map(|i|{
                        let group=this.groups.get(i)?;
                        let reason=crate::i18n::text(if group.reason.starts_with("normalized DOI"){"duplicate.doi"}else{"duplicate.title"});
                        Some(div().id(("duplicate-group",i)).h(px(54.)).px_2().border_b_1().border_color(rgb(BORDER))
                            .flex().items_center().justify_between().cursor_pointer()
                            .hover(|e|e.bg(rgb(design_system::HOVER)))
                            .child(div().min_w_0().flex_1().flex().flex_col().child(div().text_sm().truncate().child(literal(&group.key))).child(muted(reason)))
                            .child(muted(group.candidates.len().to_string()))
                            .on_click(cx.listener(move|this,_,_,cx|this.choose_group(i,cx))))
                    }).collect::<Vec<_>>()
                })).size_full().min_h_0()));
        }
        let mut footer=div().w_full().flex_shrink_0().flex().items_center().gap_2().pt_2().border_t_1().border_color(rgb(BORDER));
        if !busy{
            if review{
                footer=footer.child(design_system::dialog_button("duplicate-back-review",i18n::action("agent.back")).on_click(cx.listener(|this,_,_,cx|{this.review=None;this.rows.clear();this.seen.clear();cx.notify();})));
                let merge=design_system::dialog_button("duplicate-confirm",i18n::action("duplicate.merge"));
                footer=footer.child(if all_seen{merge.on_click(cx.listener(|this,_,_,cx|{let result=this.apply(cx);this.attempt(result,cx);}))}else{merge.opacity(0.45)})
                    .children((!all_seen).then(||muted(crate::i18n::text("workspace.review.remaining"))));
            }else if self.group.is_some(){
                footer=footer.child(design_system::dialog_button("duplicate-back",i18n::action("agent.back")).on_click(cx.listener(|this,_,_,cx|{this.group=None;this.target=None;this.sources.clear();cx.notify();})));
                let preview=design_system::dialog_button("duplicate-preview",i18n::action("duplicate.preview"));
                footer=footer.child(if self.target.is_some()&&!self.sources.is_empty(){preview.on_click(cx.listener(|this,_,_,cx|{let result=this.preview(cx);this.attempt(result,cx);}))}else{preview.opacity(0.45)});
            }else{
                footer=footer.child(design_system::dialog_button("duplicate-refresh",i18n::action("agent.refresh")).on_click(cx.listener(|this,_,_,cx|{let result=this.refresh(cx);this.attempt(result,cx);})));
            }
        }
        footer=footer.child(div().flex_1()).children((!self.applying).then(||design_system::dialog_button("duplicate-close",i18n::action("feedback.dismiss")).on_click(cx.listener(|this,_,window,cx|{if !this.applying{window.defer(cx,|w,cx|if owned_dialog::prepare_child_close(w,cx){w.remove_window()});}}))));
        div().size_full().flex().flex_col().p_3().gap_2().bg(rgb(design_system::SURFACE))
            .children(busy.then(||muted(crate::i18n::text(if self.applying{"duplicate.merging"}else{"duplicate.scanning"}))))
            .children(self.error.as_ref().map(|e|div().text_sm().text_color(rgb(0xB42318)).child(literal(e))))
            .child(body).child(footer)
    }
}
impl Workbench{
    pub(super) fn open_duplicate_finder(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        ensure!(self.guard_switch(cx),crate::i18n::text("duplicate.wait"));
        let root=self.library.as_ref().context(crate::i18n::text("duplicate.wait"))?.root().to_owned();
        let rx=scan_job(self,root.clone(),cx)?;
        owned_dialog::open(window,cx,DialogSpec::new(crate::i18n::text("duplicate.finder"),780.,600.).min_size(640.,420.),
            move|owner,window,cx|DuplicateDialog::new(owner,root,rx,window,cx)).map(|_|())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_duplicate_review_display_contains_full_source_and_conflicts(){
        let folder=tempfile::tempdir().unwrap();
        let mut l=Library::open(folder.path()).unwrap();
        let a=l.create("review survivor").unwrap();
        let b=l.create("review source").unwrap();
        let preview=l.preview_merge(&a,&[b.clone()]).unwrap();
        let rows=review_rows(&preview).unwrap().join("\n");
        assert!(rows.contains("review survivor")&&rows.contains("review source"));
        assert!(rows.contains(&a)&&rows.contains(&b));
        assert!(rows.contains("metadata_after")&&rows.contains("source_manifest_sha256"));
    }
}
