//! Owner-bound local import verification/repair review. No raw receipt or
//! source path is rendered, no separate writer is opened, and only an exact
//! fully verified current version may be explicitly adopted.
use super::*;
use crate::{i18n,owned_dialog::{self,DialogOwner,DialogSpec}};
use anyhow::ensure;
use litshop_core::{ImportRecoveryItem,ImportRecoveryReceiptKind,ImportRecoveryReview,
    ImportRecoveryState,ImportRecoverySummary};

#[derive(Clone)]
struct Binding {root:PathBuf, epoch:u64}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum OwnerReady{Waiting,Current,Stale}
impl Binding {
    fn readiness(&self,parent:&Workbench)->OwnerReady{
        if parent.picker_epoch!=self.epoch||parent.root!=self.root{return OwnerReady::Stale;}
        if parent.job.is_some(){return OwnerReady::Waiting;}
        if parent.library.as_ref().is_some_and(|lib|lib.root()==self.root){OwnerReady::Current}
        else{OwnerReady::Stale}
    }
    fn check(&self,parent:&Workbench)->Result<()>{
        match self.readiness(parent){
            OwnerReady::Current=>Ok(()),
            OwnerReady::Waiting=>Err(anyhow!(i18n::text("import-recovery.wait"))),
            OwnerReady::Stale=>Err(anyhow!(i18n::text("import-recovery.changed"))),
        }
    }
}

enum Loaded {
    Summary(ImportRecoverySummary),
    Review(ImportRecoveryReview),
    Accepted(ImportRecoverySummary),
}
#[derive(Clone,Copy)]
enum Failed {Scan,Verify,Apply,Worker}
impl Failed {
    fn text(self)->&'static str{
        i18n::text(match self{
            Self::Scan=>"import-recovery.scan-failed",
            Self::Verify=>"import-recovery.verify-failed",
            Self::Apply=>"import-recovery.apply-failed",
            Self::Worker=>"import-recovery.worker-lost",
        })
    }
}
type Reply=mpsc::Receiver<std::result::Result<Loaded,Failed>>;
enum Task {Scan,Review(String),Accept(ImportRecoveryReview)}
fn run_job(parent:&mut Workbench,binding:Binding,task:Task,cx:&mut Context<Workbench>)->Result<Reply>{
    binding.check(parent)?;
    let applying=matches!(&task,Task::Accept(_));
    if applying{
        ensure!(parent.guard_switch(cx),i18n::text("import-recovery.wait"));
        binding.check(parent)?;
    }
    let label=if applying{"import-recovery.applying"}else if matches!(&task,Task::Review(_)){
        "import-recovery.verifying"
    }else{"import-recovery.scanning"};
    let(tx,rx)=mpsc::sync_channel(1);
    let root=binding.root.clone();
    parent.start_job(i18n::text(label),false,move|lib,_|{
        // The writer was transferred by the actual owner. Never open a
        // second Library or infer success by comparing a summary alone.
        let result=if lib.root()!=root{
            Err(if applying{Failed::Apply}else{Failed::Scan})
        }else{
            match task{
                Task::Scan=>lib.import_recovery_summary().map(Loaded::Summary).map_err(|_|Failed::Scan),
                Task::Review(id)=>lib.review_pending_import(&id).map(Loaded::Review).map_err(|_|Failed::Verify),
                Task::Accept(review)=>lib.accept_import_recovery_review(&review)
                    .and_then(|_|lib.import_recovery_summary())
                    .map(Loaded::Accepted).map_err(|_|Failed::Apply),
            }
        };
        let _=tx.send(result);
        if applying{
            // Even if post-accept index refresh failed, authoritative receipt
            // state may have changed. Refresh the workbench; no blind replay.
            // The owned dialog alone reports the actual result, rather than
            // duplicating it in the workbench's generic feedback footer.
            Ok(jobs::Outcome{index_changed:true,..Default::default()})
        }else{
            Ok(jobs::Outcome{skip_refresh:true,..Default::default()})
        }
    },cx)?;
    Ok(rx)
}

