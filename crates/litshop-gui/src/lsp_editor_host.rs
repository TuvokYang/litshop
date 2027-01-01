//! Native ordinary-editor presentation bridge. Only an actual admitted
//! EditorWorker can create EditorPort; no fake launch/diagnostic adapter.
//! Keep server text out of gpui-component's Markdown diagnostic popovers.
use crate::lsp_editor_projection::{Bytes,CurrentProjection,Diagnostic,Frame,Position,Projection,Severity,Stamp,Update,Utf16Range};
use litshop_lsp::{editor_host::{DiagnosticDelivery,EditorPort,WorkerStatus},service::{DiagnosticStatus,EditorSeverity,EditorUpdate}};
use std::path::Path;
use uuid::Uuid;

#[derive(Default)]
struct NativeProjection{stamp:Option<Stamp>,projection:Option<Projection>,status:Option<DiagnosticStatus>}
impl NativeProjection{
    fn clear(&mut self){*self=Self::default();}
    fn apply(&mut self,delivery:DiagnosticDelivery,actual_text:&str)->bool{
        let frame=delivery.frame;
        let Ok(version)=u32::try_from(frame.stamp.version)else{return false};
        let stamp=Stamp{document_id:frame.stamp.document_id.to_string(),server_epoch:frame.stamp.server_epoch.to_string(),version,revision:frame.stamp.revision};
        let EditorUpdate::Diagnostics{items}=frame.update;
        if !matches!((&delivery.status,&items),(DiagnosticStatus::Observed,Some(_))|(DiagnosticStatus::Unavailable(_),None)){return false;}
        let items=items.map(|rows|rows.into_iter().map(|d|Diagnostic{
            range:Utf16Range{start:Position{line:d.range.start.line,character:d.range.start.character},end:Position{line:d.range.end.line,character:d.range.end.character}},
            bytes:Bytes{start:d.bytes.start,end:d.bytes.end},severity:d.severity.map(|s|match s{
                EditorSeverity::Error=>Severity::Error,EditorSeverity::Warning=>Severity::Warning,EditorSeverity::Info=>Severity::Info,EditorSeverity::Hint=>Severity::Hint,
            }),message:d.message,source:d.source,code:d.code,
        }).collect());
        let update=Frame{stamp:stamp.clone(),sequence:frame.sequence,update:Update::Diagnostics{items}};
        if self.stamp.as_ref()!=Some(&stamp){
            let Some(mut next)=Projection::new(stamp.clone(),actual_text)else{return false};
            if !next.apply(actual_text,update){return false;}
            self.stamp=Some(stamp);self.projection=Some(next);
        }else if !self.projection.as_mut().is_some_and(|v|v.apply(actual_text,update)){return false;}
        self.status=Some(delivery.status);true
    }
    fn view<'a>(&'a self,text:&str)->Option<CurrentProjection<'a>>{
        self.projection.as_ref()?.view(self.stamp.as_ref()?,text)
    }
}
pub(super) struct NativeEditorLsp{port:EditorPort,projection:NativeProjection}
impl NativeEditorLsp{
    pub(super) fn attach(port:EditorPort,id:Uuid,path:&Path,text:&str)->anyhow::Result<Self>{
        anyhow::ensure!(port.matches_owner(id,path,text),"Language service belongs to a different editor/source snapshot");
        Ok(Self{port,projection:NativeProjection::default()})
    }
    pub(super) fn key(&self)->Uuid{self.port.key()}
    pub(super) fn change(&mut self,text:String)->anyhow::Result<bool>{
        let changed=self.port.submit_text(text)?;
        if changed{self.projection.clear();}
        Ok(changed)
    }
    pub(super) fn active(&self)->bool{self.port.status()==WorkerStatus::Active}
    pub(super) fn update_pending(&self)->bool{self.port.update_pending()}
    pub(super) fn poll(&mut self,text:&str)->bool{
        let Some(delivery)=self.port.take_current(text)else{return false};
        let accepted=self.projection.apply(delivery,text);
        if !accepted{self.projection.clear();}
        true
    }
    /// Recheck actual text before painting. The worker itself has already
    /// verified its exact document identity/epoch/version/revision.
    pub(super) fn view<'a>(&'a self,text:&str)->Option<CurrentProjection<'a>>{
        if !self.active(){return None}
        self.projection.view(text)
    }
    pub(super) fn label(&self,text:&str)->String{
        use crate::i18n;
        match self.port.status(){
            WorkerStatus::Retired=>return i18n::compact("reader.lsp.stopped").into(),
            WorkerStatus::Closing=>return i18n::compact("reader.lsp.closing").into(),
            WorkerStatus::RetirementUncertain=>return i18n::compact("reader.lsp.uncertain").into(),
            WorkerStatus::Active=>{},
        }
        let Some(view)=self.view(text)else{return i18n::compact("reader.lsp.awaiting").into()};
        match self.projection.status{
            Some(DiagnosticStatus::Observed)=>if let Some(items)=view.diagnostics(){
                i18n::format_text("reader.lsp.diagnostics",&[("count",items.len().to_string())])
            }else{i18n::compact("reader.lsp.unavailable").into()},
            Some(DiagnosticStatus::Unavailable(_))=>i18n::compact("reader.lsp.unavailable").into(),
            _=>i18n::compact("reader.lsp.awaiting").into(),
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use litshop_lsp::{service::{EditorBytes,EditorDiagnostic,EditorFrame,EditorStamp},Range,Position as WirePosition,ProjectionUnavailable};
    #[test]
    fn actual_service_dto_retains_empty_vs_unavailable_and_rejects_wrong_text(){
        let stamp=EditorStamp{document_id:Uuid::new_v4(),server_epoch:Uuid::new_v4(),version:1,revision:1};
        let mut owner=NativeProjection::default();
        let row=EditorDiagnostic{range:Range{start:WirePosition{line:0,character:1},end:WirePosition{line:0,character:3}},
            bytes:EditorBytes{start:3,end:7},severity:Some(EditorSeverity::Warning),message:"warning".into(),source:None,code:None};
        let update=|sequence,items,status|DiagnosticDelivery{frame:EditorFrame{stamp:stamp.clone(),sequence,update:EditorUpdate::Diagnostics{items}},status};
        assert!(owner.apply(update(1,Some(vec![row]),DiagnosticStatus::Observed),"中😀"));
        assert_eq!(owner.view("中😀").unwrap().diagnostics().unwrap().len(),1);
        assert!(owner.view("甲😀").is_none()); // identical coordinate shape but different actual source
        assert!(owner.apply(update(2,None,DiagnosticStatus::Unavailable(ProjectionUnavailable::Unversioned)),"中😀"));
        assert!(owner.view("中😀").unwrap().diagnostics().is_none());
        assert!(!owner.apply(update(1,Some(vec![]),DiagnosticStatus::Observed),"中😀"));
        assert!(owner.apply(update(3,Some(vec![]),DiagnosticStatus::Observed),"中😀"));
        assert!(owner.view("中😀").unwrap().diagnostics().unwrap().is_empty());
        owner.clear();assert!(owner.view("中😀").is_none());
    }
}
