//! Exact bridge from the native serial read dispatcher's selected literature
//! row to native reader admission. Not registered with a shell/IPC route.
//! No dependence on Workbench.item: that may be an unrelated native row.
use super::*;
use litshop_rpc::native_webview_library::{NativeLibrarySelectionReceipt,AdmittedNativeLibrarySelection};

#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct NativePresentedReaderSnapshot{
    owner:String,view_revision:u64,item_id:String,item_revision:String,
    choices:Vec<ReaderHostDocument>,truncated:bool,
    #[serde(skip_serializing_if="Option::is_none")]default_handle:Option<String>,
}
#[derive(Clone,Copy,Deserialize)]
#[serde(rename_all="snake_case")]
enum OpenKind{OpenNativeDocument}
/// Closed, flat owner intent matching the shared LibraryView command. Unit
/// ID is the exact already-presented row, not a raw attachment identifier.
#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct NativePresentedReaderRequest{
    kind:OpenKind,item_id:String,expected_revision:String,reader_owner:String,reader_view_revision:u64,target:String,
}
impl NativePresentedReaderRequest{
    pub(crate) fn decode(bytes:&[u8])->Result<Self>{
        ensure!(!bytes.is_empty()&&bytes.len()<=MAX_WIRE,"Invalid native attachment intent");
        let request:Self=serde_json::from_slice(bytes).map_err(|_|anyhow!("Invalid native attachment intent"))?;
        ensure!(matches!(request.kind,OpenKind::OpenNativeDocument)
            &&Uuid::parse_str(&request.item_id).is_ok_and(|id|!id.is_nil()&&id.to_string()==request.item_id)
            &&request.expected_revision.parse::<u64>().is_ok_and(|n|n>0&&n.to_string()==request.expected_revision)
            &&canonical_uuid(&request.reader_owner).is_some()&&canonical_uuid(&request.target).is_some()
            &&(1..=MAX_SAFE_REVISION).contains(&request.reader_view_revision),"Invalid native attachment intent");
        Ok(request)
    }
}
fn selected_manifest(lib:&Library,receipt:&NativeLibrarySelectionReceipt)->Result<UnitManifest>{
    receipt.verify_current(lib.root())?;
    let m=lib.load(receipt.item_id())?;
    ensure!(!m.deleted&&m.id==receipt.item_id()&&m.revision==receipt.item_revision()
        &&m.attachments.len()==receipt.attachment_count() as usize,"Presented library source changed");
    receipt.verify_current(lib.root())?;Ok(m)
}
fn safe_label(label:&str)->bool{
    !label.trim().is_empty()&&label!="."&&label!=".."&&!label.contains(['/','\\'])
        &&!label.chars().any(char::is_control)&&label.len()<=512
}
fn document_choices(manifest:&UnitManifest)->(Vec<(Location,ReaderSourceWitness)>,bool){
    let mut targets=vec![];let mut truncated=false;
    for attachment in &manifest.attachments{
        let Some(location)=initial_location(manifest,attachment)else{continue};
        let Ok(witness)=ReaderSourceWitness::capture(manifest,&location)else{continue};
        if !safe_label(&display_untrusted(&location.title,120)){continue}
        if targets.len()==MAX_DOCUMENT_CHOICES{truncated=true;break}
        targets.push((location,witness));
    }
    (targets,truncated)
}
#[cfg(test)]
fn exact_projection(lib:&Library,receipt:&NativeLibrarySelectionReceipt)->Result<(Vec<(Location,ReaderSourceWitness)>,bool)>{
    let m=selected_manifest(lib,receipt)?;
    Ok(document_choices(&m))
}
/// Ordinary plain/rich notes use the existing native editor. Evidence and
/// reader-assistant notes have dedicated specialized paths and are not
/// admitted through a generic note editor target.
fn presented_note_targets(m:&UnitManifest)->impl Iterator<Item=(String,NoteWitness)>+'_{
    m.notes.iter().filter(|n|n.evidence.is_none()&&n.reader_assistant.is_none()).map(|note|{
        let heading=note.text.lines().find(|s|!s.trim().is_empty()).unwrap_or("Note");
        let bounded: String=heading.chars().take(120).collect();
        let label=display_untrusted(&bounded.replace(['/','\\']," "),100);
        let label=if safe_label(&label){label}else{"Note".into()};
        (label,NoteWitness{unit:m.id.clone(),revision:m.revision,note:note.clone()})
    })
}
/// Uniform guard of all target variants both before and after the physical
/// one-use takeover. No wire value can identify an actual source by path.
fn verify_target(target:&Target,m:&UnitManifest)->Result<()>{
    match target{
        Target::Reference(witness)=>witness.verify(m),
        Target::Document{location,witness}=>witness.verify_location(m,location),
        Target::Note(witness)=>witness.verify(m),
        _=>anyhow::bail!("Native literature target unavailable"),
    }
}