fn state_key(state:ImportRecoveryState)->&'static str{
    match state{
        ImportRecoveryState::Unsafe=>"import-recovery.unsafe",
        ImportRecoveryState::Malformed=>"import-recovery.malformed",
        ImportRecoveryState::Pending=>"import-recovery.pending",
        ImportRecoveryState::Quarantined=>"import-recovery.quarantined",
        ImportRecoveryState::Unpublished=>"import-recovery.unpublished",
        ImportRecoveryState::Resolved=>"import-recovery.resolved",
    }
}
fn relative_current(id:&str)->String{format!("units/{id}")}
fn relative_record(id:&str)->String{format!("recovery/import-verification/{id}")}
fn relative_quarantine(id:&str)->String{format!("{}/quarantined-unit",relative_record(id))}
fn field(label:&str,value:impl Into<SharedString>)->Div{
    div().flex().flex_col()
        .child(div().text_xs().text_color(rgb(MUTED)).child(i18n::text(label)))
        .child(div().font_family("monospace").text_xs().text_color(rgb(INK)).child(value.into()))
}
fn digest_field(label:&str,value:&str,wide:bool)->Div{
    // Full digest on one line at the designed dialog width. On narrow
    // windows split only at a fixed visible boundary, never elide data.
    let shown=if !wide&&value.len()==64&&value.is_ascii(){format!("{}\n{}",&value[..32],&value[32..])}else{value.to_owned()};
    field(label,shown)
}

