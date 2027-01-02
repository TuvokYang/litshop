//! Private, owner-bound content-island command adapter for the existing
//! native reader/editor. No WebView host or RPC registers this surface yet.
//! A real native host must first retain the same physical owner window and
//! activate its actual document island. No fabricated web document, raw
//! path, direct library mutation or arbitrary file command is accepted.
use super::*;
use crate::{reader_tabs::{Cursor,Location},reader_comparison::{PaneId,PaneToken}};
use anyhow::{ensure,Result,Context as _};
use serde::{Deserialize,Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

mod presented;
pub(super) use presented::{NativePresentedReader,NativePresentedReaderRequest,NativePresentedReaderSnapshot,PreparedPresentedReaderOpen,AdmittedPresentedReaderOpen,strip_unpresented_inspector};

const MAX_WIRE:usize=2048;
const MAX_SAFE_REVISION:u64=9_007_199_254_740_991;
const MAX_DOCUMENT_CHOICES:usize=64;
fn canonical_uuid(value:&str)->Option<Uuid>{
    Uuid::parse_str(value).ok().filter(|id|!id.is_nil()&&id.get_version_num()==4&&id.to_string()==value)
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize)]
#[serde(rename_all="snake_case")]
enum ReaderKind{Pdf,Publication,Epub,Media,RichNote,EditableText}
fn attachment_kind(a:&litshop_core::Attachment)->Option<ReaderKind>{
    if crate::reader_view_memory::pdf_candidate(a){Some(ReaderKind::Pdf)}
    else if crate::html_attachment::is_html(&a.media_type,&a.file_name)||crate::publication_ui::is_markdown(&a.media_type,&a.file_name){Some(ReaderKind::Publication)}
    else if a.media_type=="application/epub+zip"||a.file_name.to_ascii_lowercase().ends_with(".epub"){Some(ReaderKind::Epub)}
    else{None}
}
fn location_kind(location:&Location)->ReaderKind{match location.cursor{
    Cursor::Pdf{..}=>ReaderKind::Pdf,Cursor::Publication{epub:false,..}=>ReaderKind::Publication,
    Cursor::Publication{epub:true,..}=>ReaderKind::Epub,Cursor::Media{..}=>ReaderKind::Media,
}}
/// Host-only exact immutable source witness. This includes the selected
/// attachment and its offline resource commitments, not a path on the wire.
/// Background native loader verifies it again inside the actual library job.
#[derive(Clone,PartialEq,Eq)]
pub(super) struct ReaderSourceWitness{
    unit:String,unit_revision:u64,attachment:litshop_core::Attachment,delta:Option<litshop_core::Delta>,
}
impl ReaderSourceWitness{
    fn capture(m:&UnitManifest,location:&Location)->Result<Self>{
        ensure!(!m.deleted&&m.id==location.unit,"Native reader unit changed");
        let mut attachments=m.attachments.iter().filter(|a|a.id==location.attachment&&a.version==location.version);
        let attachment=attachments.next().context("Native reader attachment version changed")?;
        ensure!(attachments.next().is_none(),"Native reader attachment identity ambiguous");
        ensure!(attachment_kind(attachment)==Some(location_kind(location)),"Native reader type unavailable");
        let delta=match &location.cursor{
            Cursor::Pdf{delta:Some(id),..}=>{
                let mut deltas=m.deltas.iter().filter(|d|&d.id==id&&d.attachment_id==attachment.id&&d.attachment_version==attachment.version);
                let expected=deltas.next().context("Native reader display revision changed")?;
                ensure!(deltas.next().is_none(),"Native reader display identity ambiguous");Some(expected.clone())
            },
            _=>None,
        };
        Ok(Self{unit:m.id.clone(),unit_revision:m.revision,attachment:attachment.clone(),delta})
    }
    pub(super) fn verify(&self,m:&UnitManifest,a:&litshop_core::Attachment,delta:Option<&str>)->Result<()>{
        ensure!(!m.deleted&&m.id==self.unit&&m.revision==self.unit_revision&&*a==self.attachment
            &&m.attachments.iter().any(|current|current==a),"Native reader source changed");
        match (&self.delta,delta){
            (None,None)=>{},
            (Some(expected),Some(id))=>ensure!(expected.id==id&&m.deltas.iter().any(|d|d==expected
                &&d.attachment_id==a.id&&d.attachment_version==a.version),"Native reader PDF display revision changed"),
            _=>anyhow::bail!("Native reader display source changed"),
        }
        Ok(())
    }
    pub(super) fn verify_location(&self,m:&UnitManifest,location:&Location)->Result<()>{
        let fresh=Self::capture(m,location)?;
        ensure!(fresh==*self,"Native reader source or unit revision changed");Ok(())
    }
}
fn initial_location(m:&UnitManifest,a:&litshop_core::Attachment)->Option<Location>{
    let cursor=match attachment_kind(a)?{
        ReaderKind::Pdf=>Cursor::Pdf{delta:None,page:1,zoom:100,fit:true,offset_milli:0},
        ReaderKind::Publication=>Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None},
        ReaderKind::Epub=>Cursor::Publication{epub:true,streamed:false,chapter:1,offset:0,fragment:None},
        _=>return None,
    };
    Some(Location{unit:m.id.clone(),attachment:a.id.clone(),version:a.version,title:a.file_name.clone(),cursor})
}
#[derive(Clone)]
struct NoteWitness{unit:String,revision:u64,note:litshop_core::Note}
impl NoteWitness{
    fn capture(m:&UnitManifest,note:&litshop_core::Note)->Option<Self>{
        // Evidence and reader-assistant records have their own native
        // inspector/review routes, not a generic rich editor admission.
        (!m.deleted&&note.document.is_some()&&note.evidence.is_none()&&note.reader_assistant.is_none())
            .then(||Self{unit:m.id.clone(),revision:m.revision,note:note.clone()})
    }
    fn verify(&self,m:&UnitManifest)->Result<()>{
        ensure!(!m.deleted&&m.id==self.unit&&m.revision==self.revision&&m.notes.iter().any(|n|n==&self.note),
            "Native reader note changed");Ok(())
    }
}

