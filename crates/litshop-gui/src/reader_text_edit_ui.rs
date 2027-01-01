//! One ordinary editable-text tab in the actual native workbench. It is not
//! a literature Location: managed immutable attachments and their evidence
//! records remain unchanged. Switching to another document retains the
//! unsaved buffer; only an explicit Save can publish the selected file.
use super::*;
use crate::reader_encoding::{check_device_preference_directory,preference_link};
use gpui::{AnyElement,Focusable as _};
use gpui_component::{Sizable,Disableable,button::{Button,ButtonVariants},menu::{DropdownMenu,PopupMenuItem},input::{RopeExt,TabSize}};
use litshop_core::editable_text::{EditableTextSource,EDITABLE_TEXT_TYPES,EDITABLE_LSP_SOURCE_TYPES,editable_text_language};
use litshop_publication::text_encoding::{TextEncoding,DecodedText};
use litshop_lsp::language_registry::{language_for_path,FileLanguage,LanguageId};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct EditableTextTab{
    document:Option<TextDocument>,active:bool,opening:Option<Uuid>,close_review:bool,
    lsp_retirement:litshop_lsp::editor_host::EditorRetirementFence,
    lsp_launch:litshop_lsp::launch_reservation::EditorLaunchSlot,
}
struct TextDocument{
    id:Uuid,source:Arc<EditableTextSource>,decoded:Option<DecodedText>,input:Entity<InputState>,
    encoding:TextEncoding,encoding_revision:Uuid,remember_encoding:bool,
    indentation:EditorIndent,indent_revision:Uuid,remember_indent:bool,indent_warning:Option<String>,
    editing:bool,dirty:bool,saving:bool,error:Option<String>,
    language:NativeLanguageChoice,lsp:Option<crate::lsp_editor_host::NativeEditorLsp>,
}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
enum EditorIndent{
    #[default] Spaces2,Spaces4,Tab,
}
impl EditorIndent{
    const ALL:[Self;3]=[Self::Spaces2,Self::Spaces4,Self::Tab];
    fn label(self)->&'static str{match self{Self::Spaces2=>"Spaces: 2",Self::Spaces4=>"Spaces: 4",Self::Tab=>"Tab"}}
    fn id(self)->&'static str{match self{Self::Spaces2=>"spaces-2",Self::Spaces4=>"spaces-4",Self::Tab=>"tab"}}
    fn parse(value:&str)->Option<Self>{Self::ALL.into_iter().find(|s|s.id()==value)}
    fn native(self)->TabSize{
        match self{Self::Spaces2=>TabSize{tab_size:2,hard_tabs:false},Self::Spaces4=>TabSize{tab_size:4,hard_tabs:false},
            Self::Tab=>TabSize{tab_size:2,hard_tabs:true}}
    }
}
/// gpui-component 0.5.1 exposes its actual TabSize builder but no &mut
/// setter. Move the live native state through that exact builder, without
/// replacing the entity, copying text, rebuilding the selection or touching
/// its undo/IME/focus. The never-installed temporary state owns its own
/// focus handle and RAII subscriptions; dropping it cancels them.
fn set_native_indentation(state:&mut InputState,indent:EditorIndent,window:&mut Window,cx:&mut Context<InputState>){
    let temporary=InputState::new(window,cx);
    let live=std::mem::replace(state,temporary);
    *state=live.tab_size(indent.native());
    cx.notify();
}
/// Actual owner-selected LSP language mode for this ordinary text tab.
/// Known extensions have a typed default; ambiguous headers cannot acquire
/// a language service until an explicit choice. Neither means a parser is
/// installed, nor authorizes a process. Selection is tab-local, not a grant.
struct NativeLanguageChoice{confirmed:Option<LanguageId>,revision:Uuid}
impl NativeLanguageChoice{
    fn new(path:&Path)->Self{
        let confirmed=match language_for_path(path){FileLanguage::Known(language)=>Some(language),_=>None};
        Self{confirmed,revision:Uuid::new_v4()}
    }
    fn choose(&mut self,path:&Path,revision:Uuid,language:LanguageId)->bool{
        if revision!=self.revision||!matches!(language_for_path(path),FileLanguage::Ambiguous(choices) if choices.contains(&language)){return false;}
        if self.confirmed!=Some(language){self.confirmed=Some(language);self.revision=Uuid::new_v4();}
        true
    }
}
#[derive(Clone)]
struct LanguageStamp{id:Uuid,root:PathBuf,source:Arc<EditableTextSource>,encoding_revision:Uuid,revision:Uuid}
#[derive(Clone)]
struct IndentStamp{id:Uuid,root:PathBuf,source:Arc<EditableTextSource>,revision:Uuid}

