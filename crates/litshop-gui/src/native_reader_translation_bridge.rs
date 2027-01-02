//! Native host seam for the existing reader Translator (one-shot).
//! An actual mounted native selection may offer one opaque page action.
//! The page cannot specify text, path, source, role, language, profile,
//! whole-document upload, context budget or any approval. Consumption
//! only opens the existing native owned dialog; no provider starts here.
use super::{Workbench,WorkbenchMode};
use crate::reader_assistant_selection::{self,Selection};
use anyhow::{ensure,Context as _,Result};
use litshop_core::reader_assistant::ReaderAssistantKind;
use serde::Deserialize;
use serde_json::{Value,json};
use std::{path::{Path,PathBuf},sync::{Arc,Weak,atomic::{AtomicBool,Ordering}}};
use uuid::Uuid;

const MAX_INTENT_BYTES:usize=1024;

#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) enum NativeReaderSelectionView{
    Pdf{open_serial:u64,selection_token:u64,page:u32},
    Publication{view:Uuid,render_epoch:u64,page:u32,offset:usize,block:usize},
}
#[derive(Clone,PartialEq)]
pub(super) struct NativeReaderSelection{
    pub(super) view:NativeReaderSelectionView,
    pub(super) selection:Selection,
}
fn pdf_selection(r:&crate::reader::Reader)->Option<NativeReaderSelection>{
    if r.loading||r.region_loading||r.drag_start.is_some()||r.markup_pending||r.claim_region_mode{return None;}
    Some(NativeReaderSelection{
        view:NativeReaderSelectionView::Pdf{open_serial:r.open_serial,selection_token:r.selection_token,page:r.page},
        selection:reader_assistant_selection::pdf_selection(r)?,
    })
}
fn current_selection(owner:&Workbench)->Option<NativeReaderSelection>{
    // Retained readers under another route or comparison panes are not the
    // active ordinary selection. No reinterpretation of source-mode offsets,
    // editable unsaved text, EPUB or a hidden document.
    if owner.mode!=WorkbenchMode::Library||!owner.reader_in_center()||owner.comparison_open()
        ||owner.editable_text.active()||owner.media.is_some()||owner.profiles.superseded_target().is_some(){return None;}
    let current=if owner.pdf_reader_in_center(){pdf_selection(owner.reader.as_ref()?)}
        else if owner.reader.is_none(){owner.publication.as_ref()?.native_translation_selection()}
        else{None}?;
    (owner.reader_assistant_current_source().as_ref()==Some(&current.selection.source)).then_some(current)
}