/// Augment only the actual corresponding detail transport response; the
/// typed selected-row receipt (not its JSON echo) is the authority. Bounds
/// match the existing native response/LibraryView snapshot limits.
fn bind_projection_to_reply(receipt:&NativeLibrarySelectionReceipt,projection:&NativePresentedReaderSnapshot,bytes:&[u8])->Result<Vec<u8>>{
    const MAX_SNAPSHOT:usize=512*1024;
    const MAX_REPLY:usize=1024*1024;
    ensure!(!bytes.is_empty()&&bytes.len()<=MAX_REPLY&&projection.item_id==receipt.item_id()
        &&projection.item_revision==receipt.item_revision().to_string(),"Native reader response changed");
    let mut message:serde_json::Value=serde_json::from_slice(bytes)?;
    ensure!(message.get("version").and_then(|v|v.as_u64())==Some(1)
        &&message.get("type").and_then(|v|v.as_str())==Some("library.snapshot"),"Native reader response changed");
    let snapshot=message.get_mut("snapshot").and_then(|v|v.as_object_mut()).context("Native reader detail unavailable")?;
    ensure!(snapshot.get("mode").and_then(|v|v.as_str())==Some("detail")
        &&snapshot.get("canSelect").and_then(|v|v.as_bool())==Some(false)
        &&snapshot.get("viewRevision").and_then(|v|v.as_u64())==Some(receipt.read_view_revision())
        &&snapshot.get("selectedItemId").and_then(|v|v.as_str())==Some(receipt.item_id())
        &&!snapshot.contains_key("nativeReader"),"Native reader response changed");
    let detail=snapshot.get("detail").context("Native reader detail unavailable")?;
    let revision=receipt.item_revision().to_string();
    ensure!(detail.pointer("/summary/id").and_then(|v|v.as_str())==Some(receipt.item_id())
        &&detail.pointer("/summary/revision").and_then(|v|v.as_str())==Some(revision.as_str())
        &&detail.get("attachments").and_then(|v|v.as_u64())==Some(u64::from(receipt.attachment_count())),
        "Native reader response changed");
    let note_count=detail.get("notes").and_then(|v|v.as_u64()).context("Native note count unavailable")?;
    let notes=projection.choices.iter().filter(|c|c.kind==ReaderKind::RichNote).count() as u64;
    ensure!(notes<=note_count&&(projection.choices.len() as u64-notes)<=u64::from(receipt.attachment_count()),
        "Native reader children changed");
    snapshot.insert("nativeReader".into(),serde_json::to_value(projection)?);
    ensure!(serde_json::to_vec(&serde_json::Value::Object(snapshot.clone()))?.len()<=MAX_SNAPSHOT,"Native reader view exceeds bound");
    let bytes=serde_json::to_vec(&message)?;
    ensure!(bytes.len()<=MAX_REPLY,"Native reader response exceeds bound");Ok(bytes)
}

/// A successful private serial read can still fail foreground presentation
/// (owner changed, native reader unavailable, or amended payload exceeds
/// the bound). Saved records must not travel in the plain fallback reply.
pub(crate) fn strip_unpresented_inspector(bytes:&[u8])->Result<Vec<u8>>{
    ensure!(bytes.len()<=MAX_REPLY,"Native reader response exceeds bound");
    let mut message:serde_json::Value=serde_json::from_slice(bytes)?;
    let snapshot=message.get_mut("snapshot").and_then(|v|v.as_object_mut()).context("Native reader snapshot missing")?;
    snapshot.remove("nativeInspector");
    snapshot.remove("nativeReader");
    let bytes=serde_json::to_vec(&message)?;
    ensure!(bytes.len()<=MAX_REPLY,"Native reader response exceeds bound");Ok(bytes)
}