/// Opaque native menu binding. Path/source identity cannot be reconstructed
/// from menu labels or transferred to a different root or editor receipt.
#[derive(Clone)]
pub(super) struct EditableTextEncodingStamp{
    id:Uuid,root:PathBuf,source:Arc<EditableTextSource>,revision:Uuid,
}
/// Host-only file preference, separate from all immutable attachment keys.
/// Contents are just one exact codec ID and the filename is only a digest.
struct EditableEncodingStore{directory:PathBuf,library:PathBuf,projected:PathBuf}
impl EditableEncodingStore{
    fn new(directory:PathBuf,root:&Path)->Result<Self>{
        let library=std::fs::canonicalize(root)?;
        let projected=check_device_preference_directory(&directory,&library)?;
        anyhow::ensure!(!projected.ancestors().any(|p|p.join("units").is_dir()),"Preferences cannot be written in managed literature storage");
        Ok(Self{directory,library,projected})
    }
    fn open(root:&Path)->Result<Self>{
        Self::new(litshop_plugins::agent_profiles::default_registry_path()?.with_file_name("editable-text-encodings"),root)
    }
    fn open_indent(root:&Path)->Result<Self>{
        Self::new(litshop_plugins::agent_profiles::default_registry_path()?.with_file_name("editable-text-indentation"),root)
    }
    fn checked_directory(&self,create:bool)->Result<Option<PathBuf>>{
        let projected=check_device_preference_directory(&self.directory,&self.library)?;
        anyhow::ensure!(projected==self.projected&&!projected.ancestors().any(|p|p.join("units").is_dir()),"Ordinary encoding preference destination changed or is in managed literature storage");
        if create{std::fs::create_dir_all(&projected)?;}
        let md=match std::fs::symlink_metadata(&self.directory){Ok(md)=>md,Err(e) if e.kind()==std::io::ErrorKind::NotFound&&!create=>return Ok(None),Err(e)=>return Err(e.into())};
        let directory=std::fs::canonicalize(&self.directory)?;
        anyhow::ensure!(md.is_dir()&&!preference_link(&md)&&directory==projected&&!directory.starts_with(&self.library)
            &&!directory.ancestors().any(|p|p.join("units").is_dir()),"Invalid ordinary text preference directory");
        Ok(Some(directory))
    }
    fn read_id(&self,source:&EditableTextSource)->Result<Option<String>>{
        use std::io::Read;
        let Some(directory)=self.checked_directory(false)?else{return Ok(None)};
        let path=directory.join(source.encoding_preference_key());
        let md=match std::fs::symlink_metadata(&path){Ok(md)=>md,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())};
        anyhow::ensure!(md.is_file()&&!preference_link(&md)&&md.len()<=64,"Invalid ordinary encoding preference");
        let mut text=String::new();std::fs::File::open(path)?.take(65).read_to_string(&mut text)?;
        anyhow::ensure!(text.len()<=64,"Invalid ordinary encoding preference");
        Ok(Some(text.trim().to_owned()))
    }
    fn read(&self,source:&EditableTextSource)->Result<Option<TextEncoding>>{
        self.read_id(source)?.map(|id|TextEncoding::parse(&id).context("Unknown ordinary text encoding preference")).transpose()
    }
    fn read_indent(&self,source:&EditableTextSource)->Result<Option<EditorIndent>>{
        self.read_id(source)?.map(|id|EditorIndent::parse(&id).context("Unknown ordinary text indentation preference")).transpose()
    }
    fn write(&self,source:&EditableTextSource,encoding:TextEncoding)->Result<()>{
        // Independently strict even if a future caller forgets the exact codec.
        source.decode(encoding)?;self.write_id(source,encoding.id())
    }
    fn write_indent(&self,source:&EditableTextSource,indent:EditorIndent)->Result<()>{
        self.write_id(source,indent.id())
    }
    fn write_id(&self,source:&EditableTextSource,value:&str)->Result<()>{
        use std::io::Write;
        source.check_current()?;
        let directory=self.checked_directory(true)?.context("Ordinary encoding preference directory unavailable")?;
        let target=directory.join(source.encoding_preference_key());
        match std::fs::symlink_metadata(&target){
            Ok(md)=>anyhow::ensure!(md.is_file()&&!preference_link(&md),"Invalid ordinary encoding preference"),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into())
        }
        let mut staging=tempfile::NamedTempFile::new_in(&directory)?;
        writeln!(staging,"{}",value)?;staging.as_file().sync_all()?;
        anyhow::ensure!(self.checked_directory(false)?.as_ref()==Some(&directory),"Ordinary encoding preference destination changed");
        staging.persist(&target).map_err(|e|e.error)?;
        Ok(())
    }
}
impl EditableTextTab{
    pub(super) fn has_tab(&self)->bool{self.document.is_some()}
    pub(super) fn stamp(&self)->Option<Uuid>{self.document.as_ref().map(|d|d.id)}
    pub(super) fn active(&self)->bool{self.active&&self.document.is_some()}
    pub(super) fn dirty(&self,cx:&Context<Workbench>)->bool{self.document.as_ref().is_some_and(|d|d.exact_dirty(cx))}
    pub(super) fn saving(&self)->bool{self.document.as_ref().is_some_and(|d|d.saving)}
    pub(super) fn title(&self)->Option<String>{self.document.as_ref().map(|d|d.source.path().file_name().map(|v|v.to_string_lossy().into_owned()).unwrap_or_default())}
    fn retire_lsp(&mut self){
        self.lsp_launch.invalidate();
        if let Some(lsp)=self.document.as_mut().and_then(|doc|doc.lsp.take()){self.lsp_retirement.track(lsp.retire());}
    }
    pub(super) fn deactivate(&mut self){self.active=false;self.opening=None;self.retire_lsp();}
    fn clear(&mut self){
        // The actual worker is independent of this tab; never discard its
        // unresolved retirement when closing/replacing an ordinary editor.
        self.retire_lsp();self.document=None;self.active=false;self.opening=None;self.close_review=false;
    }
}
fn draft_chunks_dirty<'a>(decoded:Option<&DecodedText>,chunks:impl IntoIterator<Item=&'a str>)->bool{
    let Some(decoded)=decoded else{return false;};
    let mut remaining=decoded.text.as_bytes();
    for chunk in chunks{
        if !remaining.starts_with(chunk.as_bytes()){return true;}
        remaining=&remaining[chunk.len()..];
    }
    !remaining.is_empty()
}
#[cfg(test)]
fn draft_is_dirty(decoded:Option<&DecodedText>,draft:&str)->bool{draft_chunks_dirty(decoded,[draft])}
fn relocation_ready(dirty:bool,saving:bool)->bool{!dirty&&!saving}
fn cursor_label(position:Option<(u32,u32)>)->String{
    position.map_or_else(||"Ln —, Col —".into(),|(line,column)|format!("Ln {}, Col {}",line.saturating_add(1),column.saturating_add(1)))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum DraftEndings { None, Lf, Crlf, Cr, Mixed }
fn draft_endings<'a>(chunks:impl IntoIterator<Item=&'a str>)->DraftEndings{
    // CRLF can straddle native Rope chunks. Stop once mixed is certain;
    // this is a read-only observation, never a newline conversion.
    let mut modes=0u8;
    let mut pending_cr=false;
    for chunk in chunks{
        for b in chunk.bytes(){
            if pending_cr{
                pending_cr=false;
                if b==b'\n'{modes|=2;if modes.count_ones()>1{return DraftEndings::Mixed;}continue;}
                modes|=4;
            }
            if b==b'\r'{pending_cr=true;}else if b==b'\n'{modes|=1;}
            if modes.count_ones()>1{return DraftEndings::Mixed;}
        }
    }
    if pending_cr{modes|=4;}
    match modes{0=>DraftEndings::None,1=>DraftEndings::Lf,2=>DraftEndings::Crlf,4=>DraftEndings::Cr,_=>DraftEndings::Mixed}
}
fn endings_label(endings:Option<DraftEndings>)->&'static str{
    match endings{
        Some(DraftEndings::Lf)=>"LF",Some(DraftEndings::Crlf)=>"CRLF",Some(DraftEndings::Cr)=>"CR",
        Some(DraftEndings::Mixed)=>i18n::compact("reader.text-status.mixed-endings"),
        Some(DraftEndings::None)=>i18n::compact("reader.text-status.no-endings"),None=>"—",
    }
}
fn editable_size(bytes:usize)->String{
    // Same decimal size convention as the shared publication status footer.
    let mut value=bytes as f64;let mut unit=0;
    let units=["B","kB","MB"];
    while unit+1<units.len()&&(value*100.).round()>=100_000.{value/=1000.;unit+=1;}
    format!("{value:.2} {}",units[unit])
}
fn editable_language(path:&Path)->&'static str{
    match editable_text_language(path){
        Some("Plain Text")=>i18n::compact("reader.text.status-plain-text"),
        Some(language)=>language,None=>"—",
    }
}
fn editable_encoding(decoded:Option<&DecodedText>)->String{
    decoded.map_or_else(||"—".into(),|d|{
        if d.bom&&matches!(d.encoding,TextEncoding::Utf16Le|TextEncoding::Utf16Be){format!("{} BOM",d.encoding.label())}else{d.encoding.label().to_owned()}
    })
}
impl TextDocument{
    fn exact_dirty(&self,cx:&Context<Workbench>)->bool{
        // No allocation on cursor-only redraws. Compare the actual Rope
        // chunks to the exact last durable decoded bytes, not a queued event.
        draft_chunks_dirty(self.decoded.as_ref(),self.input.read(cx).text().chunks())
    }
    fn update_dirty(&mut self,cx:&Context<Workbench>){self.dirty=self.exact_dirty(cx);}
}
/// Private native owner selection witness, never a server/callback supplied
/// file locator. Obtaining this is not process approval. A future native
/// host separately obtains the reviewed server grant before starting stdio.
pub(super) struct NativeEditorLspReview{
    id:Uuid,root:PathBuf,source:Arc<EditableTextSource>,encoding_revision:Uuid,language_revision:Uuid,language:LanguageId,text:String,
    reservation:litshop_lsp::launch_reservation::EditorLaunchReservation,
}
impl NativeEditorLspReview{
    pub(super) fn document_id(&self)->Uuid{self.id}
    pub(super) fn path(&self)->&Path{self.source.path()}
    pub(super) fn language(&self)->LanguageId{self.language}
    pub(super) fn text(&self)->&str{&self.text}
    /// Future backend use only at the actual reviewed start boundary. No
    /// production process factory is installed by this reservation.
    pub(super) fn start_current(&self,spec:&litshop_lsp::language_registry::LaunchSpec,registry:&litshop_lsp::language_registry::LanguageServerRegistry)->Result<()>{
        // Recheck the same owner-opened saved-source witness (in addition
        // to the reservation's physical identity and exact live buffer).
        self.source.check_current()?;
        self.reservation.start_current(spec,registry)
    }
    pub(super) fn retire_unattached<T:litshop_lsp::service::OwnedLspStdio>(&mut self,service:&mut litshop_lsp::service::LspService<T>)->Result<()>{
        self.reservation.retire_unattached(service)
    }
}

