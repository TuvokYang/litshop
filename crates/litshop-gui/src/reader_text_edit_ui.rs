//! One ordinary editable-text tab in the actual native workbench. It is not
//! a literature Location: managed immutable attachments and their evidence
//! records remain unchanged. Switching to another document retains the
//! unsaved buffer; only an explicit Save can publish the selected file.
use super::*;
use gpui::AnyElement;
use gpui_component::{Sizable,Disableable,button::{Button,ButtonVariants},menu::{DropdownMenu,PopupMenuItem},input::RopeExt};
use litshop_core::editable_text::{EditableTextSource,EDITABLE_TEXT_TYPES,editable_text_language};
use litshop_publication::text_encoding::{TextEncoding,DecodedText};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct EditableTextTab{
    document:Option<TextDocument>,active:bool,opening:Option<Uuid>,close_review:bool,
}
struct TextDocument{
    id:Uuid,source:Arc<EditableTextSource>,decoded:Option<DecodedText>,input:Entity<InputState>,
    encoding:TextEncoding,encoding_revision:Uuid,remember_encoding:bool,editing:bool,dirty:bool,saving:bool,error:Option<String>,
}
/// Opaque native menu binding. Path/source identity cannot be reconstructed
/// from menu labels or transferred to a different root or editor receipt.
#[derive(Clone)]
pub(super) struct EditableTextEncodingStamp{
    id:Uuid,root:PathBuf,source:Arc<EditableTextSource>,revision:Uuid,
}
/// Host-only file preference, separate from all immutable attachment keys.
/// Contents are just one exact codec ID and the filename is only a digest.
struct EditableEncodingStore{directory:PathBuf,library:PathBuf}
impl EditableEncodingStore{
    fn new(directory:PathBuf,root:&Path)->Result<Self>{
        let library=std::fs::canonicalize(root)?;
        anyhow::ensure!(directory.is_absolute()&&!directory.starts_with(&library),"Ordinary text encoding preferences must stay outside the library");
        Ok(Self{directory,library})
    }
    fn open(root:&Path)->Result<Self>{
        Self::new(litshop_plugins::agent_profiles::default_registry_path()?.with_file_name("editable-text-encodings"),root)
    }
    fn checked_directory(&self,create:bool)->Result<Option<PathBuf>>{
        let mut ancestor=self.directory.as_path();
        loop{
            match std::fs::symlink_metadata(ancestor){
                Ok(md)=>{
                    anyhow::ensure!(md.is_dir()&&!preference_link(&md),"Invalid ordinary text preference directory");
                    let canonical=std::fs::canonicalize(ancestor)?;
                    anyhow::ensure!(!canonical.starts_with(&self.library)&&!canonical.ancestors().any(|p|p.join("units").is_dir()),"Preferences cannot be written in managed literature storage");
                    break;
                }
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{if !create{return Ok(None);}ancestor=ancestor.parent().context("No preference directory ancestor")?;}
                Err(e)=>return Err(e.into()),
            }
        }
        if create{std::fs::create_dir_all(&self.directory)?;}
        let md=std::fs::symlink_metadata(&self.directory)?;
        let directory=std::fs::canonicalize(&self.directory)?;
        anyhow::ensure!(md.is_dir()&&!preference_link(&md)&&!directory.starts_with(&self.library)
            &&!directory.ancestors().any(|p|p.join("units").is_dir()),"Invalid ordinary text preference directory");
        Ok(Some(directory))
    }
    fn read(&self,source:&EditableTextSource)->Result<Option<TextEncoding>>{
        use std::io::Read;
        let Some(directory)=self.checked_directory(false)?else{return Ok(None)};
        let path=directory.join(source.encoding_preference_key());
        let md=match std::fs::symlink_metadata(&path){Ok(md)=>md,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())};
        anyhow::ensure!(md.is_file()&&!preference_link(&md)&&md.len()<=64,"Invalid ordinary encoding preference");
        let mut text=String::new();std::fs::File::open(path)?.take(65).read_to_string(&mut text)?;
        anyhow::ensure!(text.len()<=64,"Invalid ordinary encoding preference");
        Ok(Some(TextEncoding::parse(text.trim()).context("Unknown ordinary text encoding preference")?))
    }
    fn write(&self,source:&EditableTextSource,encoding:TextEncoding)->Result<()>{
        use std::io::Write;
        // Keep this durable port independently strict even if a future host
        // caller forgets to validate the selected codec or current source.
        source.check_current()?;
        source.decode(encoding)?;
        let directory=self.checked_directory(true)?.context("Ordinary encoding preference directory unavailable")?;
        let target=directory.join(source.encoding_preference_key());
        match std::fs::symlink_metadata(&target){
            Ok(md)=>anyhow::ensure!(md.is_file()&&!preference_link(&md),"Invalid ordinary encoding preference"),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into())
        }
        let mut staging=tempfile::NamedTempFile::new_in(&directory)?;
        writeln!(staging,"{}",encoding.id())?;staging.as_file().sync_all()?;
        anyhow::ensure!(self.checked_directory(false)?.as_ref()==Some(&directory),"Ordinary encoding preference destination changed");
        staging.persist(&target).map_err(|e|e.error)?;
        Ok(())
    }
}
fn preference_link(md:&std::fs::Metadata)->bool{
    #[cfg(windows)]{
        use std::os::windows::fs::MetadataExt;
        md.file_type().is_symlink()||md.file_attributes()&0x400!=0
    }
    #[cfg(not(windows))]{md.file_type().is_symlink()}
}
impl EditableTextTab{
    pub(super) fn has_tab(&self)->bool{self.document.is_some()}
    pub(super) fn stamp(&self)->Option<Uuid>{self.document.as_ref().map(|d|d.id)}
    pub(super) fn active(&self)->bool{self.active&&self.document.is_some()}
    pub(super) fn dirty(&self,cx:&Context<Workbench>)->bool{self.document.as_ref().is_some_and(|d|d.exact_dirty(cx))}
    pub(super) fn saving(&self)->bool{self.document.as_ref().is_some_and(|d|d.saving)}
    pub(super) fn title(&self)->Option<String>{self.document.as_ref().map(|d|d.source.path().file_name().map(|v|v.to_string_lossy().into_owned()).unwrap_or_default())}
    pub(super) fn deactivate(&mut self){self.active=false;self.opening=None;}
    fn clear(&mut self){*self=Self::default();}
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
impl Workbench{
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
        let request=file_picker::Request::file().title(i18n::text("reader.text.open"))
            .filter(i18n::text("reader.text.files"),&extensions);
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
            Ok::<_,anyhow::Error>((source,preferred))
        });
        cx.spawn_in(window,async move|weak,cx|{
            let result=task.await;
            let _=cx.update(|window,app|weak.update(app,|this,cx|{
                if this.root!=root||this.editable_text.opening!=Some(ticket)||this.profiles.transfer_active()||this.profiles.superseded_target().is_some(){return;}
                this.editable_text.opening=None;
                if this.editable_text.dirty(cx)||this.editable_text.saving()||!this.guard_switch(cx){return;}
                match result{
                    Ok((source,preferred))=>this.install_editable_text(source,preferred,window,cx),
                    Err(error)=>{this.report(Err(error),"");cx.notify();}
                }
            }));
        }).detach();cx.notify();Ok(())
    }
    fn install_editable_text(&mut self,source:EditableTextSource,preferred:Result<Option<TextEncoding>>,window:&mut Window,cx:&mut Context<Self>){
        let selected=preferred.as_ref().ok().copied().flatten();
        let encoding=selected.unwrap_or_else(||TextEncoding::default_for_bytes(source.bytes()));
        let decoded=source.decode(encoding).ok();
        let remember_encoding=selected.is_some()&&decoded.is_some();
        let initial=decoded.as_ref().map_or("",|d|d.text.as_str()).to_owned();
        let error=if decoded.is_none(){Some(i18n::text("reader.text.decode-failed").to_owned())}
            else if preferred.is_err(){Some(i18n::text("reader.text.preference-failed").to_owned())}else{None};
        let input=cx.new(|cx|InputState::new(window,cx).multi_line(true).rows(20).soft_wrap(true).default_value(initial));
        let id=Uuid::new_v4();
        cx.subscribe(&input,move|this,_,event,cx|{
            if matches!(event,gpui_component::input::InputEvent::Change){
                if let Some(doc)=this.editable_text.document.as_mut().filter(|d|d.id==id){doc.update_dirty(cx);}
                cx.notify();
            }
        }).detach();
        // Cursor/selection movement notifies the InputState without a Change
        // event. Observe the actual editor so the footer follows its caret.
        cx.observe(&input,move|this,_,cx|{if this.editable_text.active()&&this.editable_text.stamp()==Some(id){cx.notify();}}).detach();
        self.close_active_view();self.mode=WorkbenchMode::Library;
        self.editable_text=EditableTextTab{document:Some(TextDocument{id,source:Arc::new(source),decoded,input,encoding,
            encoding_revision:Uuid::new_v4(),remember_encoding,editing:false,dirty:false,saving:false,error}),active:true,opening:None,close_review:false};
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
    fn save_editable_text(&mut self,id:Uuid,cx:&mut Context<Self>){
        if self.profiles.transfer_active()||self.profiles.superseded_target().is_some(){return;}
        if !self.editable_text.dirty(cx){return;}
        let Some(doc)=self.editable_text.document.as_mut().filter(|d|d.id==id&&d.editing&&!d.saving)else{return};
        let Some(decoded)=doc.decoded.as_ref()else{return;};let draft=doc.input.read(cx).value().to_string();
        let source=doc.source.clone();let codec=decoded.clone();
        let remember=doc.remember_encoding;let root=self.root.clone();
        doc.saving=true;doc.error=None;
        let task=cx.background_executor().spawn(async move{
            let bytes=codec.encode_strict(&draft).map_err(|_|anyhow!(i18n::text("reader.text.encode-failed")))?;
            let (receipt,decoded)=source.save_encoded_text(&codec,&bytes,&draft,&||true)?;
            // Only a real successful source receipt can address the new
            // physical identity. Failure here must never undo that save or
            // turn a confirmed source write into an uncertain write.
            let preference_failed=remember&&EditableEncodingStore::open(&root).and_then(|store|store.write(&receipt,codec.encoding)).is_err();
            Ok::<_,anyhow::Error>((receipt,decoded,preference_failed))
        });
        cx.spawn(async move|weak,cx|{
            let result=task.await;
            let _=weak.update(cx,|this,cx|{
                let Some(doc)=this.editable_text.document.as_mut().filter(|d|d.id==id&&d.saving)else{return};
                doc.saving=false;
                match result{
                    Ok((receipt,decoded,preference_failed))=>{doc.source=Arc::new(receipt);doc.decoded=Some(decoded);doc.encoding_revision=Uuid::new_v4();doc.update_dirty(cx);doc.error=preference_failed.then(||i18n::text("reader.text.preference-save-failed").to_owned());},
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
        // InputState's current tab-size getter is private in the locked
        // component. Do not guess Spaces or Tab Size from its contents.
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
        let details=format!("{}    {}    {}    {}",endings_label(endings),editable_language(doc.source.path()),line_label,size);
        Some(div().id("editable-text-status").min_w_0().max_w(gpui::relative(0.60)).flex_shrink_0().overflow_hidden()
            .flex().items_center().gap_2().text_xs().text_color(rgb(design_system::MUTED))
            .child(div().flex_shrink_0().whitespace_nowrap().child(cursor))
            .child(encoding)
            .child(div().min_w_0().truncate().child(details)))
    }
}

#[cfg(test)]mod tests{
    use super::*;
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
        Ok(())
    }

}