/// One still-presented successful read receipt, attached to exactly the
/// current native owner. The future physical host must discard this on
/// failed read reply publication, genuine owner change or new view.
pub(crate) struct NativePresentedReader{
    host:NativeReaderHost,receipt:NativeLibrarySelectionReceipt,
}
impl NativePresentedReader{
    pub(crate) fn prepare(w:&Workbench,window:&Window,cx:&Context<Workbench>,receipt:NativeLibrarySelectionReceipt)
        ->Result<Option<(Self,NativePresentedReaderSnapshot)>>{
        let mut host=NativeReaderHost::attach(w,window,cx)?;
        let state=ReaderState::observe(w,window,cx);
        if !state.available()||state.dirty()||state.saving(){return Ok(None)}
        let m=selected_manifest(w.lib()?,&receipt)?;
        let (sources,mut truncated)=document_choices(&m);
        let mut targets=BTreeMap::new();let mut aliases=BTreeMap::new();let mut choices=vec![];
        for (location,witness) in sources{
            let alias=host.ledger.alias(&mut aliases,format!("presented:{}:{}",receipt.read_view_revision(),location.key()));
            choices.push(ReaderHostDocument{handle:alias.to_string(),title:display_untrusted(&location.title,120),kind:location_kind(&location)});
            ensure!(targets.insert(alias,Target::Document{location,witness}).is_none(),"Ambiguous native attachment choice");
        }
        if w.rich_note.is_none(){
            for (label,note) in presented_note_targets(&m){
                if choices.len()==MAX_DOCUMENT_CHOICES{truncated=true;break}
                let alias=host.ledger.alias(&mut aliases,format!("presented-note:{}:{}",receipt.read_view_revision(),note.note.id));
                choices.push(ReaderHostDocument{handle:alias.to_string(),title:label,kind:ReaderKind::RichNote});
                ensure!(targets.insert(alias,Target::Note(note)).is_none(),"Ambiguous native note choice");
            }
        }
        let default=host.ledger.alias(&mut aliases,format!("presented-default:{}:{}",receipt.read_view_revision(),m.id));
        ensure!(targets.insert(default,Target::Reference(DefaultReferenceWitness::capture(&m))).is_none(),"Ambiguous native literature reference");
        receipt.verify_current(&w.root)?;
        let revision=host.ledger.publish(state,targets,aliases)?;
        let snapshot=NativePresentedReaderSnapshot{owner:host.ledger.owner.to_string(),view_revision:revision,
            item_id:receipt.item_id().into(),item_revision:receipt.item_revision().to_string(),choices,truncated,default_handle:Some(default.to_string())};
        Ok(Some((Self{host,receipt},snapshot)))
    }
    /// Before posting the exact read reply to the same current native
    /// child, append only the projection made by this same held owner.
    pub(crate) fn bind_read_reply(&self,projection:&NativePresentedReaderSnapshot,bytes:&[u8],w:&Workbench,window:&Window,cx:&Context<Workbench>)->Result<Vec<u8>>{
        ensure!(self.presentation_current(w,window,cx)
            &&projection.owner==self.host.ledger.owner.to_string()
            &&self.host.ledger.held.as_ref().is_some_and(|held|held.revision==projection.view_revision),
            "Native reader presentation expired");
        bind_projection_to_reply(&self.receipt,projection,bytes)
    }
    pub(crate) fn presentation_current(&self,w:&Workbench,window:&Window,cx:&Context<Workbench>)->bool{
        self.host.verify_owner(w,window,cx).is_ok()&&self.receipt.verify_current(&w.root).is_ok()
            &&self.host.ledger.held.as_ref().is_some_and(|held|{
                let state=ReaderState::observe(w,window,cx);
                state==held.state&&state.available()&&!state.dirty()&&!state.saving()
            })
    }
    /// Take the exact alias once before the separate physical transport
    /// admits its current surface job. A mismatched or stale alias cannot
    /// keep this old row alive. No native window is switched or opened here.
    pub(crate) fn prepare_open(mut self,request:NativePresentedReaderRequest,w:&Workbench,window:&Window,cx:&Context<Workbench>)
        ->Result<PreparedPresentedReaderOpen>{
        self.host.verify_owner(w,window,cx)?;
        ensure!(request.item_id==self.receipt.item_id()&&request.expected_revision==self.receipt.item_revision().to_string(),
            "Presented library selection changed");
        self.receipt.verify_current(&w.root)?;
        let state=ReaderState::observe(w,window,cx);
        ensure!(!state.dirty()&&!state.saving(),"Native editor requires owner action");
        let ledger_request=ReaderHostRequest{version:1,owner:request.reader_owner,view_revision:request.reader_view_revision,
            command:ReaderHostCommand::Open{target:request.target.clone()}};
        let mut held=self.host.ledger.take(&ledger_request,&state)?;
        let target=canonical_uuid(&request.target).and_then(|id|held.targets.remove(&id)).context("Native attachment choice retired")?;
        let manifest=w.lib()?.load(self.receipt.item_id())?;
        verify_target(&target,&manifest)?;
        ensure!(manifest.id==self.receipt.item_id()&&manifest.revision==self.receipt.item_revision()
            &&manifest.attachments.len()==self.receipt.attachment_count() as usize,"Presented library source changed");
        self.receipt.verify_current(&w.root)?;
        Ok(PreparedPresentedReaderOpen{host:self.host,receipt:self.receipt,state,target})
    }
}
/// Exact reviewed native input awaiting the enclosing host's *actual*
/// one-use physical surface admission. This is not an IPC/owner permit.
pub(crate) struct PreparedPresentedReaderOpen{
    host:NativeReaderHost,receipt:NativeLibrarySelectionReceipt,state:ReaderState,
    target:Target,
}
impl PreparedPresentedReaderOpen{
    /// Immediately after the real transport admits the same surface job,
    /// and immediately before its HWND conceal. Recheck the current native
    /// state and atomic selected read receipt. A newer read admitted first
    /// wins. This still opens nothing and grants no native window authority.
    pub(crate) fn claim_after_transport(self,w:&Workbench,window:&Window,cx:&Context<Workbench>)->Result<AdmittedPresentedReaderOpen>{
        self.host.verify_owner(w,window,cx)?;
        ensure!(cx.active_window().is_some_and(|owner|owner.window_id()==window.window_handle().window_id()),
            "Native attachment owner inactive");
        let state=ReaderState::observe(w,window,cx);
        ensure!(state==self.state&&state.available()&&!state.dirty()&&!state.saving(),"Native attachment owner changed");
        let manifest=w.lib()?.load(self.receipt.item_id())?;
        verify_target(&self.target,&manifest)?;
        let selection=self.receipt.claim(&w.root)?;
        Ok(AdmittedPresentedReaderOpen{host:self.host,selection,state,target:self.target})
    }
}
/// Move-only native admission. The actual physical host still owns conceal
/// and must drop this on failed conceal; an admitted read is not an opened
/// file. The physical host must not issue it on the ordinary Browser path.
pub(crate) struct AdmittedPresentedReaderOpen{
    host:NativeReaderHost,selection:AdmittedNativeLibrarySelection,state:ReaderState,
    target:Target,
}
impl AdmittedPresentedReaderOpen{
    /// Trusted future physical host call only, following successful real
    /// child conceal and same HWND owner proof. Existing native open is the
    /// actual operation; the shared PDF/publication worker verifies source
    /// identity once more. This module itself registers no ingress.
    pub(crate) fn activate_after_takeover(self,w:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>)->Result<()>{
        self.host.verify_owner(w,window,cx)?;
        ensure!(cx.active_window().is_some_and(|owner|owner.window_id()==window.window_handle().window_id()),
            "Native attachment owner inactive");
        let now=ReaderState::observe(w,window,cx);
        ensure!(now==self.state&&now.available()&&!now.dirty()&&!now.saving(),"Native attachment owner changed");
        self.selection.verify_library(&w.root)?;
        let manifest=w.lib()?.load(self.selection.item_id())?;
        verify_target(&self.target,&manifest)?;
        ensure!(manifest.id==self.selection.item_id()&&manifest.revision==self.selection.item_revision()
            &&manifest.attachments.len()==self.selection.attachment_count() as usize,"Presented library source changed");
        // Every target is selected through its exact owner alias. The native
        // last-view/default routine is the only code choosing a default
        // attachment (and the existing loader revalidates actual bytes).
        match self.target{
            Target::Reference(_)=>w.open_literature_last_view(manifest,cx),
            Target::Document{location,witness}=>w.navigate_location_host_checked(location,witness,cx),
            Target::Note(note)=>{
                ensure!(w.guard_switch(cx)&&w.rich_note.is_none(),"Native note requires owner action");
                w.open_compact_note(manifest,note.note,window,cx)
            },
            _=>anyhow::bail!("Native literature target unavailable"),
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_rpc::{ReadScope,native_webview_library::NativeWebviewLocale,native_webview_read::{NativeWebviewReadDispatcher,NativeWebviewMethod}};
    fn selected(d:&mut NativeWebviewReadDispatcher,item:&str,revision:u64)->Result<NativeLibrarySelectionReceipt>{
        let body=serde_json::to_vec(&serde_json::json!({"itemId":item,"revision":revision.to_string()}))?;
        d.dispatch(&||true,NativeWebviewMethod::Post,"library/select",Some(&body))?;
        d.take_library_selection(&||true).context("Missing actual read receipt")
    }
    #[test]
    fn real_selected_literature_receipt_drives_only_exact_attachment_choices()->Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");let mut lib=Library::open(&root)?;
        let chosen=lib.create("Canonical selected row")?;let unrelated=lib.create("Unrelated native row")?;
        let md=t.path().join("paper.md");std::fs::write(&md,b"# Actual file")?;lib.add_attachment(&chosen,&md)?;
        let html=t.path().join("other.html");std::fs::write(&html,b"<p>Other</p>")?;lib.add_attachment(&chosen,&html)?;
        let unsupported=t.path().join("sound.mp3");std::fs::write(&unsupported,b"synthetic unsupported type")?;lib.add_attachment(&chosen,&unsupported)?;
        lib.add_attachment(&unrelated,&md)?;
        let rev=lib.load(&chosen)?.revision;let unrelated_rev=lib.load(&unrelated)?.revision;
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&root,None)?,NativeWebviewLocale::EnUs);
        d.enable_reader_selection_receipts(&||true)?;
        d.dispatch(&||true,NativeWebviewMethod::Get,"library",None)?;
        let receipt=selected(&mut d,&chosen,rev)?;
        let (sources,truncated)=exact_projection(&lib,&receipt)?;
        assert!(!truncated);assert_eq!(sources.len(),2);
        assert!(sources.iter().all(|(location,_)|location.unit==chosen&&location.unit!=unrelated));
        assert_ne!(sources[0].0.key(),sources[1].0.key());
        for (location,witness) in &sources{witness.verify_location(&lib.load(&chosen)?,location)?;}
        // A newly presented different row retires earlier source authority.
        let newer=selected(&mut d,&unrelated,unrelated_rev)?;
        assert!(exact_projection(&lib,&receipt).is_err());
        let (other,_)=exact_projection(&lib,&newer)?;
        assert_eq!(other.len(),1);assert_eq!(other[0].0.unit,unrelated);
        // A real unit revision change invalidates the same-row receipt even
        // without a new read view. Never use the first/new attachment.
        let changed=selected(&mut d,&chosen,rev)?;
        let late=t.path().join("late.md");std::fs::write(&late,b"# Late")?;lib.add_attachment(&chosen,&late)?;
        assert!(exact_projection(&lib,&changed).is_err());
        assert_eq!(lib.load(&chosen)?.attachments.len(),4);
        Ok(())
    }
    #[test]
    fn real_reference_and_note_witnesses_are_exact_and_metadata_fallback_is_valid()->Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");let mut lib=Library::open(&root)?;
        let id=lib.create("Reference with no readable attachment")?;
        lib.add_note(&id,"A plain note / label")?;
        let m=lib.load(&id)?;
        let reference=Target::Reference(DefaultReferenceWitness::capture(&m));
        // A literature reference exists even without a readable attachment:
        // native open_literature_last_view supplies the metadata fallback.
        assert!(document_choices(&m).0.is_empty());verify_target(&reference,&m)?;
        let choices:Vec<_>=presented_note_targets(&m).collect();assert_eq!(choices.len(),1);
        assert!(safe_label(&choices[0].0));
        let note=Target::Note(choices[0].1.clone());verify_target(&note,&m)?;
        let mut changed=m.clone();changed.notes[0].sha256="0".repeat(64);
        assert!(verify_target(&note,&changed).is_err());
        let path=t.path().join("later.md");std::fs::write(&path,b"# Later")?;lib.add_attachment(&id,&path)?;
        let latest=lib.load(&id)?;assert!(verify_target(&reference,&latest).is_err());assert!(verify_target(&note,&latest).is_err());
        let reference=Target::Reference(DefaultReferenceWitness::capture(&latest));verify_target(&reference,&latest)?;
        let mut forged=latest.clone();forged.attachments[0].sha256="0".repeat(64);
        assert!(verify_target(&reference,&forged).is_err());Ok(())
    }
    #[test]
    fn exact_native_reader_projection_only_augments_its_actual_selected_read_reply()->Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");let mut lib=Library::open(&root)?;
        let item=lib.create("Exact receipt")?;
        let path=t.path().join("paper.md");std::fs::write(&path,b"# Actual")?;lib.add_attachment(&item,&path)?;
        let revision=lib.load(&item)?.revision;
        let mut d=NativeWebviewReadDispatcher::new(ReadScope::open(&root,None)?,NativeWebviewLocale::EnUs);
        d.enable_reader_selection_receipts(&||true)?;
        d.dispatch(&||true,NativeWebviewMethod::Get,"library",None)?;
        let body=serde_json::to_vec(&serde_json::json!({"itemId":item,"revision":revision.to_string()}))?;
        let reply=d.dispatch(&||true,NativeWebviewMethod::Post,"library/select",Some(&body))?;
        let receipt=d.take_library_selection(&||true).context("Missing actual selection")?;
        let (sources,truncated)=exact_projection(&lib,&receipt)?;
        let projection=NativePresentedReaderSnapshot{owner:Uuid::new_v4().to_string(),view_revision:1,
            item_id:item.clone(),item_revision:revision.to_string(),choices:sources.iter().map(|(location,_)|
                ReaderHostDocument{handle:Uuid::new_v4().to_string(),title:location.title.clone(),kind:location_kind(location)}).collect(),truncated,default_handle:None};
        let augmented=bind_projection_to_reply(&receipt,&projection,&serde_json::to_vec(&reply)?)?;
        let mut received:serde_json::Value=serde_json::from_slice(&augmented)?;
        assert_eq!(received["snapshot"]["nativeReader"]["itemId"],item);
        assert_eq!(received["snapshot"]["nativeReader"]["choices"].as_array().unwrap().len(),1);
        received["snapshot"].as_object_mut().unwrap().remove("nativeReader");
        assert_eq!(received,reply);
        let fallback:serde_json::Value=serde_json::from_slice(&strip_unpresented_inspector(&augmented)?)?;
        let mut public=reply.clone();
        public["snapshot"].as_object_mut().unwrap().remove("nativeInspector");
        assert_eq!(fallback,public,"unpresented private content must not escape in a metadata fallback");
        for (pointer,value) in [("/snapshot/viewRevision",serde_json::json!(999)),
            ("/snapshot/selectedItemId",serde_json::json!(Uuid::new_v4().to_string())),
            ("/snapshot/detail/summary/revision",serde_json::json!("1")),
            ("/snapshot/detail/attachments",serde_json::json!(0))]{
            let mut forged=reply.clone();*forged.pointer_mut(pointer).unwrap()=value;
            assert!(bind_projection_to_reply(&receipt,&projection,&serde_json::to_vec(&forged)?).is_err());
        }
        Ok(())
    }
    #[test]
    fn presented_native_intent_accepts_only_exact_closed_alias_coordinates()->Result<()>{
        let unit=Uuid::new_v4();let owner=Uuid::new_v4();let target=Uuid::new_v4();
        let valid=serde_json::json!({"kind":"open_native_document","itemId":unit.to_string(),"expectedRevision":"18446744073709551615",
            "readerOwner":owner.to_string(),"readerViewRevision":1,"target":target.to_string()});
        assert!(NativePresentedReaderRequest::decode(&serde_json::to_vec(&valid)?).is_ok());
        for (key,value) in [("target",serde_json::json!("/owner/file")),("expectedRevision",serde_json::json!("01")),
            ("readerViewRevision",serde_json::json!(9007199254740992u64)),("kind",serde_json::json!("open_file")),
            ("path",serde_json::json!("C:/owner/file")),("attachmentId",serde_json::json!(target.to_string()))]{
            let mut invalid=valid.clone();invalid[key]=value;
            assert!(NativePresentedReaderRequest::decode(&serde_json::to_vec(&invalid)?).is_err());
        }
        Ok(())
    }
}