impl Workbench{
    /// Called by a future explicit native launch review only, never by
    /// opening/editing the ordinary tab or the WebView/VSCode lanes.
    pub(super) fn review_native_editor_lsp(&mut self,cx:&Context<Self>)->Result<NativeEditorLspReview>{
        self.profiles.require_current()?;
        anyhow::ensure!(self.mode==WorkbenchMode::Library&&self.editable_text.active()
            &&!self.profiles.transfer_active()&&!self.pending_native_review()
            &&self.editable_text.lsp_retirement.clear_to_review()&&self.editable_text.lsp_launch.clear_to_review(),"Ordinary editor not available for language service review");
        let doc=self.editable_text.document.as_ref().filter(|d|!d.saving&&d.decoded.is_some()&&d.lsp.is_none()).context("No exact ordinary editor for language service")?;
        let language=doc.language.confirmed.context("Select the exact file language before reviewing a language service")?;
        doc.source.check_current()?;
        let text=doc.input.read(cx).value().to_string();
        let reservation=self.editable_text.lsp_launch.reserve(doc.id,doc.source.path(),language,&text)?;
        Ok(NativeEditorLspReview{id:doc.id,root:self.root.clone(),source:doc.source.clone(),encoding_revision:doc.encoding_revision,
            language_revision:doc.language.revision,language,text,reservation})
    }
    pub(super) fn native_editor_lsp_review_current(&self,review:&NativeEditorLspReview,cx:&Context<Self>)->bool{
        self.mode==WorkbenchMode::Library&&self.editable_text.active()&&self.root==review.root
            &&!self.profiles.transfer_active()&&self.profiles.superseded_target().is_none()&&!self.pending_native_review()
            &&self.editable_text.lsp_retirement.clear_to_review()&&self.editable_text.lsp_launch.current(&review.reservation)
            &&self.editable_text.document.as_ref().is_some_and(|d|d.id==review.id&&!d.saving&&d.decoded.is_some()&&d.lsp.is_none()
                &&d.encoding_revision==review.encoding_revision&&Arc::ptr_eq(&d.source,&review.source)
                &&d.language.revision==review.language_revision&&d.language.confirmed==Some(review.language)
                &&d.input.read(cx).value().to_string()==review.text)
    }
    /// Future owner factory must already have explicit backend authority and
    /// the exact independently approved LaunchSpec. This consumes only the
    /// review stage of the reservation; it does not start a process.
    pub(super) fn begin_native_editor_lsp_launch(&self,review:&mut NativeEditorLspReview,spec:&litshop_lsp::language_registry::LaunchSpec,
        registry:&litshop_lsp::language_registry::LanguageServerRegistry,cx:&Context<Self>)->Result<()>{
        anyhow::ensure!(self.native_editor_lsp_review_current(review,cx),"Ordinary editor changed before language service start");
        review.source.check_current()?;review.reservation.begin_start(spec,registry)
    }
    /// Actual owner-worker port is only available after reviewed service
    /// initialize/didOpen. A stale review is discarded and its port Drop
    /// requests actual worker closure; no automatic startup or reconnect.
    pub(super) fn attach_native_editor_lsp(&mut self,mut review:NativeEditorLspReview,port:litshop_lsp::editor_host::EditorPort,cx:&mut Context<Self>)->Result<()>{
        let watch=port.retirement_watch();let id=review.id;
        let attached=(||->Result<Uuid>{
            let exact=self.native_editor_lsp_review_current(&review,cx);
            // Even if the native owner changed during startup, first bind
            // this exact returned actor's watch, then deny its attachment.
            let bound=review.reservation.bind_actual_port(&port)?;
            anyhow::ensure!(exact&&bound,"Ordinary editor changed after language service review");
            review.source.check_current()?;
            let native=crate::lsp_editor_host::NativeEditorLsp::attach(port,review.id,review.path(),review.language(),review.text())?;
            let key=native.key();self.editable_text.document.as_mut().context("Ordinary editor closed")?.lsp=Some(native);Ok(key)
        })();
        // A stale/error path drops the actual port, which requests close.
        // Preserve its watch too, including when a new editor is selected.
        let key=match attached{Ok(key)=>key,Err(error)=>{self.editable_text.lsp_retirement.track(watch);return Err(error);}};
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(std::time::Duration::from_millis(100)).await;
            let keep=weak.update(cx,|this,cx|this.poll_native_editor_lsp(id,key,cx));
            if !matches!(keep,Ok(true)){break}
        }).detach();
        cx.notify();Ok(())
    }
    fn poll_native_editor_lsp(&mut self,id:Uuid,key:Uuid,cx:&mut Context<Self>)->bool{
        if self.mode!=WorkbenchMode::Library||self.profiles.transfer_active()||self.profiles.superseded_target().is_some()||!self.editable_text.active(){
            if self.editable_text.document.as_ref().is_some_and(|d|d.id==id&&d.lsp.as_ref().is_some_and(|l|l.key()==key)){self.editable_text.retire_lsp();}
            cx.notify();return false
        }
        let Some(doc)=self.editable_text.document.as_mut().filter(|d|d.id==id&&!d.saving)else{return false};
        let Some(lsp)=doc.lsp.as_mut().filter(|l|l.key()==key)else{return false};
        if !lsp.active(){cx.notify();return false}
        if lsp.update_pending(){
            let text=doc.input.read(cx).value().to_string();
            if lsp.poll(&text){cx.notify();}
        }
        true
    }
}
#[cfg(test)]
#[test]
fn quick_excerpt_utf16_mapping_never_splits_a_surrogate_or_guesses_an_occurrence(){
    let text="a😀中😀z";
    assert_eq!(quick_utf16_offset(text,1),Some(1));assert_eq!(quick_utf16_offset(text,2),None);
    assert_eq!(quick_utf16_offset(text,3),Some(5));assert_eq!(quick_utf16_offset(text,4),Some(8));
    assert_eq!(quick_utf16_offset(text,5),None);assert_eq!(quick_utf16_offset(text,6),Some(12));
    assert_eq!(quick_utf16_offset(text,8),None);
}
fn quick_utf16_offset(text:&str,target:usize)->Option<usize>{
    let mut units=0usize;
    for (offset,c) in text.char_indices(){
        if units==target{return Some(offset);}
        units=units.checked_add(c.len_utf16())?;
        if units>target{return None;}
    }
    (units==target).then_some(text.len())
}
impl Workbench{
    /// Read-only candidacy for a saved ordinary UTF-8 editor; actual
    /// selection and clean state are rechecked in the native click handler.
    pub(super) fn quick_local_excerpt_possible(&self)->bool{
        self.editable_text.active()&&self.editable_text.document.as_ref().is_some_and(|d|
            !d.saving&&!d.dirty&&d.encoding==TextEncoding::Utf8&&d.decoded.is_some())
    }
    pub(super) fn quick_capture_local_excerpt(&mut self,window:&mut Window,cx:&mut Context<Self>)->Option<crate::quick_assistant_ui::QuickExcerptSelection>{
        use gpui::EntityInputHandler;
        use litshop_research::quick_assistant_materials::MAX_EXCERPT_BYTES;
        if !self.quick_local_excerpt_possible(){return None;}
        let doc=self.editable_text.document.as_ref()?;
        if doc.exact_dirty(cx){return None;}
        let decoded=doc.decoded.as_ref()?;
        let selection=doc.input.update(cx,|input,icx|{
            if input.marked_text_range(window,icx).is_some(){return None;}
            input.selected_text_range(true,window,icx)
        })?;
        let start=quick_utf16_offset(&decoded.text,selection.range.start)?;
        let end=quick_utf16_offset(&decoded.text,selection.range.end)?;
        if start>=end||end-start>MAX_EXCERPT_BYTES||start==0&&end==decoded.text.len(){return None;}
        let quote=decoded.text.get(start..end)?.to_owned();
        if quote.trim().is_empty(){return None;}
        Some(crate::quick_assistant_ui::QuickExcerptSelection::Local{source:doc.source.clone(),encoding:doc.encoding,range:start..end,quote})
    }
    pub(super) fn require_clean_editable_text_for_relocation(&self,cx:&Context<Self>)->Result<()>{
        anyhow::ensure!(relocation_ready(self.editable_text.dirty(cx),self.editable_text.saving()),"{}",i18n::text("reader.text.relocation-finish-first"));
        Ok(())
    }
    /// Called immediately after admitting either transfer worker, on the
    /// same owner event. Cancel an outstanding open ticket and retire edit
    /// mode, but preserve every buffer until a clean committed handoff.
    pub(super) fn freeze_editable_text_for_relocation(&mut self,cx:&mut Context<Self>){
        self.editable_text.opening=None;
        self.editable_text.close_review=false;
        if let Some(doc)=self.editable_text.document.as_mut(){doc.editing=false;}
        self.editable_text.retire_lsp();
        cx.notify();
    }
    /// Called only in the same owner event after the final clean check
    /// and successful preference commit; no input event can interleave.
    pub(super) fn retire_clean_editable_text_for_relocation(&mut self,cx:&mut Context<Self>){
        // A defensive final check also protects future call sites.
        if self.require_clean_editable_text_for_relocation(cx).is_ok(){self.editable_text.clear();}
    }
    pub(super) fn pick_editable_text(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.profiles.require_current()?;
        anyhow::ensure!(!self.profiles.transfer_active(),"{}",i18n::text("reader.text.relocation-active"));
        if self.editable_text.saving()||self.editable_text.dirty(cx){
            self.activate_editable_text(cx)?;
            anyhow::bail!("{}",i18n::text("reader.text.finish-first"));
        }
        anyhow::ensure!(self.guard_switch(cx),"{}",i18n::text("reader.text.finish-first"));
        let extensions=EDITABLE_TEXT_TYPES.iter().map(|(suffix,_)|*suffix).collect::<Vec<_>>();
        let source_extensions=EDITABLE_LSP_SOURCE_TYPES.iter().map(|(suffix,_)|*suffix).collect::<Vec<_>>();
        let request=file_picker::Request::file().title(i18n::text("reader.text.open"))
            .filter(i18n::text("reader.text.files"),&extensions)
            .filter(i18n::text("reader.text.additional-source-files"),&source_extensions);
        self.pick_path(request,window,cx,|this,path,window,cx|this.begin_editable_text(path,window,cx))
    }
    fn begin_editable_text(&mut self,path:PathBuf,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.profiles.require_current()?;
        anyhow::ensure!(!self.profiles.transfer_active(),"{}",i18n::text("reader.text.relocation-active"));
        anyhow::ensure!(!self.editable_text.dirty(cx)&&!self.editable_text.saving()&&self.guard_switch(cx),"{}",i18n::text("reader.text.finish-first"));
        let root=self.root.clone();let protected=root.clone();let ticket=Uuid::new_v4();
        self.editable_text.opening=Some(ticket);
        let task=cx.background_executor().spawn(async move{
            let source=EditableTextSource::open(&path,&protected)?;
            let preferred=EditableEncodingStore::open(&protected).and_then(|store|store.read(&source));
            let indentation=EditableEncodingStore::open_indent(&protected).and_then(|store|store.read_indent(&source));
            Ok::<_,anyhow::Error>((source,preferred,indentation))
        });
        cx.spawn_in(window,async move|weak,cx|{
            let result=task.await;
            let _=cx.update(|window,app|weak.update(app,|this,cx|{
                if this.root!=root||this.editable_text.opening!=Some(ticket)||this.profiles.transfer_active()||this.profiles.superseded_target().is_some(){return;}
                this.editable_text.opening=None;
                if this.editable_text.dirty(cx)||this.editable_text.saving()||!this.guard_switch(cx){return;}
                match result{
                    Ok((source,preferred,indentation))=>this.install_editable_text(source,preferred,indentation,window,cx),
                    Err(error)=>{this.report(Err(error),"");cx.notify();}
                }
            }));
        }).detach();cx.notify();Ok(())
    }
    fn install_editable_text(&mut self,source:EditableTextSource,preferred:Result<Option<TextEncoding>>,indent_preferred:Result<Option<EditorIndent>>,window:&mut Window,cx:&mut Context<Self>){
        let selected=preferred.as_ref().ok().copied().flatten();
        let encoding=selected.unwrap_or_else(||TextEncoding::default_for_bytes(source.bytes()));
        let decoded=source.decode(encoding).ok();
        let remember_encoding=selected.is_some()&&decoded.is_some();
        let initial=decoded.as_ref().map_or("",|d|d.text.as_str()).to_owned();
        let error=if decoded.is_none(){Some(i18n::text("reader.text.decode-failed").to_owned())}
            else if preferred.is_err(){Some(i18n::text("reader.text.preference-failed").to_owned())}else{None};
        let selected_indent=indent_preferred.as_ref().ok().copied().flatten();
        let indentation=selected_indent.unwrap_or_default();
        let indent_warning=indent_preferred.is_err().then(||i18n::text("reader.text.indent-preference-failed").to_owned());
        // The locked native highlighter currently contains only JSON.
        // Use an exact registered grammar, never the registry's fallback
        // for another language. No LSP process or external decorations
        // are admitted by opening a document.
        let grammar=crate::lsp_editor_native::available_grammar(source.path())
            .filter(|_|initial.lines().take(50_001).count()<=50_000);
        let input=cx.new(|cx|{
            let state=InputState::new(window,cx);
            let state=match grammar{
                Some(language)=>state.code_editor(language).line_number(false).searchable(false),
                None=>state.multi_line(true),
            };
            state.tab_size(indentation.native()).rows(20).soft_wrap(true).default_value(initial)
        });
        let id=Uuid::new_v4();
        cx.subscribe(&input,move|this,_,event,cx|{
            if matches!(event,gpui_component::input::InputEvent::Change){
                if let Some(doc)=this.editable_text.document.as_mut().filter(|d|d.id==id){
                    doc.update_dirty(cx);this.editable_text.lsp_launch.invalidate();
                    if let Some(lsp)=doc.lsp.as_mut(){
                        let text=doc.input.read(cx).value().to_string();
                        if lsp.change(text).is_err(){if let Some(lsp)=doc.lsp.take(){this.editable_text.lsp_retirement.track(lsp.retire());}}
                    }
                }
                cx.notify();
            }
        }).detach();
        // Cursor/selection movement notifies the InputState without a Change
        // event. Observe the actual editor so the footer follows its caret.
        cx.observe(&input,move|this,_,cx|{if this.editable_text.active()&&this.editable_text.stamp()==Some(id){cx.notify();}}).detach();
        let language=NativeLanguageChoice::new(source.path());
        self.close_active_view();self.mode=WorkbenchMode::Library;
        self.editable_text.clear();
        self.editable_text.document=Some(TextDocument{id,source:Arc::new(source),decoded,input,encoding,
            encoding_revision:Uuid::new_v4(),remember_encoding,indentation,indent_revision:Uuid::new_v4(),
            remember_indent:selected_indent.is_some(),indent_warning,editing:false,dirty:false,saving:false,error,language,lsp:None});
        self.editable_text.active=true;
        self.tabs.reveal_editable_text();cx.notify();
    }
    pub(super) fn activate_editable_text(&mut self,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.editable_text.has_tab(),"Text editor closed");
        if !self.editable_text.active(){
            anyhow::ensure!(self.guard_switch(cx),"{}",i18n::text("reader.text.finish-first"));
            self.close_active_view();self.mode=WorkbenchMode::Library;self.editable_text.active=true;
        }
        self.tabs.reveal_editable_text();cx.notify();Ok(())
    }
    pub(super) fn request_close_editable_text(&mut self,cx:&mut Context<Self>)->bool{
        if self.editable_text.saving(){self.report(Err(anyhow!(i18n::text("reader.text.saving"))),"");cx.notify();return false;}
        if self.editable_text.dirty(cx){
            if self.activate_editable_text(cx).is_ok(){self.editable_text.close_review=true;}
            cx.notify();return false;
        }
        self.editable_text.clear();cx.notify();true
    }
    pub(super) fn editable_text_window_may_close(&mut self,cx:&mut Context<Self>)->bool{
        if !self.editable_text.saving()&&!self.editable_text.dirty(cx){return true;}
        // App-close cannot bypass the dirty buffer. Bring the existing
        // editor to the foreground; never auto-save and never drop text.
        if self.editable_text.dirty(cx){
            if self.activate_editable_text(cx).is_ok(){self.editable_text.close_review=true;}
        }
        cx.notify();false
    }
    fn discard_editable_text(&mut self,id:Uuid,cx:&mut Context<Self>){
        if self.editable_text.close_review&&self.editable_text.document.as_ref().is_some_and(|d|d.id==id&&!d.saving){
            self.editable_text.clear();cx.notify();
        }
    }
    /// Right-click/encoding status menu uses only this actual current tab
    /// binding. A dirty or saving draft exposes no codec change choices.
    pub(super) fn editable_text_encoding_choices(&self,tab:Uuid,cx:&Context<Self>)->Option<(EditableTextEncodingStamp,&'static [TextEncoding])>{
        let doc=self.editable_text.document.as_ref().filter(|d|d.id==tab)?;
        if self.mode!=WorkbenchMode::Library||self.profiles.superseded_target().is_some()||self.profiles.transfer_active()||self.pending_native_review()||doc.saving||doc.exact_dirty(cx){return None;}
        Some((EditableTextEncodingStamp{id:tab,root:self.root.clone(),source:doc.source.clone(),revision:doc.encoding_revision},&TextEncoding::ALL))
    }
    pub(super) fn change_text_encoding(&mut self,stamp:&EditableTextEncodingStamp,encoding:TextEncoding,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let exact=self.editable_text_encoding_choices(stamp.id,cx).is_some_and(|(now,_)|
            now.root==stamp.root&&now.revision==stamp.revision&&Arc::ptr_eq(&now.source,&stamp.source));
        anyhow::ensure!(exact,"{}",i18n::text("reader.text.finish-first"));
        self.profiles.require_current()?;
        anyhow::ensure!(self.guard_switch(cx),"{}",i18n::text("reader.text.finish-first"));
        stamp.source.check_current()?;
        // Re-decode the exact owner-opened bytes; no conversion, file write
        // or preference mutation until strict decoding actually succeeds.
        let decoded=stamp.source.decode(encoding);
        self.activate_editable_text(cx)?;
        let Some(doc)=self.editable_text.document.as_mut().filter(|d|d.id==stamp.id&&d.encoding_revision==stamp.revision&&Arc::ptr_eq(&d.source,&stamp.source)&&!d.saving&&!d.exact_dirty(cx))else{
            anyhow::bail!("{}",i18n::text("reader.text.finish-first"));
        };
        match decoded{
            Ok(decoded)=>{
                stamp.source.check_current()?;
                // A real codec/source generation change retires the exact server binding.
                self.editable_text.lsp_launch.invalidate();
                if let Some(lsp)=doc.lsp.take(){self.editable_text.lsp_retirement.track(lsp.retire());}
                doc.input.update(cx,|s,cx|s.set_value(decoded.text.clone(),window,cx));
                doc.decoded=Some(decoded);doc.encoding=encoding;doc.encoding_revision=Uuid::new_v4();doc.remember_encoding=true;doc.dirty=false;doc.error=None;
                if EditableEncodingStore::open(&stamp.root).and_then(|store|store.write(&doc.source,encoding)).is_err(){
                    doc.error=Some(i18n::text("reader.text.preference-failed").into());
                }
            }
            Err(_)=>{doc.error=Some(i18n::text("reader.text.decode-failed").into());}
        }
        cx.notify();Ok(())
    }
    fn language_stamp(&self,doc:&TextDocument)->Option<LanguageStamp>{
        if !self.editable_text.active()||self.mode!=WorkbenchMode::Library||self.profiles.superseded_target().is_some()
            ||self.profiles.transfer_active()||self.pending_native_review()||doc.saving||doc.decoded.is_none()||doc.lsp.is_some()
            ||!matches!(language_for_path(doc.source.path()),FileLanguage::Ambiguous(_)){return None;}
        Some(LanguageStamp{id:doc.id,root:self.root.clone(),source:doc.source.clone(),encoding_revision:doc.encoding_revision,revision:doc.language.revision})
    }
    fn choose_native_language(&mut self,stamp:&LanguageStamp,language:LanguageId,cx:&mut Context<Self>)->Result<()>{
        let exact=self.editable_text.document.as_ref().and_then(|doc|self.language_stamp(doc)).is_some_and(|now|
            now.id==stamp.id&&now.root==stamp.root&&now.revision==stamp.revision&&now.encoding_revision==stamp.encoding_revision
            &&Arc::ptr_eq(&now.source,&stamp.source));
        anyhow::ensure!(exact,"{}",i18n::text("reader.text.finish-first"));
        self.profiles.require_current()?;stamp.source.check_current()?;
        let doc=self.editable_text.document.as_mut().context("Ordinary editor closed")?;
        anyhow::ensure!(doc.language.choose(doc.source.path(),stamp.revision,language),"Language choice changed");
        if doc.language.revision!=stamp.revision{self.editable_text.lsp_launch.invalidate();}
        // Do not replace InputState, modify the buffer, turn on a grammar
        // or launch language services. Future reviews compare this mode.
        cx.notify();Ok(())
    }
    fn indentation_stamp(&self,doc:&TextDocument)->Option<IndentStamp>{
        // Unlike encoding, indentation is an input behavior setting and
        // may change a dirty draft without touching its bytes or undo stack.
        if !self.editable_text.active()||self.mode!=WorkbenchMode::Library||self.profiles.superseded_target().is_some()
            ||self.profiles.transfer_active()||self.pending_native_review()||doc.saving||doc.decoded.is_none(){return None;}
        Some(IndentStamp{id:doc.id,root:self.root.clone(),source:doc.source.clone(),revision:doc.indent_revision})
    }
    fn change_indentation(&mut self,stamp:&IndentStamp,indent:EditorIndent,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let exact=self.editable_text.document.as_ref().and_then(|doc|self.indentation_stamp(doc)).is_some_and(|now|
            now.id==stamp.id&&now.root==stamp.root&&now.revision==stamp.revision&&Arc::ptr_eq(&now.source,&stamp.source));
        anyhow::ensure!(exact,"{}",i18n::text("reader.text.finish-first"));
        self.profiles.require_current()?;stamp.source.check_current()?;
        let Some(doc)=self.editable_text.document.as_mut().filter(|d|d.id==stamp.id&&d.indent_revision==stamp.revision&&!d.saving)else{return Ok(())};
        if doc.indentation!=indent{doc.input.update(cx,|state,cx|set_native_indentation(state,indent,window,cx));doc.indentation=indent;}
        doc.indent_revision=Uuid::new_v4();doc.remember_indent=true;
        doc.indent_warning=EditableEncodingStore::open_indent(&stamp.root).and_then(|store|store.write_indent(&doc.source,indent)).is_err()
            .then(||i18n::text("reader.text.indent-preference-failed").to_owned());
        // This is a UI behavior choice, not a document mutation: don't set
        // dirty, replace text or change the encoding/undo history.
        cx.notify();Ok(())
    }
    fn save_editable_text(&mut self,id:Uuid,cx:&mut Context<Self>){
        if self.profiles.transfer_active()||self.profiles.superseded_target().is_some(){return;}
        if !self.editable_text.dirty(cx){return;}
        let Some(doc)=self.editable_text.document.as_mut().filter(|d|d.id==id&&d.editing&&!d.saving)else{return};
        let Some(decoded)=doc.decoded.as_ref()else{return;};let draft=doc.input.read(cx).value().to_string();
        let source=doc.source.clone();let codec=decoded.clone();
        let remember=doc.remember_encoding;let indent=doc.indentation;let remember_indent=doc.remember_indent;let root=self.root.clone();
        // Atomic save can replace the reviewed physical source; no implicit LSP re-open.
        self.editable_text.lsp_launch.invalidate();
        if let Some(lsp)=doc.lsp.take(){self.editable_text.lsp_retirement.track(lsp.retire());}
        doc.saving=true;doc.error=None;
        let task=cx.background_executor().spawn(async move{
            let bytes=codec.encode_strict(&draft).map_err(|_|anyhow!(i18n::text("reader.text.encode-failed")))?;
            let (receipt,decoded)=source.save_encoded_text(&codec,&bytes,&draft,&||true)?;
            // Only a real successful source receipt can address the new
            // physical identity. Failure here must never undo that save or
            // turn a confirmed source write into an uncertain write.
            let preference_failed=remember&&EditableEncodingStore::open(&root).and_then(|store|store.write(&receipt,codec.encoding)).is_err();
            let indent_failed=remember_indent&&EditableEncodingStore::open_indent(&root).and_then(|store|store.write_indent(&receipt,indent)).is_err();
            Ok::<_,anyhow::Error>((receipt,decoded,preference_failed,indent_failed))
        });
        cx.spawn(async move|weak,cx|{
            let result=task.await;
            let _=weak.update(cx,|this,cx|{
                let Some(doc)=this.editable_text.document.as_mut().filter(|d|d.id==id&&d.saving)else{return};
                doc.saving=false;
                match result{
                    Ok((receipt,decoded,preference_failed,indent_failed))=>{
                        doc.source=Arc::new(receipt);doc.decoded=Some(decoded);doc.encoding_revision=Uuid::new_v4();doc.indent_revision=Uuid::new_v4();
                        doc.update_dirty(cx);doc.error=preference_failed.then(||i18n::text("reader.text.preference-save-failed").to_owned());
                        doc.indent_warning=indent_failed.then(||i18n::text("reader.text.indent-save-failed").to_owned());
                    },
                    Err(error)=>{doc.error=Some(format!("{error:#}"));doc.update_dirty(cx);}
                }
                // A receipt applies only to the exact tab and its saved
                // draft. Any newer input remains dirty; never auto-retry or
                // automatically close after a conflicted write.
                if !doc.dirty{this.editable_text.close_review=false;}
                cx.notify();
            });
        }).detach();cx.notify();
    }
    pub(super) fn render_editable_text(&self,cx:&mut Context<Self>)->AnyElement{
        let doc=self.editable_text.document.as_ref().expect("active editable text");
        let id=doc.id;let dirty=self.editable_text.dirty(cx);
        let transfer=self.profiles.transfer_active()||self.profiles.superseded_target().is_some();
        let editable=doc.decoded.is_some()&&EditableTextSource::can_save()&&!doc.saving&&!transfer;
        let mut toolbar=div().w_full().h(px(36.)).flex_shrink_0().flex().items_center().gap_2().px_3().border_b_1().border_color(rgb(design_system::LINE))
            .child(div().flex_1().min_w_0().text_sm().truncate().child(i18n::text("reader.text.ordinary")))
            .child(div().text_xs().flex_shrink_0().text_color(rgb(design_system::MUTED))
                .child(i18n::compact(if transfer{"reader.text.relocation-active"}else if !EditableTextSource::can_save(){"reader.text.unsupported"}else if doc.saving{"reader.text.saving"}else if dirty{"reader.text.unsaved"}else{"reader.text.local-only"})))
            .children(doc.lsp.as_ref().map(|lsp|div().text_xs().flex_shrink_0().text_color(rgb(design_system::MUTED))
                .child(lsp.label(&doc.input.read(cx).value().to_string()))))
            .child(Button::new("editable-text-edit").small().label(i18n::compact("reader.text.edit")).disabled(!editable||doc.editing)
                .on_click(cx.listener(move|this,_,window,cx|{
                    if this.profiles.transfer_active()||this.profiles.superseded_target().is_some(){return;}
                    if let Some(d)=this.editable_text.document.as_mut().filter(|d|d.id==id&&!d.saving&&d.decoded.is_some()&&EditableTextSource::can_save()){
                        d.editing=true;d.input.update(cx,|input,cx|input.focus(window,cx));cx.notify();
                    }
                })))
            .child(Button::new("editable-text-save").small().label(i18n::compact("reader.text.save")).disabled(!editable||!doc.editing||!dirty)
                .on_click(cx.listener(move|this,_,_,cx|this.save_editable_text(id,cx))));
        if self.editable_text.close_review{
            toolbar=toolbar.child(div().text_sm().child(i18n::text("reader.text.discard-question")))
                .child(Button::new("editable-text-keep").small().label(i18n::compact("reader.text.keep"))
                    .on_click(cx.listener(|this,_,_,cx|{this.editable_text.close_review=false;cx.notify();})))
                .child(Button::new("editable-text-discard").small().label(i18n::compact("reader.text.discard")).disabled(doc.saving)
                    .on_click(cx.listener(move|this,_,_,cx|this.discard_editable_text(id,cx))));
        }
        div().w_full().h_full().min_w_0().min_h_0().flex_1().flex().flex_col().bg(rgb(design_system::SURFACE)).overflow_hidden()
            .child(toolbar)
            .child(div().flex_1().min_h_0().min_w_0().w_full().child(Input::new(&doc.input).h_full().w_full().appearance(false).disabled(!doc.editing||!editable)))
            .children(doc.error.as_ref().map(|error|div().w_full().flex_shrink_0().px_3().text_sm().whitespace_normal().child(display_untrusted(error,1024))))
            .children(doc.indent_warning.as_ref().map(|warning|div().w_full().flex_shrink_0().px_3().text_sm().whitespace_normal().child(warning.clone())))
            .into_any_element()
    }

    /// Competes with the immutable publication status for the exact same
    /// Workbench footer slot. No secondary status bar or reserved height.
    pub(super) fn editable_text_status(&self,cx:&mut Context<Self>)->Option<Stateful<Div>>{
        if !self.editable_text.active()||self.mode!=WorkbenchMode::Library||self.profiles.superseded_target().is_some(){return None;}
        let doc=self.editable_text.document.as_ref()?;let weak=cx.weak_entity();
        let choices=self.editable_text_encoding_choices(doc.id,cx);
        let input=doc.input.read(cx);
        let position=if doc.editing&&doc.decoded.is_some(){let p=input.cursor_position();Some((p.line,p.character))}else{None};
        let cursor=cursor_label(position);
        let endings=doc.decoded.as_ref().map(|_|draft_endings(input.text().chunks()));
        // Use the actual editor's logical line count (its caret coordinates
        // also use LF), not inferred physical wrapping or syntax highlighting.
        let lines=doc.decoded.as_ref().map_or_else(||"—".into(),|_|input.text().lines_len().to_string());
        let line_label=i18n::format_text("reader.text-status.lines",&[("count",lines)]);
        let dirty=doc.exact_dirty(cx);
        let saved_size=editable_size(doc.source.bytes().len());
        let size=if dirty||doc.saving{i18n::format_text("reader.text.status-saved-size",&[("size",saved_size)])}else{saved_size};
        // This is the setting installed on the live native InputState
        // (both construction and explicit update), not inferred from text.
        let indent_stamp=self.indentation_stamp(doc);let indent_weak=weak.clone();
        let indent_focus=doc.editing.then(||input.focus_handle(cx));
        let indentation=Button::new("editable-text-indent").small().ghost().label(doc.indentation.label()).disabled(indent_stamp.is_none())
            .dropdown_menu(move|mut menu,_,_|{
                if let Some(focus)=&indent_focus{menu=menu.action_context(focus.clone());}
                if let Some(stamp)=&indent_stamp{
                    for setting in EditorIndent::ALL{
                        let stamp=stamp.clone();let weak=indent_weak.clone();
                        menu=menu.item(PopupMenuItem::new(setting.label()).on_click(move|_,window,app|{
                            let _=weak.update(app,|this,cx|{let result=this.change_indentation(&stamp,setting,window,cx);if let Err(e)=result{this.report(Err(e),"");}cx.notify();});
                        }));
                    }
                }menu
            });
        let language_control=match language_for_path(doc.source.path()){
            FileLanguage::Ambiguous(options)=>{
                let stamp=self.language_stamp(doc);let weak=weak.clone();let focus=doc.editing.then(||input.focus_handle(cx));
                let label=doc.language.confirmed.map_or_else(||i18n::compact("reader.lsp.choose-language"),LanguageId::display);
                Some(Button::new("editable-text-language").small().ghost().label(label).disabled(stamp.is_none())
                    .dropdown_menu(move|mut menu,_,_|{
                        if let Some(focus)=&focus{menu=menu.action_context(focus.clone());}
                        if let Some(stamp)=&stamp{for &language in options{
                            let stamp=stamp.clone();let weak=weak.clone();
                            menu=menu.item(PopupMenuItem::new(language.display()).on_click(move|_,_,app|{
                                let _=weak.update(app,|this,cx|{let result=this.choose_native_language(&stamp,language,cx);if let Err(e)=result{this.report(Err(e),"");}cx.notify();});
                            }));
                        }}menu
                    }))
            },_=>None,
        };
        let encoding=Button::new("editable-text-encoding").small().ghost().label(editable_encoding(doc.decoded.as_ref())).disabled(choices.is_none())
            .dropdown_menu(move|mut menu,_,_|{
                if let Some((stamp,choices))=&choices{
                    for &enc in *choices{
                        let weak=weak.clone();let stamp=stamp.clone();menu=menu.item(PopupMenuItem::new(enc.label()).on_click(move|_,window,app|{
                            let _=weak.update(app,|this,cx|{let result=this.change_text_encoding(&stamp,enc,window,cx);if let Err(e)=result{this.report(Err(e),"");}cx.notify();});
                        }));
                    }
                }menu
            });
        let ambiguous=language_control.is_some();
        let details=if ambiguous{format!("{}    {}",line_label,size)}else{format!("{}    {}    {}    {}",endings_label(endings),editable_language(doc.source.path()),line_label,size)};
        Some(div().id("editable-text-status").min_w_0().max_w(gpui::relative(0.60)).flex_shrink_0().overflow_hidden()
            .flex().items_center().gap_2().text_xs().text_color(rgb(design_system::MUTED))
            .child(div().flex_shrink_0().whitespace_nowrap().child(cursor))
            .child(indentation)
            .child(encoding)
            .children(ambiguous.then(||div().flex_shrink_0().child(endings_label(endings))))
            .children(language_control)
            .child(div().min_w_0().truncate().child(details)))
    }
}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn exact_native_language_choice_rejects_unknown_wrong_and_stale_header_selection(){
        let path=Path::new("header.h");let mut mode=NativeLanguageChoice::new(path);let first=mode.revision;
        assert_eq!(mode.confirmed,None);assert!(!mode.choose(path,first,LanguageId::Fortran));
        assert!(mode.choose(path,first,LanguageId::C));assert_eq!(mode.confirmed,Some(LanguageId::C));assert_ne!(mode.revision,first);
        assert!(!mode.choose(path,first,LanguageId::Cpp));let next=mode.revision;
        assert!(mode.choose(path,next,LanguageId::C));assert_eq!(mode.revision,next);
        assert!(mode.choose(path,next,LanguageId::Cpp));assert_eq!(mode.confirmed,Some(LanguageId::Cpp));assert_ne!(mode.revision,next);
        let mut known=NativeLanguageChoice::new(Path::new("main.C"));let rev=known.revision;
        assert_eq!(known.confirmed,Some(LanguageId::Cpp));assert!(!known.choose(Path::new("main.C"),rev,LanguageId::C));
        assert_eq!(NativeLanguageChoice::new(Path::new("source.sv")).confirmed,Some(LanguageId::SystemVerilog));
        assert_eq!(NativeLanguageChoice::new(Path::new("source.txt")).confirmed,None);
    }
    #[test]fn editable_text_dirty_tracks_saved_text_not_edit_mode_or_encoding_label(){
        let old=TextEncoding::Utf8.decode_strict("old\r\n".as_bytes()).unwrap();
        assert!(!draft_is_dirty(Some(&old),"old\r\n"));
        assert!(draft_is_dirty(Some(&old),"new\r\n"));
        assert!(!draft_is_dirty(Some(&old),"old\r\n")); // exact undo
        let saved=TextEncoding::Utf8.decode_strict("new\r\n".as_bytes()).unwrap();
        assert!(!draft_is_dirty(Some(&saved),"new\r\n"));
        assert!(draft_is_dirty(Some(&saved),"new\n")); // real byte-affecting edit
        assert!(!draft_is_dirty(None,""));
        assert_eq!(cursor_label(Some((2,14))),"Ln 3, Col 15");
        assert_eq!(cursor_label(None),"Ln —, Col —");
    }
    #[test]fn ordinary_text_relocation_rechecks_actual_rope_and_pending_save(){
        let decoded=TextEncoding::Utf8.decode_strict("old\r\n".as_bytes()).unwrap();
        let clean=gpui_component::input::Rope::from("old\r\n");
        let changed=gpui_component::input::Rope::from("unsaved\r\n");
        assert!(relocation_ready(draft_chunks_dirty(Some(&decoded),clean.chunks()),false));
        assert!(!relocation_ready(draft_chunks_dirty(Some(&decoded),changed.chunks()),false));
        assert!(!relocation_ready(draft_chunks_dirty(Some(&decoded),clean.chunks()),true));
        // Re-run the same actual buffer comparison at publication: a late
        // queued edit cannot inherit the previous clean preflight.
        assert!(!relocation_ready(draft_chunks_dirty(Some(&decoded),["old\r","\n","late"]),false));
    }
    #[test]fn editable_text_status_is_actual_rope_codec_and_saved_size(){
        assert_eq!(draft_endings(["a\r","\nb\r","\n"]),DraftEndings::Crlf);
        assert_eq!(draft_endings(["a\r","\nb\n"]),DraftEndings::Mixed);
        assert_eq!(draft_endings(["a\n","b\r"]),DraftEndings::Mixed);
        assert_eq!(draft_endings(["a\r","b\r"]),DraftEndings::Cr);
        assert_eq!(draft_endings(["a\n", "b"]),DraftEndings::Lf);
        assert_eq!(draft_endings([""]),DraftEndings::None);
        let rope=gpui_component::input::Rope::from("a\r\nb\r\n");
        assert_eq!(draft_endings(rope.chunks()),DraftEndings::Crlf);
        assert_eq!(rope.lines_len(),3);
        assert_eq!(editable_encoding(None),"—");
        let utf16=TextEncoding::Utf16Le.decode_strict(&[0xff,0xfe,0x41,0]).unwrap();
        assert_eq!(editable_encoding(Some(&utf16)),"UTF-16 LE BOM");
        assert_eq!(editable_size(1024),"1.02 kB");
        assert_eq!(editable_size(42),"42.00 B");
        assert_eq!(editable_language(Path::new("example.MD")),"Markdown");
        assert_eq!(editable_language(Path::new("example.TS")),"TypeScript");
        assert_eq!(editable_language(Path::new("example.hpp")),"C++ Header");
    }

    #[cfg(target_os="linux")]
    #[test]fn editable_text_remembers_exact_successful_codec_and_migrates_save()->Result<()>{
        let t=tempfile::tempdir()?;let library=t.path().join("library");std::fs::create_dir(&library)?;
        let folder=t.path().join("ordinary");std::fs::create_dir(&folder)?;
        let a=folder.join("a.txt");let b=folder.join("b.txt");
        let raw=TextEncoding::Gbk.encode_strict("中文\r\n",false)?;
        std::fs::write(&a,&raw)?;std::fs::write(&b,&raw)?;
        let source=EditableTextSource::open(&a,&library)?;
        let other=EditableTextSource::open(&b,&library)?;
        let directory=t.path().join("config");let store=EditableEncodingStore::new(directory.clone(),&library)?;
        assert_eq!(store.read(&source)?,None);assert!(!directory.exists());
        assert!(store.write(&source,TextEncoding::Utf8).is_err());assert!(!directory.exists());
        store.write(&source,TextEncoding::Gbk)?;
        assert_eq!(store.read(&EditableTextSource::open(&a,&library)?)?,Some(TextEncoding::Gbk));
        assert_eq!(store.read(&other)?,None);
        let records=std::fs::read_dir(&directory)?.collect::<std::io::Result<Vec<_>>>()?;
        assert_eq!(records.len(),1);assert_eq!(records[0].file_name().len(),64);
        assert_eq!(std::fs::read_to_string(records[0].path())?,"gbk\n");
        let original=source.decode(TextEncoding::Gbk)?;
        let (next,_)=source.save_encoded_text(&original,&original.encode_strict("新\r\n")?,"新\r\n",&||true)?;
        assert_eq!(store.read(&next)?,None);assert!(store.write(&source,TextEncoding::Gbk).is_err());
        store.write(&next,TextEncoding::Gbk)?;
        assert_eq!(store.read(&EditableTextSource::open(&a,&library)?)?,Some(TextEncoding::Gbk));
        assert_eq!(store.read(&other)?,None);
        assert_eq!(std::fs::read_dir(&folder)?.count(),2);
        std::fs::write(&a,b"different")?;
        assert!(store.write(&next,TextEncoding::Gbk).is_err());
        assert_eq!(store.read(&EditableTextSource::open(&a,&library)?)?,None);
        assert!(EditableEncodingStore::new(library.join("preferences"),&library).is_err());
        let alias=folder.join("..").join("library").join("preferences");
        assert!(EditableEncodingStore::new(alias,&library).is_err());
        assert!(!library.join("preferences").exists());
        Ok(())
    }

    #[test]fn native_indent_choices_map_to_actual_component_tab_size_without_text_conversion(){
        let two=EditorIndent::Spaces2.native();let four=EditorIndent::Spaces4.native();let tab=EditorIndent::Tab.native();
        assert_eq!((two.tab_size,two.hard_tabs),(2,false));
        assert_eq!((four.tab_size,four.hard_tabs),(4,false));
        assert!(tab.hard_tabs);
        assert_eq!(EditorIndent::default(),EditorIndent::Spaces2);
        for (setting,label) in [(EditorIndent::Spaces2,"Spaces: 2"),(EditorIndent::Spaces4,"Spaces: 4"),(EditorIndent::Tab,"Tab")]{
            assert_eq!(setting.label(),label);assert_eq!(EditorIndent::parse(setting.id()),Some(setting));
        }
        assert!(EditorIndent::parse("spaces-8").is_none());
    }
    #[cfg(target_os="linux")]
    #[test]fn indent_preference_is_distinct_per_exact_file_and_migrates_only_after_save()->Result<()>{
        let t=tempfile::tempdir()?;let library=t.path().join("library");std::fs::create_dir(&library)?;
        let folder=t.path().join("ordinary");std::fs::create_dir(&folder)?;
        let a=folder.join("a.ts");let b=folder.join("b.ts");
        let raw=b"const value = 1;\n";std::fs::write(&a,raw)?;std::fs::write(&b,raw)?;
        let source=EditableTextSource::open(&a,&library)?;let other=EditableTextSource::open(&b,&library)?;
        let encoding=EditableEncodingStore::new(t.path().join("encoding"),&library)?;
        let indentation=EditableEncodingStore::new(t.path().join("indentation"),&library)?;
        assert_eq!(indentation.read_indent(&source)?,None);
        indentation.write_indent(&source,EditorIndent::Spaces4)?;
        assert_eq!(std::fs::read(&a)?,raw);assert_eq!(source.bytes(),raw);
        assert_eq!(indentation.read_indent(&source)?,Some(EditorIndent::Spaces4));
        assert_eq!(indentation.read_indent(&other)?,None);
        assert_eq!(encoding.read(&source)?,None);
        indentation.write_indent(&source,EditorIndent::Tab)?;
        assert_eq!(indentation.read_indent(&source)?,Some(EditorIndent::Tab));
        let selected=source.decode(TextEncoding::Utf8)?;
        let edited="\tconst value = 2;\n";let bytes=selected.encode_strict(edited)?;
        let (receipt,_)=source.save_encoded_text(&selected,&bytes,edited,&||true)?;
        assert_eq!(indentation.read_indent(&receipt)?,None);
        assert!(indentation.write_indent(&source,EditorIndent::Spaces2).is_err());
        indentation.write_indent(&receipt,EditorIndent::Tab)?;
        assert_eq!(indentation.read_indent(&EditableTextSource::open(&a,&library)?)?,Some(EditorIndent::Tab));
        assert_eq!(std::fs::read(&a)?,bytes);
        assert_eq!(indentation.read_indent(&other)?,None);assert_eq!(encoding.read(&receipt)?,None);
        Ok(())
    }

}
