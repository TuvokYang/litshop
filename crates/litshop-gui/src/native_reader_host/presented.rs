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
fn exact_projection(lib:&Library,receipt:&NativeLibrarySelectionReceipt)->Result<(Vec<(Location,ReaderSourceWitness)>,bool)>{
    receipt.verify_current(lib.root())?;
    let manifest=lib.load(receipt.item_id())?;
    ensure!(!manifest.deleted&&manifest.id==receipt.item_id()&&manifest.revision==receipt.item_revision()
        &&manifest.attachments.len()==receipt.attachment_count() as usize,"Presented library source changed");
    let mut targets=vec![];let mut truncated=false;
    for attachment in &manifest.attachments{
        let Some(location)=initial_location(&manifest,attachment)else{continue};
        // Do not treat a count or a title as the source. Capture the actual
        // exact manifest attachment. No body hash is claimed at this point:
        // existing native open does its real physical verification on demand.
        let Ok(witness)=ReaderSourceWitness::capture(&manifest,&location)else{continue};
        let label=display_untrusted(&location.title,120);
        if label.trim().is_empty()||label=="."||label==".."||label.contains(['/','\\'])
            ||label.chars().any(char::is_control)||label.len()>512{continue}
        if targets.len()==MAX_DOCUMENT_CHOICES{truncated=true;break}
        targets.push((location,witness));
    }
    receipt.verify_current(lib.root())?;
    Ok((targets,truncated))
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
    snapshot.insert("nativeReader".into(),serde_json::to_value(projection)?);
    ensure!(serde_json::to_vec(&serde_json::Value::Object(snapshot.clone()))?.len()<=MAX_SNAPSHOT,"Native reader view exceeds bound");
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
        let (sources,truncated)=exact_projection(w.lib()?,&receipt)?;
        if sources.is_empty(){return Ok(None)}
        let mut targets=BTreeMap::new();let mut aliases=BTreeMap::new();let mut choices=vec![];
        for (location,witness) in sources{
            let alias=host.ledger.alias(&mut aliases,format!("presented:{}:{}",receipt.read_view_revision(),location.key()));
            choices.push(ReaderHostDocument{handle:alias.to_string(),title:display_untrusted(&location.title,120),kind:location_kind(&location)});
            ensure!(targets.insert(alias,Target::Document{location,witness}).is_none(),"Ambiguous native attachment choice");
        }
        receipt.verify_current(&w.root)?;
        let revision=host.ledger.publish(state,targets,aliases)?;
        let snapshot=NativePresentedReaderSnapshot{owner:host.ledger.owner.to_string(),view_revision:revision,
            item_id:receipt.item_id().into(),item_revision:receipt.item_revision().to_string(),choices,truncated};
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
        let Target::Document{location,witness}=target else{anyhow::bail!("Native attachment choice unavailable")};
        let manifest=w.lib()?.load(&location.unit)?;
        witness.verify_location(&manifest,&location)?;
        ensure!(manifest.id==self.receipt.item_id()&&manifest.revision==self.receipt.item_revision()
            &&manifest.attachments.len()==self.receipt.attachment_count() as usize,"Presented library source changed");
        self.receipt.verify_current(&w.root)?;
        Ok(PreparedPresentedReaderOpen{host:self.host,receipt:self.receipt,state,location,witness})
    }
}
/// Exact reviewed native input awaiting the enclosing host's *actual*
/// one-use physical surface admission. This is not an IPC/owner permit.
pub(crate) struct PreparedPresentedReaderOpen{
    host:NativeReaderHost,receipt:NativeLibrarySelectionReceipt,state:ReaderState,
    location:Location,witness:ReaderSourceWitness,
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
        let manifest=w.lib()?.load(&self.location.unit)?;
        self.witness.verify_location(&manifest,&self.location)?;
        let selection=self.receipt.claim(&w.root)?;
        Ok(AdmittedPresentedReaderOpen{host:self.host,selection,state,location:self.location,witness:self.witness})
    }
}
/// Move-only native admission. The actual physical host still owns conceal
/// and must drop this on failed conceal; an admitted read is not an opened
/// file. The physical host must not issue it on the ordinary Browser path.
pub(crate) struct AdmittedPresentedReaderOpen{
    host:NativeReaderHost,selection:AdmittedNativeLibrarySelection,state:ReaderState,
    location:Location,witness:ReaderSourceWitness,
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
        let manifest=w.lib()?.load(&self.location.unit)?;
        self.witness.verify_location(&manifest,&self.location)?;
        ensure!(manifest.id==self.selection.item_id()&&manifest.revision==self.selection.item_revision()
            &&manifest.attachments.len()==self.selection.attachment_count() as usize,"Presented library source changed");
        // There is no intent-selected local path, file ID or default
        // attachment. Real native loader chooses only the held exact one.
        w.navigate_location_host_checked(self.location,self.witness,cx)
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
                ReaderHostDocument{handle:Uuid::new_v4().to_string(),title:location.title.clone(),kind:location_kind(location)}).collect(),truncated};
        let augmented=bind_projection_to_reply(&receipt,&projection,&serde_json::to_vec(&reply)?)?;
        let mut received:serde_json::Value=serde_json::from_slice(&augmented)?;
        assert_eq!(received["snapshot"]["nativeReader"]["itemId"],item);
        assert_eq!(received["snapshot"]["nativeReader"]["choices"].as_array().unwrap().len(),1);
        received["snapshot"].as_object_mut().unwrap().remove("nativeReader");
        assert_eq!(received,reply);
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