/// The actual native PDF/publication selection controls hold this same exact
/// owner/view witness. It is never serialized and does not launch a worker
/// until the existing native dialog is opened by that control's click.
/// A clone shares its one-use flag, so a retained old rendered action cannot
/// open a second dialog even after the first modal has closed.
#[derive(Clone)]
pub(super) struct NativeReaderAssistantHandoff{
    root:PathBuf,owner:Weak<()>,selection:NativeReaderSelection,purpose:ReaderAssistantKind,live:Arc<AtomicBool>,
}
impl NativeReaderAssistantHandoff{
    fn bound(root:&Path,owner:&Arc<()>,selection:NativeReaderSelection,purpose:ReaderAssistantKind)->Self{
        Self{root:root.to_owned(),owner:Arc::downgrade(owner),selection,purpose,live:Arc::new(AtomicBool::new(true))}
    }
    /// Read the currently active exact native reader, without a filesystem
    /// or provider operation in the render path. Expected selection is the
    /// same typed selection from the PDF/publication button's render.
    pub(super) fn capture(owner:&Workbench,expected:&Selection,purpose:ReaderAssistantKind)->Option<Self>{
        let selection=current_selection(owner).filter(|actual|&actual.selection==expected)?;
        Some(Self::bound(&owner.root,&owner.library_open_epoch,selection,purpose))
    }
    fn take(&self,root:&Path,owner:&Arc<()>,current:Option<NativeReaderSelection>)->Option<Selection>{
        if !self.live.swap(false,Ordering::AcqRel)||root!=self.root||
            self.owner.upgrade().is_none_or(|value|!Arc::ptr_eq(&value,owner))||
            current.as_ref()!=Some(&self.selection){return None;}
        Some(self.selection.selection.clone())
    }
    /// Real GPUI owner click. Stale actions are ignored, not retried;
    /// an actual native dialog creation failure still reaches its Notify.
    pub(super) fn open(&self,owner:&mut Workbench,window:&mut gpui::Window,cx:&mut gpui::Context<Workbench>)->Result<bool>{
        if !window.is_window_active()||crate::owned_dialog::active(window,cx){
            self.live.store(false,Ordering::Release);return Ok(false);
        }
        let current=current_selection(owner);
        let Some(selection)=self.take(&owner.root,&owner.library_open_epoch,current)else{return Ok(false);};
        owner.open_reader_assistant(selection,self.purpose,window,cx)?;
        Ok(true)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent{
    version:u32,scope:String,epoch:String,selection:String,command:Command,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command{kind:CommandKind}
#[derive(Deserialize)]
#[serde(rename_all="kebab-case")]
enum CommandKind{OpenTranslation}
fn valid_scope(scope:&str)->bool{
    scope.len()==64&&scope.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))&&scope.bytes().any(|b|b!=b'0')
}
struct Offer{id:Uuid,current:NativeReaderSelection}
/// Only the native owner mounts this adapter. Scope/epoch are host-supplied;
/// the physical Arc witness and current exact selection never cross to JS.
/// Once the owner changes this adapter is permanently retired.
pub(super) struct NativeReaderTranslationBridge{
    root:PathBuf,owner:Weak<()>,scope:String,epoch:u64,
    offered:Option<Offer>,consumed:Option<NativeReaderSelection>,retired:bool,
}
impl NativeReaderTranslationBridge{
    pub(super) fn new(owner:&Workbench,scope:String,epoch:u64)->Result<Self>{
        Self::bound(&owner.root,&owner.library_open_epoch,scope,epoch)
    }
    fn bound(root:&Path,owner:&Arc<()>,scope:String,epoch:u64)->Result<Self>{
        ensure!(root.is_absolute()&&root.canonicalize()?==root&&valid_scope(&scope)&&epoch>0,"Invalid reader translation owner");
        Ok(Self{root:root.to_owned(),owner:Arc::downgrade(owner),scope,epoch,offered:None,consumed:None,retired:false})
    }
    pub(super) fn retire(&mut self){self.retired=true;self.offered=None;self.consumed=None;}
    fn check_owner(&mut self,root:&Path,owner:&Arc<()>)->Result<()>{
        if self.retired||self.root!=root||self.owner.upgrade().is_none_or(|v|!Arc::ptr_eq(&v,owner)){
            self.retire();anyhow::bail!("Reader translation owner changed");
        }
        Ok(())
    }
    /// Read-only snapshot for an existing native host capability. Even a
    /// visible selected passage is not automatically disclosed to WebView.
    pub(super) fn snapshot(&mut self,owner:&Workbench)->Result<Value>{
        self.check_owner(&owner.root,&owner.library_open_epoch)?;
        Ok(self.refresh(current_selection(owner)))
    }
    fn refresh(&mut self,current:Option<NativeReaderSelection>)->Value{
        if let Some(current)=current{
            if self.consumed.as_ref()==Some(&current){
                self.offered=None;
            }else{
                self.consumed=None;
                if self.offered.as_ref().is_none_or(|o|o.current!=current){
                    self.offered=Some(Offer{id:Uuid::new_v4(),current});
                }
            }
        }else{self.offered=None;self.consumed=None;}
        json!({"version":1,"scope":self.scope,"epoch":self.epoch.to_string(),
            "available":self.offered.is_some(),"selection":self.offered.as_ref().map(|v|v.id.to_string())})
    }
    fn consume(&mut self,root:&Path,owner:&Arc<()>,current:Option<NativeReaderSelection>,raw:&[u8])->Result<Selection>{
        self.check_owner(root,owner)?;
        ensure!(raw.len()<=MAX_INTENT_BYTES,"Reader translation intent too large");
        let intent:Intent=serde_json::from_slice(raw)?;
        ensure!(intent.version==1&&intent.scope==self.scope&&intent.epoch==self.epoch.to_string(),"Reader translation view changed");
        match intent.command.kind{CommandKind::OpenTranslation=>{}}
        let offered=self.offered.as_ref().context("No current reader translation selection")?;
        ensure!(offered.id.to_string()==intent.selection,"Reader translation selection changed");
        let offered=self.offered.take().unwrap();
        ensure!(current.as_ref()==Some(&offered.current),"Reader translation selection expired");
        let selection=offered.current.selection.clone();
        self.consumed=Some(offered.current);
        Ok(selection)
    }
    /// Native UI-thread explicit owner gesture only. This is not a generic
    /// private-read request, and a success is modal opening, NOT translation
    /// start/admission/completion. Existing native language/model controls,
    /// configuration and prompt reviews, cache, writer and one-shot worker
    /// retirement remain authoritative.
    pub(super) fn open_translation(&mut self,owner:&mut Workbench,window:&mut gpui::Window,cx:&mut gpui::Context<Workbench>,raw:&[u8])->Result<()>{
        self.check_owner(&owner.root,&owner.library_open_epoch)?;
        ensure!(window.is_window_active()&&!crate::owned_dialog::active(window,cx),"Reader translation owner surface unavailable");
        let current=current_selection(owner);
        let selection=self.consume(&owner.root,&owner.library_open_epoch,current.clone(),raw)?;
        // Same actual document owner and typed handoff as the native PDF
        // and publication selection controls. No second provider path.
        let current=current.filter(|actual|actual.selection==selection).context("Reader translation selection expired")?;
        let handoff=NativeReaderAssistantHandoff::bound(&owner.root,&owner.library_open_epoch,current,ReaderAssistantKind::Translation);
        ensure!(handoff.open(owner,window,cx)?,"Reader translation selection expired");
        Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::reader_assistant::{ReaderAssistantAnchor,ReaderAssistantSource,ReaderAssistantRect};
    fn fixture_selection(view:NativeReaderSelectionView)->Result<NativeReaderSelection>{
        let page=match view{NativeReaderSelectionView::Pdf{page,..}=>page,_=>1};
        let source=ReaderAssistantSource{unit_id:Uuid::new_v4().to_string(),
            attachment_id:Uuid::new_v4().to_string(),attachment_version:1,delta_id:None,sha256:"a".repeat(64)};
        let anchor=ReaderAssistantAnchor::Pdf{page,rects:vec![ReaderAssistantRect{x:0,y:0,width:100,height:100}]};
        Ok(NativeReaderSelection{view,selection:Selection::new(source,anchor,"Owner selected text".into())?})
    }
    fn intent(s:&Value)->Result<Vec<u8>>{Ok(serde_json::to_vec(&json!({"version":s["version"],"scope":s["scope"],"epoch":s["epoch"],"selection":s["selection"],"command":{"kind":"open-translation"}}))?)}
    #[test]fn native_reading_handoff_consumes_exact_root_owner_view_and_purpose_once()->Result<()>{
        let tmp=tempfile::tempdir()?;let root=tmp.path().canonicalize()?;let other=tmp.path().join("other");
        let owner=Arc::new(());let replacement=Arc::new(());
        let selection=fixture_selection(NativeReaderSelectionView::Pdf{open_serial:4,selection_token:1,page:1})?;
        let same_text_new_view=NativeReaderSelection{view:NativeReaderSelectionView::Pdf{open_serial:4,selection_token:2,page:1},selection:selection.selection.clone()};
        for purpose in [ReaderAssistantKind::Translation,ReaderAssistantKind::Conversation,ReaderAssistantKind::Summary]{
            let offer=NativeReaderAssistantHandoff::bound(&root,&owner,selection.clone(),purpose);
            assert!(offer.purpose==purpose);
            let retained=offer.clone();
            assert!(offer.take(&root,&owner,Some(selection.clone()))==Some(selection.selection.clone()));
            assert!(retained.take(&root,&owner,Some(selection.clone())).is_none());
            let wrong_root=NativeReaderAssistantHandoff::bound(&root,&owner,selection.clone(),purpose);
            assert!(wrong_root.take(&other,&owner,Some(selection.clone())).is_none());
            assert!(wrong_root.take(&root,&owner,Some(selection.clone())).is_none());
            let wrong_owner=NativeReaderAssistantHandoff::bound(&root,&owner,selection.clone(),purpose);
            assert!(wrong_owner.take(&root,&replacement,Some(selection.clone())).is_none());
            assert!(wrong_owner.take(&root,&owner,Some(selection.clone())).is_none());
            let stale=NativeReaderAssistantHandoff::bound(&root,&owner,selection.clone(),purpose);
            assert!(stale.take(&root,&owner,Some(same_text_new_view.clone())).is_none());
            assert!(stale.take(&root,&owner,Some(selection.clone())).is_none());
        }Ok(())
    }
    #[test]fn translation_intent_is_closed_and_contains_no_selection_or_provider_authority()->Result<()>{
        let tmp=tempfile::tempdir()?;let root=tmp.path().canonicalize()?;let owner=Arc::new(());
        let mut bridge=NativeReaderTranslationBridge::bound(&root,&owner,"a".repeat(64),7)?;
        let current=fixture_selection(NativeReaderSelectionView::Pdf{open_serial:1,selection_token:3,page:1})?;
        let view=bridge.refresh(Some(current.clone()));
        let encoded=serde_json::to_string(&view)?;
        assert!(view["available"]==true&&!encoded.contains("Owner selected text")&&!encoded.contains(&current.selection.source.unit_id));
        // The page can request exactly the modal, not choose a role/profile/
        // target language, submit/approve, upload or invent a source.
        for command in [
            json!({"kind":"open-translation","text":"injected"}),
            json!({"kind":"open-translation","source":{"path":"/private.pdf"}}),
            json!({"kind":"open-translation","targetLanguage":"en"}),
            json!({"kind":"open-translation","profile":"raw"}),
            json!({"kind":"approve"}),json!({"kind":"send"}),json!({"kind":"open-assistant"}),
            json!({"kind":"upload-pdf","whole":true}),
        ]{
            let mut raw:Value=serde_json::from_slice(&intent(&view)?)?;raw["command"]=command;
            assert!(bridge.consume(&root,&owner,Some(current.clone()),&serde_json::to_vec(&raw)?).is_err());
        }
        for (field,value) in [("scope",json!("b".repeat(64))),("epoch",json!("8")),("selection",json!(Uuid::new_v4().to_string()))]{
            let mut raw:Value=serde_json::from_slice(&intent(&view)?)?;raw[field]=value;
            assert!(bridge.consume(&root,&owner,Some(current.clone()),&serde_json::to_vec(&raw)?).is_err());
        }
        // A JSON Value would collapse duplicate keys before typed parsing.
        // The real raw-byte ingress must reject them, even if equal.
        let valid=String::from_utf8(intent(&view)?)?;
        for malformed in [
            valid.replace("\"kind\":\"open-translation\"","\"kind\":\"open-translation\",\"kind\":\"open-translation\""),
            valid.replace("\"command\":{","\"command\":{\"kind\":\"open-translation\"},\"command\":{"),
            valid.replace("\"version\":1","\"version\":1,\"version\":1"),
        ]{
            assert_ne!(malformed,valid);
            assert!(bridge.consume(&root,&owner,Some(current.clone()),malformed.as_bytes()).is_err());
        }
        assert!(bridge.consume(&root,&owner,Some(current.clone()),&intent(&view)?)?==current.selection);
        assert!(bridge.consume(&root,&owner,Some(current.clone()),&intent(&view)?).is_err());
        assert_eq!(bridge.refresh(Some(current))["available"],false);Ok(())
    }
    #[test]fn translation_offer_does_not_transfer_across_view_page_epoch_or_owner()->Result<()>{
        let tmp=tempfile::tempdir()?;let root=tmp.path().canonicalize()?;let owner=Arc::new(());
        let mut bridge=NativeReaderTranslationBridge::bound(&root,&owner,"a".repeat(64),8)?;
        let current=fixture_selection(NativeReaderSelectionView::Pdf{open_serial:1,selection_token:3,page:1})?;
        let view=bridge.refresh(Some(current.clone()));
        assert_eq!(bridge.refresh(Some(current.clone())),view);
        let mut changed=current.clone();
        changed.view=NativeReaderSelectionView::Pdf{open_serial:2,selection_token:3,page:1};
        assert!(bridge.consume(&root,&owner,Some(changed.clone()),&intent(&view)?).is_err());
        let next=bridge.refresh(Some(changed.clone()));
        assert_ne!(view["selection"],next["selection"]);
        changed.view=NativeReaderSelectionView::Pdf{open_serial:2,selection_token:4,page:1};
        assert!(bridge.consume(&root,&owner,Some(changed.clone()),&intent(&next)?).is_err());
        let next=bridge.refresh(Some(changed.clone()));
        changed.view=NativeReaderSelectionView::Pdf{open_serial:2,selection_token:4,page:2};
        assert!(bridge.consume(&root,&owner,Some(changed.clone()),&intent(&next)?).is_err());
        let next=bridge.refresh(Some(changed.clone()));
        changed.selection.text="Different selected text".into();
        assert!(bridge.consume(&root,&owner,Some(changed.clone()),&intent(&next)?).is_err());
        let next=bridge.refresh(Some(changed.clone()));let foreign=Arc::new(());
        assert!(bridge.consume(&root,&foreign,Some(changed.clone()),&intent(&next)?).is_err());
        assert!(bridge.consume(&root,&owner,Some(changed),&intent(&next)?).is_err());Ok(())
    }
}
