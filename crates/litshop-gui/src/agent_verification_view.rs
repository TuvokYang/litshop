//! Owner-only local provenance, bound to the current approved managed lease.
use super::*;
use litshop_plugins::research_verification::{ArtifactRole,ArtifactSelection,ArtifactEvidence,VerificationReview,VerificationReopenReview,ReceiptSelection,VerificationSummary};

enum Review { New(VerificationReview), Reopen(VerificationReopenReview) }
use litshop_plugins::acp_sessions::VerificationJob;
enum Work {
    New(VerificationJob<VerificationReview>),
    Reopen(VerificationJob<VerificationReopenReview>),
    Approve(VerificationJob<(VerificationSummary,String)>),
}
enum Completion { Review(Review), Approved((VerificationSummary,String)) }
impl Work {
    fn poll(&self)->std::result::Result<Result<Completion>,mpsc::TryRecvError>{
        match self {
            Self::New(j)=>j.try_recv().map(|r|r.map(|r|Completion::Review(Review::New(r)))),
            Self::Reopen(j)=>j.try_recv().map(|r|r.map(|r|Completion::Review(Review::Reopen(r)))),
            Self::Approve(j)=>j.try_recv().map(|r|r.map(Completion::Approved)),
        }
    }
}
pub(super) struct Panel {
    id:String, root:PathBuf, inputs:Entity<InputState>, outputs:Entity<InputState>,
    method:Entity<InputState>, receipt:Entity<InputState>, digest:Entity<InputState>,
    reopen:bool, review:Option<(ReviewToken,Review)>, result:Option<(VerificationSummary,String)>, work:Option<Work>,
}
fn selections(text:&str,role:ArtifactRole)->Result<Vec<ArtifactSelection>>{
    anyhow::ensure!(text.len()<=32*1025,"selection exceeds limit");
    text.lines().filter(|s|!s.is_empty()).map(|s|ArtifactSelection::new(s.to_owned(),role.clone())).collect()
}
fn role_key(role:&ArtifactRole)->&'static str{match role {ArtifactRole::Input=>"verification.input",ArtifactRole::Output=>"verification.output"}}
fn exact(value:&str)->Div{
    div().min_w_0().flex().flex_col().text_xs().children(approval_chunks(value).into_iter().map(|line|div().child(line)))
}
fn row(name:&'static str,value:&str)->Div {
    div().flex().flex_col().gap_1().child(muted(i18n::text(name))).child(exact(value))
}
fn artifact(path:Option<&str>,a:&ArtifactEvidence)->Div{
    div().flex().flex_col().gap_1().p_2().border_1().border_color(rgb(BORDER)).rounded_md()
        .child(div().flex().items_center().gap_2().child(ds::icon("document",MUTED,16.)).child(i18n::text(role_key(&a.role))).child(format!("{} B",a.bytes)))
        .children(path.map(exact)).child(exact(&a.sha256))
}
impl AgentWindow {
    pub(super) fn render_managed_root(&self,cx:&mut Context<Self>)->Div{
        let (_,field)=self.managed_root_form.as_ref().expect("managed root");
        div().flex().flex_col().flex_1().min_w_0().p_4().gap_3()
            .child(heading(i18n::text("agent.managed-root")))
            .child(muted(i18n::text("verification.absolute"))).child(Input::new(field))
            .child(div().flex().justify_end().gap_2()
                .child(ds::action("managed-root-cancel","close",i18n::action("verification.close"),true).on_click(cx.listener(|this,_,_,cx|{this.managed_root_form=None;cx.notify();})))
                .child(ds::action("managed-root-review","check",i18n::action("verification.preview"),true).on_click(cx.listener(|this,_,_,cx|{let r=this.prepare_managed_root(cx);this.report(r,cx);})) ))
    }

