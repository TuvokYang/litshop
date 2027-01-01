//! One ordinary editable-text tab in the actual native workbench. It is not
//! a literature Location: managed immutable attachments and their evidence
//! records remain unchanged. Switching to another document retains the
//! unsaved buffer; only an explicit Save can publish the selected file.
use super::*;
use gpui::AnyElement;
use gpui_component::{Sizable,Disableable,button::{Button,ButtonVariants},menu::{DropdownMenu,PopupMenuItem}};
use litshop_core::editable_text::EditableTextSource;
use litshop_publication::text_encoding::{TextEncoding,DecodedText};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct EditableTextTab{
    document:Option<TextDocument>,active:bool,opening:Option<Uuid>,close_review:bool,
}
struct TextDocument{
    id:Uuid,source:Arc<EditableTextSource>,decoded:Option<DecodedText>,input:Entity<InputState>,
    encoding:TextEncoding,editing:bool,dirty:bool,saving:bool,error:Option<String>,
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
#[cfg(test)]
fn draft_is_dirty(decoded:Option<&DecodedText>,draft:&str)->bool{decoded.is_some_and(|value|value.text!=draft)}
fn cursor_label(position:Option<(u32,u32)>)->String{
    position.map_or_else(||"L —    C —".into(),|(line,column)|format!("L {}    C {}",line.saturating_add(1),column.saturating_add(1)))
}
impl TextDocument{
    fn exact_dirty(&self,cx:&Context<Workbench>)->bool{
        let Some(decoded)=self.decoded.as_ref()else{return false;};
        // No allocation on cursor-only redraws. Compare the actual Rope
        // chunks to the exact last durable decoded bytes, not a queued event.
        let mut remaining=decoded.text.as_bytes();
        for chunk in self.input.read(cx).text().chunks(){
            if !remaining.starts_with(chunk.as_bytes()){return true;}
            remaining=&remaining[chunk.len()..];
        }
        !remaining.is_empty()
    }
    fn update_dirty(&mut self,cx:&Context<Workbench>){self.dirty=self.exact_dirty(cx);}
}
impl Workbench{
    pub(super) fn pick_editable_text(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        if self.editable_text.saving()||self.editable_text.dirty(cx){
            self.activate_editable_text(cx)?;
            anyhow::bail!("{}",i18n::text("reader.text.finish-first"));
        }
        anyhow::ensure!(self.guard_switch(cx),"{}",i18n::text("reader.text.finish-first"));
        let request=file_picker::Request::file().title(i18n::text("reader.text.open"))
            .filter(i18n::text("reader.text.files"),&["txt","md","markdown","html","htm","xhtml"]);
        self.pick_path(request,window,cx,|this,path,window,cx|this.begin_editable_text(path,window,cx))
    }
    fn begin_editable_text(&mut self,path:PathBuf,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(!self.editable_text.dirty(cx)&&!self.editable_text.saving()&&self.guard_switch(cx),"{}",i18n::text("reader.text.finish-first"));
        let root=self.root.clone();let protected=root.clone();let ticket=Uuid::new_v4();
        self.editable_text.opening=Some(ticket);
        let task=cx.background_executor().spawn(async move{EditableTextSource::open(&path,&protected)});
        cx.spawn_in(window,async move|weak,cx|{
            let result=task.await;
            let _=cx.update(|window,app|weak.update(app,|this,cx|{
                if this.root!=root||this.editable_text.opening!=Some(ticket){return;}
                this.editable_text.opening=None;
                if this.editable_text.dirty(cx)||this.editable_text.saving()||!this.guard_switch(cx){return;}
                match result{
                    Ok(source)=>this.install_editable_text(source,window,cx),
                    Err(error)=>{this.report(Err(error),"");cx.notify();}
                }
            }));
        }).detach();cx.notify();Ok(())
    }
    fn install_editable_text(&mut self,source:EditableTextSource,window:&mut Window,cx:&mut Context<Self>){
        let encoding=TextEncoding::default_for_bytes(source.bytes());
        let decoded=encoding.decode_strict(source.bytes()).ok().filter(|d|!d.text.contains('\0'));
        let initial=decoded.as_ref().map_or("",|d|d.text.as_str()).to_owned();
        let error=decoded.is_none().then(||i18n::text("reader.text.decode-failed").to_owned());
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
            editing:false,dirty:false,saving:false,error}),active:true,opening:None,close_review:false};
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
    fn change_text_encoding(&mut self,id:Uuid,encoding:TextEncoding,window:&mut Window,cx:&mut Context<Self>){
        if self.editable_text.dirty(cx){return;}
        let Some(doc)=self.editable_text.document.as_mut().filter(|d|d.id==id&&!d.saving)else{return};
        // Re-decode the exact owner-opened bytes; no conversion, no file
        // write, no data loss if the newly selected codec cannot decode.
        match encoding.decode_strict(doc.source.bytes()).and_then(|d|{
            anyhow::ensure!(!d.text.contains('\0'),"Text contains an unsupported null character");Ok(d)
        }){
            Ok(decoded)=>{
                doc.input.update(cx,|s,cx|s.set_value(decoded.text.clone(),window,cx));
                doc.decoded=Some(decoded);doc.encoding=encoding;doc.dirty=false;doc.error=None;
            }
            Err(_)=>{doc.error=Some(i18n::text("reader.text.decode-failed").into());}
        }
        cx.notify();
    }
    fn save_editable_text(&mut self,id:Uuid,cx:&mut Context<Self>){
        if !self.editable_text.dirty(cx){return;}
        let Some(doc)=self.editable_text.document.as_mut().filter(|d|d.id==id&&d.editing&&!d.saving)else{return};
        let Some(decoded)=doc.decoded.as_ref()else{return;};let draft=doc.input.read(cx).value().to_string();
        let source=doc.source.clone();let codec=decoded.clone();
        doc.saving=true;doc.error=None;
        let task=cx.background_executor().spawn(async move{
            let bytes=codec.encode_strict(&draft).map_err(|_|anyhow!(i18n::text("reader.text.encode-failed")))?;
            let decoded=codec.encoding.decode_strict(&bytes)?;
            anyhow::ensure!(decoded.text==draft&&decoded.bom==codec.bom,"Encoded text differs from reviewed text");
            let receipt=source.save(&bytes,&||true)?;
            Ok::<_,anyhow::Error>((receipt,decoded))
        });
        cx.spawn(async move|weak,cx|{
            let result=task.await;
            let _=weak.update(cx,|this,cx|{
                let Some(doc)=this.editable_text.document.as_mut().filter(|d|d.id==id&&d.saving)else{return};
                doc.saving=false;
                match result{
                    Ok((receipt,decoded))=>{doc.source=Arc::new(receipt);doc.decoded=Some(decoded);doc.update_dirty(cx);doc.error=None;},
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
        let id=doc.id;let weak=cx.weak_entity();let dirty=self.editable_text.dirty(cx);
        let editable=doc.decoded.is_some()&&EditableTextSource::can_save()&&!doc.saving;
        let mut toolbar=div().w_full().h(px(36.)).flex_shrink_0().flex().items_center().gap_2().px_3().border_b_1().border_color(rgb(design_system::LINE))
            .child(div().flex_1().min_w_0().text_sm().truncate().child(i18n::text("reader.text.ordinary")))
            .child(Button::new("editable-text-edit").small().label(i18n::compact("reader.text.edit")).disabled(!editable||doc.editing)
                .on_click(cx.listener(move|this,_,window,cx|{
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
        let position=if doc.editing&&doc.decoded.is_some(){let p=doc.input.read(cx).cursor_position();Some((p.line,p.character))}else{None};
        let cursor=cursor_label(position);
        let encoding=Button::new("editable-text-encoding").small().ghost().label(doc.encoding.label()).disabled(dirty||doc.saving)
            .dropdown_menu(move|mut menu,_,_|{
                for enc in TextEncoding::ALL{
                    let weak=weak.clone();menu=menu.item(PopupMenuItem::new(enc.label()).on_click(move|_,window,app|{
                        let _=weak.update(app,|this,cx|this.change_text_encoding(id,enc,window,cx));
                    }));
                }menu
            });
        div().w_full().h_full().min_w_0().min_h_0().flex_1().flex().flex_col().bg(rgb(design_system::SURFACE)).overflow_hidden()
            .child(toolbar)
            .child(div().flex_1().min_h_0().min_w_0().w_full().child(Input::new(&doc.input).h_full().w_full().appearance(false).disabled(!doc.editing||!editable)))
            .children(doc.error.as_ref().map(|error|div().w_full().flex_shrink_0().px_3().text_sm().whitespace_normal().child(display_untrusted(error,1024))))
            .child(div().w_full().h(px(28.)).flex_shrink_0().px_3().flex().items_center().gap_2().border_t_1().border_color(rgb(design_system::LINE))
                .child(div().flex_1().min_w_0().truncate().text_xs().child(i18n::text(if !EditableTextSource::can_save(){"reader.text.unsupported"}else if doc.saving{"reader.text.saving"}else if dirty{"reader.text.unsaved"}else{"reader.text.local-only"})))
                .child(div().text_xs().flex_shrink_0().whitespace_nowrap().child(cursor))
                .child(encoding))
            .into_any_element()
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
        assert_eq!(cursor_label(Some((2,14))),"L 3    C 15");
        assert_eq!(cursor_label(None),"L —    C —");
    }
}