#[derive(Clone,Copy,Debug,Deserialize)]
#[serde(rename_all="snake_case")]
pub(super) enum ReaderHostCloseScope{This,Others,All,Left,Right}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
enum ReaderHostCommand{
    Open{target:String},
    Activate{tab:String},
    Close{tab:String,scope:ReaderHostCloseScope},
    PickEditableText,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReaderHostRequest{version:u8,owner:String,view_revision:u64,command:ReaderHostCommand}
impl ReaderHostRequest{
    pub(super) fn decode(bytes:&[u8])->Result<Self>{
        ensure!(!bytes.is_empty()&&bytes.len()<=MAX_WIRE,"Invalid native reader request");
        let value:Self=serde_json::from_slice(bytes).map_err(|_|anyhow!("Invalid native reader request"))?;
        ensure!(value.version==1&&canonical_uuid(&value.owner).is_some()&&(1..=MAX_SAFE_REVISION).contains(&value.view_revision),
            "Invalid native reader request");
        match &value.command{
            ReaderHostCommand::Open{target}=>ensure!(canonical_uuid(target).is_some(),"Invalid native reader target"),
            ReaderHostCommand::Activate{tab}|ReaderHostCommand::Close{tab,..}=>ensure!(canonical_uuid(tab).is_some(),"Invalid native reader tab"),
            ReaderHostCommand::PickEditableText=>{},
        }
        Ok(value)
    }
}
#[derive(Serialize)]
struct ReaderHostTab{handle:String,title:String,kind:ReaderKind,active:bool,dirty:bool,saving:bool,can_activate:bool,can_close:bool}
#[derive(Serialize)]
struct ReaderHostDocument{handle:String,title:String,kind:ReaderKind}
#[derive(Serialize)]
pub(super) struct ReaderHostSnapshot{
    version:u8,owner:String,view_revision:u64,available:bool,
    tabs:Vec<ReaderHostTab>,documents:Vec<ReaderHostDocument>,documents_truncated:bool,can_pick_editable_text:bool,
}
/// The exact selected literature row, not a guessed first attachment. The
/// native reader's device-local saved view and verified fallback policy
/// choose the actual readable attachment only after physical takeover.
#[derive(Clone)]
struct DefaultReferenceWitness{unit:String,revision:u64,attachments:Vec<litshop_core::Attachment>,deltas:Vec<litshop_core::Delta>}
impl DefaultReferenceWitness{
    fn capture(m:&UnitManifest)->Self{
        Self{unit:m.id.clone(),revision:m.revision,attachments:m.attachments.clone(),deltas:m.deltas.clone()}
    }
    fn verify(&self,m:&UnitManifest)->Result<()>{
        ensure!(!m.deleted&&m.id==self.unit&&m.revision==self.revision
            &&m.attachments==self.attachments&&m.deltas==self.deltas,"Native literature reference changed");
        Ok(())
    }
}
#[derive(Clone)]
enum Target{
    Reference(DefaultReferenceWitness),
    Document{location:Location,witness:ReaderSourceWitness},
    Note(NoteWitness),
    Tab{location:Location,witness:Option<ReaderSourceWitness>},
    Editable{stamp:Uuid},
}
#[derive(Clone,PartialEq,Eq)]
struct ReaderState{
    tabs_generation:u64,order:Vec<String>,active:Option<String>,selected:Option<(String,u64)>,
    editor:Option<(Uuid,bool,bool,bool)>,picker_epoch:u64,
    comparison:Option<(PaneId,Option<PaneToken>,Option<PaneToken>)>,
    media_or_reader_loading:bool,editable_pending:bool,picker_active:bool,draft_blocked:bool,owner_blocked:bool,
}
impl ReaderState{
    fn observe(w:&Workbench,window:&Window,cx:&Context<Workbench>)->Self{
        // Match existing native draft gate without invoking it on a mere
        // snapshot (guard_switch also clears unrelated editing targets).
        let draft_blocked=!w.note_input.read(cx).value().trim().is_empty()
            ||!w.annotation_input.read(cx).value().trim().is_empty()
            ||!w.reader_comment_input.read(cx).value().trim().is_empty()
            ||w.metadata_editor.is_some()||w.records.active()||w.plugin_run_review.is_some()
            ||w.plugin_menu_review.is_some()||(w.rich_note.is_some()&&w.rich_visible)||w.ocr_editing;
        let comparison=w.comparison_open().then(||(w.comparison.active(),
            w.comparison.view(PaneId::Left).map(|v|v.token()),w.comparison.view(PaneId::Right).map(|v|v.token())));
        let editor=w.editable_text.stamp().map(|id|(id,w.editable_text.active(),w.editable_text.dirty(cx),w.editable_text.saving()));
        let owner_blocked=w.mode!=WorkbenchMode::Library||w.profiles.superseded_target().is_some()||w.profiles.transfer_active()
            ||w.pending_native_review()||crate::owned_dialog::active(window,cx)||w.lib().is_err();
        Self{tabs_generation:w.tabs.host_generation(),order:w.tabs.items.iter().map(Location::key).collect(),
            active:w.tabs.active.clone(),selected:w.item.as_ref().filter(|m|w.selected.as_deref()==Some(m.id.as_str())).map(|m|(m.id.clone(),m.revision)),
            editor,picker_epoch:w.picker_epoch,comparison,
            media_or_reader_loading:w.job.is_some()||w.tabs.pending_location.is_some()||w.comparison.any_loading(),
            editable_pending:w.editable_text.host_pending(),picker_active:crate::file_picker::active(window),
            draft_blocked,owner_blocked}
    }
    fn available(&self)->bool{!self.owner_blocked&&!self.media_or_reader_loading&&!self.editable_pending&&!self.picker_active&&!self.draft_blocked&&self.tabs_generation!=u64::MAX}
    fn dirty(&self)->bool{self.editor.is_some_and(|(_,_,dirty,_)|dirty)}
    fn saving(&self)->bool{self.editor.is_some_and(|(_,_,_,saving)|saving)}
}
struct HeldSnapshot{revision:u64,state:ReaderState,targets:BTreeMap<Uuid,Target>}
struct Ledger{owner:Uuid,revision:u64,held:Option<HeldSnapshot>,aliases:BTreeMap<String,Uuid>}
impl Ledger{
    fn new()->Self{Self{owner:Uuid::new_v4(),revision:0,held:None,aliases:BTreeMap::new()}}
    fn alias(&self,next:&mut BTreeMap<String,Uuid>,key:String)->Uuid{
        let id=self.aliases.get(&key).copied().unwrap_or_else(Uuid::new_v4);
        next.insert(key,id);id
    }
    fn publish(&mut self,state:ReaderState,targets:BTreeMap<Uuid,Target>,aliases:BTreeMap<String,Uuid>)->Result<u64>{
        ensure!(self.revision<MAX_SAFE_REVISION,"Native reader view exhausted");
        self.revision+=1;self.aliases=aliases;
        self.held=Some(HeldSnapshot{revision:self.revision,state,targets});Ok(self.revision)
    }
    fn take(&mut self,request:&ReaderHostRequest,live:&ReaderState)->Result<HeldSnapshot>{
        ensure!(canonical_uuid(&request.owner)==Some(self.owner)&&self.held.as_ref().is_some_and(|s|s.revision==request.view_revision),
            "Native reader view expired");
        // One reviewed snapshot can admit at most one action. Even a wrong
        // alias, blocked draft or stale native state does not keep it alive.
        let held=self.held.take().expect("checked held snapshot");
        ensure!(held.state==*live&&live.available(),"Native reader owner or document state changed");Ok(held)
    }
}

/// Admission only; no async viewer/picker result is guessed. The shell must
/// obtain a fresh observed snapshot for actual active tab/dirty/ready state.
#[derive(Debug,Eq,PartialEq,Serialize)]
#[serde(rename_all="snake_case")]
pub(super) enum ReaderHostOutcome{Admitted,OwnerActionRequired,Blocked,StateChanged,Unavailable}
/// Non-serializable owner/window/root binding. No public bridge, JS IPC or
/// read-host route is installed by merely defining this adapter.
#[allow(dead_code)]
pub(super) struct NativeReaderHost{
    entity:gpui::EntityId,window:u64,root:PathBuf,library_epoch:Arc<()>,ledger:Ledger,
}
#[allow(dead_code)]
impl NativeReaderHost{
    /// Future native host may instantiate only on the actual attached
    /// Workbench context after native document region ownership is acquired.
    pub(super) fn attach(w:&Workbench,window:&Window,cx:&Context<Workbench>)->Result<Self>{
        w.lib()?;
        Ok(Self{entity:cx.entity_id(),window:window.window_handle().window_id().as_u64(),root:w.root.clone(),
            library_epoch:w.library_open_epoch.clone(),ledger:Ledger::new()})
    }
    fn verify_owner(&self,w:&Workbench,window:&Window,cx:&Context<Workbench>)->Result<()>{
        ensure!(self.entity==cx.entity_id()&&self.window==window.window_handle().window_id().as_u64()&&self.root==w.root
            &&Arc::ptr_eq(&self.library_epoch,&w.library_open_epoch),"Native reader owner retired");
        Ok(())
    }
    pub(super) fn snapshot(&mut self,w:&Workbench,window:&Window,cx:&Context<Workbench>)->Result<ReaderHostSnapshot>{
        self.verify_owner(w,window,cx)?;
        let state=ReaderState::observe(w,window,cx);let available=state.available();
        let mut targets=BTreeMap::new();let mut aliases=BTreeMap::new();let mut tabs=vec![];let mut documents=vec![];
        let lib=w.lib().ok();
        // At most 32 existing native tabs. Only bounded manifest reads,
        // once per unit, never PDF/HTML bytes or a guessed source path.
        let mut units=BTreeMap::<String,Option<UnitManifest>>::new();
        let visual_key=if w.comparison_open(){w.comparison.focused_tab_key()}else{w.tabs.active.clone()};
        for location in &w.tabs.items{
            let witness=if available{
                units.entry(location.unit.clone()).or_insert_with(||lib.and_then(|l|l.load(&location.unit).ok()))
                    .as_ref().and_then(|m|ReaderSourceWitness::capture(m,location).ok())
            }else{None};
            let key=location.key();let id=self.ledger.alias(&mut aliases,format!("tab:{key}"));
            let can_activate=available&&witness.is_some()&&(!w.comparison_open()||crate::reader_comparison::supports(location)||location_kind(location)==ReaderKind::Epub);
            tabs.push(ReaderHostTab{handle:id.to_string(),title:display_untrusted(&location.title,120),kind:location_kind(location),
                active:!w.editable_text.active()&&visual_key.as_deref()==Some(key.as_str()),dirty:false,saving:false,can_activate,can_close:available});
            targets.insert(id,Target::Tab{location:location.clone(),witness});
        }
        if let Some(stamp)=w.editable_text.stamp(){
            let id=self.ledger.alias(&mut aliases,format!("editor:{stamp}"));
            tabs.push(ReaderHostTab{handle:id.to_string(),title:display_untrusted(&w.editable_text.title().unwrap_or_default(),120),
                kind:ReaderKind::EditableText,active:w.editable_text.active(),dirty:state.dirty(),saving:state.saving(),
                can_activate:available,can_close:available&&!state.saving()});
            targets.insert(id,Target::Editable{stamp});
        }
        let mut documents_truncated=false;
        if available{
            if let (Some(lib),Some((unit,revision)))=(lib,state.selected.as_ref()){
                if let Ok(m)=lib.load(unit){
                    if !m.deleted&&m.revision==*revision{
                        for a in &m.attachments{
                            let Some(location)=initial_location(&m,a)else{continue};
                            if documents.len()==MAX_DOCUMENT_CHOICES{documents_truncated=true;break}
                            let Ok(witness)=ReaderSourceWitness::capture(&m,&location)else{continue};
                            let id=self.ledger.alias(&mut aliases,format!("open:{}:{}",m.revision,location.key()));
                            documents.push(ReaderHostDocument{handle:id.to_string(),title:display_untrusted(&a.file_name,120),kind:location_kind(&location)});
                            targets.insert(id,Target::Document{location,witness});
                        }
                        if w.rich_note.is_none(){
                            for note in &m.notes{
                                let Some(witness)=NoteWitness::capture(&m,note)else{continue};
                                if documents.len()==MAX_DOCUMENT_CHOICES{documents_truncated=true;break}
                                let id=self.ledger.alias(&mut aliases,format!("note:{}:{}:{}",m.id,m.revision,note.id));
                                documents.push(ReaderHostDocument{handle:id.to_string(),title:display_untrusted(&note.text,100),kind:ReaderKind::RichNote});
                                targets.insert(id,Target::Note(witness));
                            }
                        }
                    }
                }
            }
        }
        let can_pick_editable_text=available&&!state.dirty()&&!state.saving();
        let revision=self.ledger.publish(state,targets,aliases)?;
        Ok(ReaderHostSnapshot{version:1,owner:self.ledger.owner.to_string(),view_revision:revision,available,
            tabs,documents,documents_truncated,can_pick_editable_text})
    }
    fn navigate(w:&mut Workbench,location:Location,witness:ReaderSourceWitness,cx:&mut Context<Workbench>)->Result<()>{
        let m=w.lib()?.load(&location.unit)?;witness.verify_location(&m,&location)?;
        if w.comparison_open()&&w.tabs.contains_location(&location)&&crate::reader_comparison::supports(&location){
            ensure!(w.guard_switch(cx),"Native reader draft requires owner action");
            w.replace_focused_comparison(location,cx)
        }else{w.navigate_location_host_checked(location,witness,cx)}
    }
    pub(super) fn execute(&mut self,request:ReaderHostRequest,w:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>)->ReaderHostOutcome{
        if self.verify_owner(w,window,cx).is_err(){self.ledger.held=None;return ReaderHostOutcome::Unavailable;}
        if cx.active_window().is_none_or(|owner|owner.window_id()!=window.window_handle().window_id()){self.ledger.held=None;return ReaderHostOutcome::Unavailable;}
        let state=ReaderState::observe(w,window,cx);
        let Ok(held)=self.ledger.take(&request,&state)else{return ReaderHostOutcome::Unavailable};
        let find=|token:&str|canonical_uuid(token).and_then(|id|held.targets.get(&id)).cloned();
        let closing=matches!(&request.command,ReaderHostCommand::Close{..});
        let result=(||->Result<()>{
            match request.command{
                ReaderHostCommand::Open{target}=>match find(&target){
                    Some(Target::Document{location,witness})=>Self::navigate(w,location,witness,cx),
                    Some(Target::Note(witness))=>{
                        ensure!(w.guard_switch(cx)&&w.rich_note.is_none(),"Native note requires owner action");
                        let m=w.lib()?.load(&witness.unit)?;witness.verify(&m)?;
                        let note=witness.note.id.clone();
                        w.select_loaded(m)?;w.open_rich_note(Some(note),window,cx)
                    },
                    _=>anyhow::bail!("Native reader target unavailable"),
                },
                ReaderHostCommand::Activate{tab}=>match find(&tab){
                    Some(Target::Tab{location,witness:Some(witness)})=>{
                        ensure!(w.tabs.contains_location(&location),"Native reader tab changed");
                        if !w.comparison_open()&&w.tabs.active.as_deref()==Some(location.key().as_str())&&!w.editable_text.active(){return Ok(())}
                        Self::navigate(w,location,witness,cx)
                    },
                    Some(Target::Editable{stamp})=>{
                        ensure!(w.editable_text.stamp()==Some(stamp),"Native editor tab changed");
                        w.activate_editable_text(cx)
                    },
                    _=>anyhow::bail!("Native reader activation unavailable"),
                },
                ReaderHostCommand::Close{tab,scope}=>match find(&tab){
                    Some(Target::Tab{location,..})=>{
                        ensure!(w.tabs.contains_location(&location),"Native reader tab changed");
                        let witnesses=held.targets.values().filter_map(|target|match target{
                            Target::Tab{location,witness:Some(proof)}=>Some((location.key(),proof.clone())),_=>None}).collect();
                        w.close_reader_tabs_from_host(&location.key(),scope,&witnesses,cx)
                    },
                    Some(Target::Editable{stamp})=>{
                        ensure!(matches!(scope,ReaderHostCloseScope::This)&&w.editable_text.stamp()==Some(stamp),"Native editor close unavailable");
                        ensure!(w.request_close_editable_text(cx),"Native editor requires owner action");Ok(())
                    },
                    _=>anyhow::bail!("Native reader close unavailable"),
                },
                ReaderHostCommand::PickEditableText=>w.pick_editable_text(window,cx),
            }
        })();
        let after=ReaderState::observe(w,window,cx);
        // Only admission is reported. A native background job or picker
        // can still fail; never emit a fake completion or saved/closed tab.
        let outcome=match result{
            Ok(())=>if closing&&state.order==after.order&&state.editor==after.editor{
                if after.dirty()||after.saving(){ReaderHostOutcome::OwnerActionRequired}else{ReaderHostOutcome::Blocked}
            }else{ReaderHostOutcome::Admitted},
            Err(error)=>{
                // Existing native error presentation owns details. Only
                // fixed outcome crosses the future shell bridge.
                w.report(Err(error),"");
                if after.dirty()||after.saving(){ReaderHostOutcome::OwnerActionRequired}
                else if after!=state{ReaderHostOutcome::StateChanged}else{ReaderHostOutcome::Blocked}
            }
        };
        cx.notify();outcome
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn state()->ReaderState{ReaderState{tabs_generation:1,order:vec!["native-tab-a".into()],active:None,selected:None,editor:None,
        picker_epoch:0,comparison:None,media_or_reader_loading:false,editable_pending:false,picker_active:false,draft_blocked:false,owner_blocked:false}}
    fn request(owner:Uuid,revision:u64)->ReaderHostRequest{
        ReaderHostRequest{version:1,owner:owner.to_string(),view_revision:revision,command:ReaderHostCommand::PickEditableText}
    }
    #[test]
    fn exact_owner_revision_single_use_and_tab_aba_are_denied()->Result<()>{
        let mut ledger=Ledger::new();let s=state();let rev=ledger.publish(s.clone(),BTreeMap::new(),BTreeMap::new())?;
        assert!(ledger.take(&request(Uuid::new_v4(),rev),&s).is_err());
        assert!(ledger.take(&request(ledger.owner,rev+1),&s).is_err());
        let mut aba=s.clone();aba.tabs_generation+=2; // closed then reopened same ordered key
        assert!(ledger.take(&request(ledger.owner,rev),&aba).is_err());
        assert!(ledger.take(&request(ledger.owner,rev),&s).is_err());
        let rev=ledger.publish(s.clone(),BTreeMap::new(),BTreeMap::new())?;
        assert!(ledger.take(&request(ledger.owner,rev),&s).is_ok());
        assert!(ledger.take(&request(ledger.owner,rev),&s).is_err());Ok(())
    }
    #[test]
    fn dirty_pending_and_focus_state_changes_invalidate_owner_snapshot()->Result<()>{
        let mut ledger=Ledger::new();let s=state();
        let mut dirty=s.clone();dirty.editor=Some((Uuid::new_v4(),true,true,false));
        let mut saving=dirty.clone();saving.editor.as_mut().unwrap().3=true;
        let mut pending=s.clone();pending.media_or_reader_loading=true;
        let mut blocked=s.clone();blocked.owner_blocked=true;
        let mut draft=s.clone();draft.draft_blocked=true;
        let mut editor_open=s.clone();editor_open.editable_pending=true;
        let mut picker=s.clone();picker.picker_active=true;
        for changed in [dirty,saving,pending,blocked,draft,editor_open,picker]{
            let rev=ledger.publish(s.clone(),BTreeMap::new(),BTreeMap::new())?;
            assert!(ledger.take(&request(ledger.owner,rev),&changed).is_err());
        }
        Ok(())
    }
    #[test]
    fn closed_wire_has_no_paths_raw_document_ids_or_arbitrary_commands(){
        let owner=Uuid::new_v4();let target=Uuid::new_v4();
        let good=format!(r#"{{"version":1,"owner":"{owner}","view_revision":1,"command":{{"kind":"open","target":"{target}"}}}}"#);
        assert!(ReaderHostRequest::decode(good.as_bytes()).is_ok());
        for raw in [
            good.replace(&target.to_string(),"/tmp/fixture.pdf"),
            good.replace("open","run"),
            good.replace("\"target\":", "\"path\":"),
            good.replace("\"version\":1","\"version\":1,\"path\":\"C:/file\""),
            good.replace("\"view_revision\":1","\"view_revision\":0"),
            good.replace("\"view_revision\":1","\"view_revision\":9007199254740992"),
        ]{assert!(ReaderHostRequest::decode(raw.as_bytes()).is_err());}
        assert!(ReaderHostRequest::decode(&vec![b' ';MAX_WIRE+1]).is_err());
    }
    #[test]
    fn actual_library_source_witness_rejects_stale_revision_hash_and_unsupported_type()->Result<()>{
        let tmp=tempfile::tempdir()?;let mut lib=Library::open(tmp.path().join("library"))?;
        let unit=lib.create("Real host source fixture")?;
        let path=tmp.path().join("paper.md");std::fs::write(&path,b"# Real selected source\n")?;lib.add_attachment(&unit,&path)?;
        let m=lib.load(&unit)?;let a=&m.attachments[0];
        let location=initial_location(&m,a).context("document fixture unsupported")?;
        let witness=ReaderSourceWitness::capture(&m,&location)?;witness.verify_location(&m,&location)?;
        let mut changed=m.clone();changed.attachments[0].sha256="0".repeat(64);
        assert!(witness.verify_location(&changed,&location).is_err());
        let other=tmp.path().join("later.html");std::fs::write(&other,b"<p>later</p>")?;lib.add_attachment(&unit,&other)?;
        let latest=lib.load(&unit)?;assert!(witness.verify_location(&latest,&location).is_err());
        let fresh=ReaderSourceWitness::capture(&latest,&location)?;fresh.verify_location(&latest,&location)?;
        let mut unsupported=latest.attachments[0].clone();unsupported.media_type="audio/mpeg".into();unsupported.file_name="sound.mp3".into();
        assert!(initial_location(&latest,&unsupported).is_none());
        Ok(())
    }
}