    pub(super) fn verification_button(&self,c:&Conversation,cx:&mut Context<Self>)->Option<gpui::AnyElement>{
        (c.connected&&!c.busy&&self.manager.status(&c.id).is_some_and(|s|s.phase==SessionPhase::Ready&&s.binding.managed.is_some()))
            .then(||ds::chat_action("agent-verification","shield",i18n::action("verification.title"),true)
                .on_click(cx.listener(|this,_,window,cx|{let r=this.open_verification(window,cx);this.report(r,cx);})).into_any_element())
    }
    fn open_verification(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()> {
        let root=self.manager.managed_verification_path(&self.active)?;
        self.verification=Some(Panel{id:self.active.clone(),root,
            inputs:input(window,cx,3,""),outputs:input(window,cx,3,""),method:input(window,cx,1,""),
            receipt:input(window,cx,1,""),digest:input(window,cx,1,""),reopen:false,review:None,result:None,work:None});
        Ok(())
    }
    fn prepare_verification(&mut self,cx:&Context<Self>)->Result<()>{
        let panel=self.verification.as_mut().context("verification closed")?;
        anyhow::ensure!(panel.id==self.active,"verification conversation changed");
        anyhow::ensure!(panel.work.is_none(),"verification in progress");
        panel.review=None;panel.result=None;
        let review=if panel.reopen {
            Work::Reopen(self.manager.prepare_verification_reopen_job(&panel.id,ReceiptSelection::new(panel.receipt.read(cx).value().to_string(),panel.digest.read(cx).value().to_string())?)?)
        } else {
            let mut files=selections(&panel.inputs.read(cx).value(),ArtifactRole::Input)?;
            files.extend(selections(&panel.outputs.read(cx).value(),ArtifactRole::Output)?);
            Work::New(self.manager.prepare_verification_job(&panel.id,files,panel.method.read(cx).value().to_string())?)
        };
        panel.work=Some(review);Ok(())
    }
    fn approve_verification(&mut self,token:&ReviewToken)->Result<()>{
        let panel=self.verification.as_mut().context("verification closed")?;
        anyhow::ensure!(panel.id==self.active&&panel.review.as_ref().is_some_and(|(t,_)|same_review(t,token)),"stale verification review");
        let (_,review)=panel.review.take().unwrap();
        panel.work=Some(Work::Approve(match review {
            Review::New(r)=>self.manager.approve_verification_job(&panel.id,r,true)?,
            Review::Reopen(r)=>self.manager.approve_verification_reopen_job(&panel.id,r,true)?,
        }));
        Ok(())
    }
    pub(super) fn poll_verification(&mut self)->bool{
        let Some(p)=self.verification.as_mut()else{return false};
        if p.id!=self.active||!self.manager.status(&p.id).is_some_and(|s|s.phase==SessionPhase::Ready&&s.binding.managed.is_some()){
            self.verification=None;return true;
        }
        let Some(work)=p.work.as_ref()else{return false};
        let result=match work.poll(){
            Ok(r)=>r,
            Err(mpsc::TryRecvError::Empty)=>return false,
            Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("verification worker unavailable")),
        };
        p.work=None;
        match result{
            Ok(Completion::Review(r))=>{p.review=Some((Arc::new(()),r));self.error=None;},
            Ok(Completion::Approved(r))=>{p.result=Some(r);self.error=None;},
            Err(e)=>self.error=Some(format!("{e:#}")),
        }
        true
    }
    pub(super) fn render_verification(&self,cx:&mut Context<Self>)->Div{
        let p=self.verification.as_ref().expect("panel");
        let mut content=div().id("verification-content").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_3().p_3();
        content=content.child(row("verification.workspace",&super::agent_review_view::path_review_text(&p.root.to_string_lossy())));
        let mut foot=div().flex().justify_end().gap_2().p_3().border_t_1().border_color(rgb(BORDER));
        if let Some(work)=&p.work{
            let approving=matches!(work,Work::Approve(_));
            content=content.child(div().flex().items_center().gap_2()
                .child(ds::icon("clock",MUTED,16.)).child(heading(i18n::text(if approving{"verification.saving"}else{"verification.checking"}))));
            if !approving {
                foot=foot.child(ds::action("verification-cancel","close",i18n::action("agent.deny"),true).on_click(cx.listener(|this,_,_,cx|{if let Some(p)=this.verification.as_mut(){p.work=None;}cx.notify();})));
            }
        }else if let Some((token,review))=&p.review{
            let token=token.clone();
            let (method,items):(String,Vec<_>)=match review{
                Review::New(v)=>(v.method_for_local_review().into(),v.local_paths().map(|(p,a)|(p.to_owned(),a)).collect()),
                Review::Reopen(v)=>(v.method_for_local_review().into(),v.local_paths().map(|(p,a)|(p.to_owned(),a)).collect()),
            };
            if let Review::Reopen(v)=review{content=content.child(row("verification.receipt",v.receipt_id())).child(row("verification.digest",v.receipt_sha256()));}
            content=content.child(row("verification.method",&method)).children(items.iter().map(|(p,a)|artifact(Some(p),a))).child(muted(i18n::text("verification.warning")));
            foot=foot.child(ds::action("verification-deny","close",i18n::action("agent.deny"),true).on_click(cx.listener(|this,_,_,cx|{if let Some(p)=this.verification.as_mut(){p.review=None;}cx.notify();})))
                .child(ds::action("verification-approve","check",i18n::action("verification.approve"),true).on_click(cx.listener(move|this,_,_,cx|{let r=this.approve_verification(&token);this.report(r,cx);})));
        }else if let Some((result,digest))=&p.result{
            let copy=format!("{}\n{}",result.receipt_id,digest);
            content=content.child(heading(i18n::text(if result.status=="owner_reverified_artifact_hashes"{"verification.reverified"}else{"verification.committed"})))
                .child(row("verification.receipt",&result.receipt_id)).child(row("verification.digest",digest))
                .children(result.artifacts.iter().map(|a|artifact(None,a))).child(muted(i18n::text("verification.warning")));
            foot=foot.child(ds::action("verification-copy","copy",i18n::action("verification.copy"),true).on_click(cx.listener(move|_,_,_,cx|cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone())))))
                .child(ds::action("verification-back","chevron-left",i18n::action("verification.back"),true).on_click(cx.listener(|this,_,_,cx|{if let Some(p)=this.verification.as_mut(){p.result=None;}cx.notify();})));
        }else{
            content=content.child(div().flex().gap_2()
                .child(ds::action("verification-create-tab","add",{let mut a=i18n::action("verification.create");a.selected=!p.reopen;a},true).on_click(cx.listener(|this,_,_,cx|{if let Some(p)=this.verification.as_mut(){p.reopen=false;}cx.notify();})))
                .child(ds::action("verification-reopen-tab","history",{let mut a=i18n::action("verification.reopen");a.selected=p.reopen;a},true).on_click(cx.listener(|this,_,_,cx|{if let Some(p)=this.verification.as_mut(){p.reopen=true;}cx.notify();}))));

            if p.reopen{
                content=content.child(heading(i18n::text("verification.reopen"))).child(muted(i18n::text("verification.receipt"))).child(Input::new(&p.receipt)).child(muted(i18n::text("verification.digest"))).child(Input::new(&p.digest));
            }else{
                content=content.child(heading(i18n::text("verification.create"))).child(muted(i18n::text("verification.input"))).child(Input::new(&p.inputs)).child(muted(i18n::text("verification.output"))).child(Input::new(&p.outputs)).child(muted(i18n::text("verification.paths"))).child(muted(i18n::text("verification.method"))).child(Input::new(&p.method));
            }
            foot=foot.child(ds::action("verification-prepare","search",i18n::action("verification.preview"),true).on_click(cx.listener(|this,_,_,cx|{let r=this.prepare_verification(cx);this.report(r,cx);})));
        }
        div().flex_1().min_w_0().min_h_0().flex().flex_col()
            .child(div().h(px(52.)).flex_shrink_0().px_3().flex().items_center().gap_2().border_b_1().border_color(rgb(BORDER))
                .child(heading(i18n::text("verification.title"))).child(div().flex_1())
                .child(ds::chat_action("verification-close","close",i18n::action("verification.close"),!matches!(p.work,Some(Work::Approve(_)))).on_click(cx.listener(|this,_,_,cx|{if this.verification.as_ref().is_some_and(|p|!matches!(p.work,Some(Work::Approve(_)))){this.verification=None;cx.notify();}}))))
            .child(content).child(foot)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_selections_preserve_exact_names_and_deny_traversal(){
        let result=selections("dir/file name\nfile  ",ArtifactRole::Output).unwrap();
        assert_eq!(result.len(),2);assert_eq!(result[1].relative_path(),"file  ");
        assert!(selections("../escape",ArtifactRole::Input).is_err());
        assert!(selections("/absolute",ArtifactRole::Input).is_err());
    }
}