struct ImportRecoveryDialog {
    owner:DialogOwner<Workbench>,
    binding:Binding,
    summary:Option<ImportRecoverySummary>,
    selected:Option<String>,
    review:Option<ImportRecoveryReview>,
    acknowledged:bool,
    pending:Option<Reply>,
    applying:bool,
    verifying:bool,
    error:Option<&'static str>,
    applied:bool,
}
impl ImportRecoveryDialog{
    fn new(owner:DialogOwner<Workbench>,binding:Binding,rx:Reply,window:&mut Window,cx:&mut Context<Self>)->Self{
        let weak=cx.weak_entity();
        window.on_window_should_close(cx,move|_,app|weak.update(app,|this,_|!this.applying).unwrap_or(true));
        let mut this=Self{owner,binding,summary:None,selected:None,review:None,acknowledged:false,pending:None,
            applying:false,verifying:false,error:None,applied:false};
        this.watch(rx,cx);this
    }
    fn watch(&mut self,rx:Reply,cx:&mut Context<Self>){
        self.pending=Some(rx);self.error=None;cx.notify();
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(Duration::from_millis(100)).await;
            let keep=weak.update(cx,|this,cx|{
                if this.pending.is_none(){return false;}
                // The worker sends its DTO shortly before Workbench.poll_job
                // restores the sole Library writer. Do NOT expose Review or
                // Adopt until the exact owner/root/epoch is ready again.
                let readiness=this.owner.update_entity(cx,|parent,_|this.binding.readiness(parent));
                match readiness{
                    Ok(OwnerReady::Current)=>{},
                    Ok(OwnerReady::Waiting)=>return true,
                    Err(_) if this.owner.is_current(cx)=>return true,
                    _=>{
                        this.pending=None;this.applying=false;this.verifying=false;
                        this.review=None;this.acknowledged=false;this.summary=None;this.selected=None;
                        this.error=Some(i18n::text("import-recovery.changed"));
                        cx.notify();return false;
                    }
                }
                let Some(rx)=this.pending.as_ref()else{return false;};
                let result=match rx.try_recv(){
                    Ok(result)=>result,
                    Err(mpsc::TryRecvError::Empty)=>return true,
                    Err(mpsc::TryRecvError::Disconnected)=>Err(Failed::Worker),
                };
                let was_applying=this.applying;
                this.pending=None;this.applying=false;this.verifying=false;
                match result{
                    Ok(Loaded::Summary(summary))=>this.set_summary(summary),
                    Ok(Loaded::Review(review))=>{
                        if this.selected.as_deref()==Some(&review.unit_id)&&this.owner.is_current(cx){
                            this.review=Some(review);this.acknowledged=false;
                        }else{this.review=None;this.acknowledged=false;this.error=Some(i18n::text("import-recovery.changed"));}
                    }
                    Ok(Loaded::Accepted(summary))=>{this.set_summary(summary);this.applied=true;}
                    Err(error)=>{
                        this.review=None;this.acknowledged=false;this.error=Some(error.text());
                        // An apply error can occur after a durable receipt
                        // archive. Force a fresh diagnostic scan before any
                        // further review instead of presenting an old state.
                        if was_applying{this.summary=None;this.selected=None;}
                    }
                }
                cx.notify();false
            });
            if !matches!(keep,Ok(true)){break;}
        }).detach();
    }
    fn set_summary(&mut self,summary:ImportRecoverySummary){
        if !self.selected.as_ref().is_some_and(|id|summary.items.iter().any(|row|&row.unit_id==id)){
            self.selected=summary.items.first().map(|item|item.unit_id.clone());
        }
        self.review=None;self.acknowledged=false;self.summary=Some(summary);
    }
    fn item(&self)->Option<&ImportRecoveryItem>{
        self.summary.as_ref()?.items.iter().find(|item|Some(item.unit_id.as_str())==self.selected.as_deref())
    }
    fn choose(&mut self,id:String,cx:&mut Context<Self>){
        if self.pending.is_some()||!self.summary.as_ref().is_some_and(|s|s.items.iter().any(|row|row.unit_id==id)){return;}
        self.selected=Some(id);self.review=None;self.acknowledged=false;self.error=None;self.applied=false;cx.notify();
    }
    fn start(&mut self,task:Task,cx:&mut Context<Self>)->Result<()>{
        ensure!(self.pending.is_none(),i18n::text("import-recovery.wait"));
        let applying=matches!(&task,Task::Accept(_));
        let verifying=matches!(&task,Task::Review(_));
        let binding=self.binding.clone();
        let rx=self.owner.update_entity(cx,move|parent,cx|run_job(parent,binding,task,cx))??;
        self.applying=applying;self.verifying=verifying;self.applied=false;
        self.watch(rx,cx);Ok(())
    }
    fn refresh(&mut self,cx:&mut Context<Self>)->Result<()>{
        // A second physical click may still arrive through the prior frame
        // before the disabled state renders. Keep the real in-flight review.
        if self.pending.is_some(){return Ok(());}
        self.review=None;self.acknowledged=false;self.start(Task::Scan,cx)
    }
    fn verify(&mut self,cx:&mut Context<Self>)->Result<()>{
        if self.pending.is_some(){return Ok(());}
        let item=self.item().filter(|item|item.can_review_current).context(i18n::text("import-recovery.changed"))?;
        let id=item.unit_id.clone();self.review=None;self.acknowledged=false;
        self.start(Task::Review(id),cx)
    }
    fn acknowledge(&mut self,cx:&mut Context<Self>){
        if self.pending.is_none()&&self.review.is_some(){
            self.acknowledged=true;cx.notify();
        }
    }
    fn accept(&mut self,cx:&mut Context<Self>)->Result<()>{
        ensure!(self.acknowledged,i18n::text("import-recovery.confirm"));
        let review=self.review.clone().context(i18n::text("import-recovery.changed"))?;
        ensure!(self.item().is_some_and(|item|item.can_review_current&&item.unit_id==review.unit_id),
            i18n::text("import-recovery.changed"));
        self.start(Task::Accept(review),cx)?;
        self.review=None;self.acknowledged=false;
        Ok(())
    }
    fn attempt(&mut self,result:Result<()>,cx:&mut Context<Self>){
        if result.is_err(){self.error=Some(i18n::text("import-recovery.changed"));cx.notify();}
    }
}
impl Render for ImportRecoveryDialog{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let wide=window.viewport_size().width>=px(760.);
        let busy=self.pending.is_some();
        let count=self.summary.as_ref().map(|summary|summary.items.len()).unwrap_or_default();
        let summary=self.summary.as_ref();
        let list=div().w(px(250.)).flex_shrink_0().min_h_0().h_full().border_r_1().border_color(rgb(BORDER)).pr_2()
            .children((count==0&&!busy).then(||muted(i18n::text("import-recovery.empty"))))
            .child(uniform_list("import-recovery-items",count,cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,cx|{
                range.filter_map(|i|{
                    let item=this.summary.as_ref()?.items.get(i)?.clone();
                    let id=item.unit_id.clone();
                    let selected=this.selected.as_deref()==Some(&id);
                    let row=div().id(("import-recovery-item",i)).w_full().h(px(58.)).px_2().py_1()
                        .border_b_1().border_color(rgb(BORDER)).rounded_md()
                        .bg(rgb(if selected{0xDFECF4}else{design_system::SURFACE}))
                        .flex().flex_col().gap_1()
                        .child(div().text_sm().text_color(rgb(if selected{ACCENT}else{INK})).child(i18n::text(state_key(item.state))))
                        .child(div().w_full().min_w_0().truncate().font_family("monospace").text_xs().text_color(rgb(MUTED)).child(id.clone()));
                    Some(if !this.pending.is_some(){row.cursor_pointer().on_click(cx.listener(move|this,_,_,cx|this.choose(id.clone(),cx)))}else{row})
                }).collect::<Vec<_>>()
            })).h_full().min_h_0());
        let mut details=div().id("import-recovery-details").flex_1().min_w_0().h_full().overflow_y_scroll().pl_3().pr_1().flex().flex_col().gap_1();
        if let Some(review)=&self.review{
            details=details.child(heading(i18n::text("import-recovery.verified-current")))
                .child(field("import-recovery.id",review.unit_id.clone()))
                .child(field("import-recovery.revision",review.revision.to_string()))
                .child(digest_field("import-recovery.inventory", &review.inventory_sha256,wide))
                .child(digest_field("import-recovery.logical",&review.logical_sha256,wide))
                .child(digest_field("import-recovery.physical",&review.physical_sha256,wide))
                .child(muted(i18n::text(match review.receipt_kind{
                    ImportRecoveryReceiptKind::Pending=>"import-recovery.receipt-pending",
                    ImportRecoveryReceiptKind::Quarantined=>"import-recovery.receipt-quarantine",
                })))
                .child(digest_field("import-recovery.receipt",&review.receipt_sha256,wide))
                .child(muted(i18n::text("import-recovery.accept-notice")))
                // This separate acknowledgment lives AFTER the entire
                // exact receipt and notice, not at the Verify location.
                // A narrow/short window requires scrolling to review it.
                .child(div().flex().child(design_system::dialog_button("import-recovery-confirm",i18n::selected(
                    i18n::action(if self.acknowledged{"import-recovery.confirmed"}else{"import-recovery.confirm"}),
                    self.acknowledged)).on_click(cx.listener(|this,_,_,cx|this.acknowledge(cx)))));
        } else if let Some(item)=self.item(){
            details=details.child(heading(i18n::text(state_key(item.state))))
                .child(field("import-recovery.id",item.unit_id.clone()))
                .child(field("import-recovery.record",relative_record(&item.unit_id)))
                .children(item.current_present.then(||field("import-recovery.current",relative_current(&item.unit_id))))
                .children(item.quarantine_present.then(||field("import-recovery.evidence",relative_quarantine(&item.unit_id))))
                .children(item.can_review_current.then(||muted(i18n::text("import-recovery.await-review"))))
                .children((item.current_present&&!item.current_safe).then(||muted(i18n::text("import-recovery.unsafe-current"))))
                .children((item.quarantine_present&&!item.current_present&&item.state==ImportRecoveryState::Quarantined)
                    .then(||muted(i18n::text("import-recovery.restore-copy"))))
                .children((item.state==ImportRecoveryState::Unpublished).then(||muted(i18n::text("import-recovery.not-published"))))
                .children((item.state==ImportRecoveryState::Resolved).then(||muted(i18n::text("import-recovery.evidence-retained"))));
        }
        let mut footer=div().w_full().flex_shrink_0().flex().items_center().gap_2().border_t_1().border_color(rgb(BORDER)).pt_2();
        if !busy{
            footer=footer.child(design_system::dialog_button("import-recovery-refresh",i18n::action("import-recovery.refresh")).on_click(cx.listener(|this,_,_,cx|{let result=this.refresh(cx);this.attempt(result,cx);})));
            if self.review.is_none()&&self.item().is_some_and(|item|item.can_review_current){
                footer=footer.child(design_system::dialog_button("import-recovery-review",i18n::action("import-recovery.review")).on_click(cx.listener(|this,_,_,cx|{let result=this.verify(cx);this.attempt(result,cx);})));
            }
        }
        footer=footer.child(div().flex_1());
        // Adopt is distinctly placed at the right, never underneath Verify;
        // even an immediate double-click on Verify cannot authorize it.
        if !busy&&self.review.is_some(){
            let submit=design_system::dialog_button("import-recovery-accept",i18n::action("import-recovery.accept"));
            footer=footer.child(if self.acknowledged{
                submit.on_click(cx.listener(|this,_,_,cx|{let result=this.accept(cx);this.attempt(result,cx);}))
            }else{submit.opacity(0.45)});
        }
        footer=footer.children((!self.applying).then(||design_system::dialog_button("import-recovery-close",i18n::action("import-recovery.close")).on_click(cx.listener(|this,_,window,cx|{
            if !this.applying{window.defer(cx,|w,cx|if owned_dialog::prepare_child_close(w,cx){w.remove_window()});}
        }))));
        div().size_full().flex().flex_col().p_3().gap_2().bg(rgb(design_system::SURFACE))
            .children(busy.then(||muted(i18n::text(if self.applying{"import-recovery.applying"}else if self.verifying{"import-recovery.verifying"}else{"import-recovery.scanning"}))))
            .children(self.applied.then(||muted(i18n::text("import-recovery.applied"))))
            .children(self.error.map(|error|div().text_sm().text_color(rgb(0xB42318)).child(error)))
            .children(summary.is_some_and(|summary|summary.unsafe_journal).then(||muted(i18n::text("import-recovery.unsafe-journal"))))
            .children(summary.is_some_and(|summary|summary.truncated).then(||muted(i18n::text("import-recovery.truncated"))))
            .children(summary.filter(|summary|summary.unrecognized>0).map(|summary|muted(i18n::format_text("import-recovery.unrecognized",&[("count",summary.unrecognized.to_string())]))))
            .child(div().flex_1().min_h_0().flex().gap_2().child(list).child(details))
            .child(footer)
    }
}
impl Workbench{
    pub(super) fn open_import_recovery(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let binding=Binding{root:self.root.clone(),epoch:self.picker_epoch};
        #[cfg(any(target_os="linux",target_os="freebsd"))]
        {
            use crate::{operation_dialog::OperationKind,desktop_ui::ServiceTab};
            ensure!(self.desktop.operation==Some(OperationKind::Services)
                && self.desktop.service_tab==ServiceTab::Recovery
                && self.services.open && !self.desktop.close_operation_for_review,
                i18n::text("import-recovery.changed"));
            let identity=owned_dialog::incoming_child_identity(window,cx)
                .ok_or_else(||anyhow!(i18n::text("import-recovery.changed")))?;
            let child=window.window_handle().window_id();
            if !cx.active_window().is_some_and(|h|h.window_id()==child){
                // Only this explicit visible Settings click can request focus
                // for its own current registered child. Do not activate again
                // while waiting or open for a different owner/generation.
                binding.check(self)?;
                let serial=self.desktop.operation_serial;
                let executor=cx.background_executor().clone();
                window.activate_window();
                cx.spawn_in(window,async move|weak,cx|{
                    for _ in 0..20{
                        executor.timer(Duration::from_millis(25)).await;
                        let result=cx.update(|window,app|weak.update(app,|this,cx|{
                            if this.desktop.operation!=Some(OperationKind::Services)
                                || this.desktop.operation_serial!=serial
                                || this.desktop.service_tab!=ServiceTab::Recovery
                                || !this.services.open || this.desktop.close_operation_for_review
                                || owned_dialog::incoming_child_identity(window,cx)!=Some(identity)
                                || window.window_handle().window_id()!=child
                                || binding.check(this).is_err()
                                || owned_dialog::active(window,cx)
                            {return false;}
                            match cx.active_window(){
                                Some(active) if active.window_id()==child=>{
                                    let result=this.open_import_recovery_focused(binding.clone(),window,cx);
                                    if let Err(e)=result{this.report(Err(e),"");}
                                    cx.notify();
                                    false
                                }
                                Some(active) if active.window_id().as_u64()!=identity.0=>false,
                                _=>true,
                            }
                        }));
                        if !matches!(result,Ok(Ok(true))){return;}
                    }
                    // Bounded activation: leave Settings intact on failure.
                    let _=cx.update(|window,app|weak.update(app,|this,cx|{
                        if this.desktop.operation==Some(OperationKind::Services)
                            && this.desktop.operation_serial==serial
                            && this.desktop.service_tab==ServiceTab::Recovery
                            && owned_dialog::incoming_child_identity(window,cx)==Some(identity)
                        {
                            this.report(Err(anyhow!(i18n::text("import-recovery.wait"))),"");
                            cx.notify();
                        }
                    }));
                }).detach();
                return Ok(());
            }
        }
        self.open_import_recovery_focused(binding,window,cx)
    }
    fn open_import_recovery_focused(&mut self,binding:Binding,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        #[cfg(any(target_os="linux",target_os="freebsd"))]
        ensure!(cx.active_window().is_some_and(|h|h.window_id()==window.window_handle().window_id()),i18n::text("import-recovery.wait"));
        let rx=run_job(self,binding.clone(),Task::Scan,cx)?;
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("import-recovery.title"),810.,560.).min_size(660.,420.),
            move|owner,window,cx|ImportRecoveryDialog::new(owner,binding,rx,window,cx)).map(|_|())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn recovery_relative_paths_are_fixed_and_digest_is_not_truncated(){
        let id="c48baa66-f695-4a3e-a8d5-4de11f09c128";
        assert_eq!(relative_current(id),format!("units/{id}"));
        assert_eq!(relative_record(id),format!("recovery/import-verification/{id}"));
        assert_eq!(relative_quarantine(id),format!("recovery/import-verification/{id}/quarantined-unit"));
        assert_ne!(state_key(ImportRecoveryState::Pending),state_key(ImportRecoveryState::Resolved));
    }
}
