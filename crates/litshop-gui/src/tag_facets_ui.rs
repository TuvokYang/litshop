//! Independent sidebar tag selection. Never edit an advanced or saved query
//! draft; only compose an effective read query from the exact typed baseline.
use super::*;
use crate::design_system as ds;
use litshop_core::{TagFacetCursor,TagFacetPage,SearchQuery};
use std::collections::{BTreeMap,BTreeSet};

const PAGE:usize=100;
const MAX_SELECTED:usize=64;
fn folded(s:&str)->String{s.trim().to_lowercase()}
pub(super) fn effective_query(mut base:SearchQuery,tags:&[String])->Result<SearchQuery>{
    let mut seen=base.tags.iter().map(|s|folded(s)).collect::<BTreeSet<_>>();
    for tag in tags {
        let key=folded(tag);
        anyhow::ensure!(!key.is_empty()&&key.len()<=1024,"{}",crate::i18n::text("tag.filter.invalid"));
        if seen.insert(key){base.tags.push(tag.clone());}
    }
    anyhow::ensure!(base.tags.len()+base.collections.len()+base.creators.len()<=MAX_SELECTED,"{}",crate::i18n::text("tag.filter.limit"));
    Ok(base)
}
/// Metadata facets are exact AND predicates; source text/kind coverage and
/// bounded result absence alone are not sufficient evidence of exclusion.
fn metadata_excludes(metadata:&litshop_core::Metadata,query:&SearchQuery)->bool{
    [(&query.tags,&metadata.tags),(&query.collections,&metadata.collections),(&query.creators,&metadata.creators)].into_iter().any(|(required,actual)|{
        required.iter().any(|wanted|!actual.iter().any(|present|folded(present)==folded(wanted)))
    })
}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Binding{
    root:PathBuf,
    epoch:u64,
    collection:Option<String>,
    tags:Vec<String>,
    ids:Option<Vec<String>>,
    lookup:String,
}
pub(super) struct TagFacets {
    pub lookup:Entity<InputState>,
    pub root:PathBuf,
    selected:BTreeMap<String,String>,
    epoch:u64,
    binding:Option<Binding>,
    page:Option<TagFacetPage>,
    pending:bool,
    error:bool,
    paged:bool,
    pub search_phrase:bool,
}
impl TagFacets{
    pub fn new(root:PathBuf,lookup:Entity<InputState>)->Self{Self{
        root,lookup,selected:BTreeMap::new(),epoch:0,binding:None,page:None,pending:false,error:false,paged:false,search_phrase:false,
    }}
    pub fn tags(&self)->Vec<String>{self.selected.values().cloned().collect()}
    pub fn clear(&mut self){self.selected.clear();self.invalidate();}
    pub fn invalidate(&mut self){self.epoch=self.epoch.wrapping_add(1);self.page=None;self.binding=None;self.error=false;self.paged=false;}
    pub fn bind_root(&mut self,root:&Path){if self.root!=root{self.root=root.to_path_buf();self.clear();}}
}
impl Workbench {
    /// Counts are exact for the native projection; search counts describe
    /// distinct units in the bounded displayed result set, never all hits.
    pub(super) fn visible_unit_count_label(&self)->String{
        if let Some(hits)=&self.search_hits{
            let count=hits.iter().map(|h|h.item_id.as_str()).collect::<BTreeSet<_>>().len();
            format!("{} {}",count,crate::i18n::compact("tag.filter.shown"))
        }else{
            format!("{} {}",self.rows_total,crate::i18n::text(if self.rows_total==1{"footer.item"}else{"footer.items"}))
        }
    }
    pub(super) fn prune_inspector_by_facets(&mut self,query:&SearchQuery,cx:&mut Context<Self>){
        // Do not close an intentionally open reading/source view or discard a
        // draft. A row on another page is still a valid current selection.
        if self.reader.is_some()||self.publication.is_some()||self.media.is_some()||self.search_source.is_some()||self.rich_visible{return;}
        if query.tags.is_empty()&&query.collections.is_empty()&&query.creators.is_empty(){return;}
        let Some(id)=self.selected.as_deref() else{return;};
        // The current ordered page already proves membership; only verify an
        // off-page selection against its one native manifest.
        if self.search_hits.as_ref().map_or_else(||self.rows.iter().any(|(row,_)|row==id),|hits|hits.iter().any(|h|h.item_id==id)){return;}
        let excluded=self.lib().ok().and_then(|lib|lib.load(id).ok()).is_some_and(|m|!m.deleted&&metadata_excludes(&m.metadata,query));
        if !excluded||!self.guard_switch(cx){return;}
        self.picker_epoch=self.picker_epoch.wrapping_add(1);
        self.selected=None;self.item=None;
        self.desktop.invalidate_evidence_receipt();
        self.desktop.details=false;
        self.note_source_view=None;self.note_backlink_view=None;self.note_citation_picker=false;
        self.records.clear();self.note_history.clear();self.note_history_id=None;
        self.ocr_review=None;
        cx.notify();
    }
    fn tag_binding(&self,cx:&App)->Option<Binding>{
        if self.library.is_none()||self.job.is_some()||self.trash.open||self.search_pending||self.tag_facets.root!=self.root{return None;}
        let ids=self.search_hits.as_ref().map(|h|h.iter().map(|h|h.item_id.clone()).collect::<BTreeSet<_>>().into_iter().collect());
        Some(Binding{root:self.root.clone(),epoch:self.tag_facets.epoch,collection:self.stable_org.active_collection.clone(),tags:self.tag_facets.tags(),ids,lookup:self.tag_facets.lookup.read(cx).value().trim().to_owned()})
    }
    pub(super) fn schedule_tag_facets(&mut self,cx:&mut Context<Self>){
        self.tag_facets.bind_root(&self.root);
        let Some(binding)=self.tag_binding(cx) else {
            self.tag_facets.page=None;
            self.tag_facets.binding=None;
            return;
        };
        if self.tag_facets.binding.as_ref()==Some(&binding){return;}
        self.tag_facets.page=None;self.tag_facets.error=false;
        if !self.tag_facets.pending{self.begin_tag_facet_page(binding,None,cx);}
    }
    fn begin_tag_facet_page(&mut self,binding:Binding,after:Option<TagFacetCursor>,cx:&mut Context<Self>){
        if self.tag_facets.pending{return;}
        self.tag_facets.binding=Some(binding.clone());
        self.tag_facets.pending=true;self.tag_facets.error=false;self.tag_facets.paged=after.is_some();
        let request=binding.clone();
        let task=cx.background_executor().spawn(async move{
            let reader=litshop_core::LibraryReader::open(&request.root)?;
            reader.tag_facets_page(request.collection.as_deref(),&request.tags,request.ids.as_deref(),&request.lookup,after.as_ref(),PAGE)
        });
        cx.spawn(async move|weak,cx|{
            let reply=task.await;
            let _=weak.update(cx,|this,cx|{
                this.tag_facets.pending=false;
                if this.tag_binding(cx).as_ref()==Some(&binding)&&this.tag_facets.binding.as_ref()==Some(&binding){
                    match reply{
                        Ok(page)=>{this.tag_facets.page=Some(page);this.tag_facets.error=false;}
                        Err(_)=>{this.tag_facets.page=None;this.tag_facets.error=true;}
                    }
                }else{this.tag_facets.binding=None;this.tag_facets.page=None;}
                cx.notify();
            });
        }).detach();
    }
    fn set_sidebar_tag(&mut self,tag:Option<String>,cx:&mut Context<Self>)->Result<()> {
        anyhow::ensure!(self.library.is_some()&&self.job.is_none()&&!self.search_pending&&!self.trash.open,"{}",crate::i18n::text("tag.filter.busy"));
        self.tag_facets.bind_root(&self.root);
        let before=self.tag_facets.selected.clone();
        if let Some(tag)=tag{
            let key=folded(&tag);
            anyhow::ensure!(!key.is_empty()&&key.len()<=1024,"{}",crate::i18n::text("tag.filter.invalid"));
            if !self.tag_facets.selected.contains_key(&key){anyhow::ensure!(self.tag_facets.selected.len()<MAX_SELECTED,"{}",crate::i18n::text("tag.filter.limit"));}
            if self.tag_facets.selected.remove(&key).is_none(){self.tag_facets.selected.insert(key,tag);}
        }else{self.tag_facets.selected.clear();}
        let result=(||{
            if self.search_hits.is_some()||self.stable_org.active_saved.is_some(){
                let base=self.typed_query_baseline.clone().context(crate::i18n::text("tag.filter.invalid"))?;
                let effective=effective_query(base,&self.tag_facets.tags())?;
                self.execute_typed_query(effective,self.tag_facets.search_phrase,self.stable_org.active_saved.clone(),cx)
            }else{
                self.refresh_rows()?;
                let collection=self.stable_org.active_collection.as_deref().map(litshop_core::collection_membership_key).transpose()?.into_iter().collect();
                self.prune_inspector_by_facets(&SearchQuery{collections:collection,tags:self.tag_facets.tags(),..Default::default()},cx);
                Ok(())
            }
        })();
        if result.is_err(){self.tag_facets.selected=before;}
        self.tag_facets.invalidate();
        cx.notify();
        result
    }
    pub(super) fn render_tag_facets(&self,open:bool,cx:&mut Context<Self>)->Div{
        use crate::desktop_ui::library_section_layout as sections;
        let available=self.library.is_some()&&self.job.is_none()&&!self.search_pending&&!self.trash.open;
        let binding=self.tag_binding(cx);
        let current=self.tag_facets.binding.as_ref()==binding.as_ref()&&binding.is_some();
        let page=self.tag_facets.page.as_ref().filter(|_|current);
        let selected=&self.tag_facets.selected;
        let shown=self.search_hits.is_some();
        let header=div().w_full().h(px(sections::HEADER)).min_w_0().flex_shrink_0().flex().items_center().gap_1().px_1()
            .child(ds::section_title("library-section-tags",crate::i18n::action("tag.filter.title"),open,true)
                .on_click(cx.listener(|this,_,_,cx|this.toggle_library_section(sections::TAGS,cx))))
            .children((!selected.is_empty()).then(||div().rounded_sm().bg(rgb(ds::SELECTED)).px_1().text_xs().child(selected.len().to_string())))
            .children(open.then_some(page).flatten().map(|p|div().id("tag-facet-count").text_xs().text_color(rgb(ds::MUTED)).child(format!("{} {}",p.matching_units,crate::i18n::compact(if self.search_hits.is_some(){"tag.filter.shown"}else{"tag.filter.units"}))).tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(SharedString::from(crate::i18n::text(if shown{"tag.filter.shown"}else{"tag.filter.units"}))).build(window,cx))))
            .children((available&&!selected.is_empty()).then(||ds::action("tag-facet-reset","close",crate::i18n::action("tag.filter.reset"),false).on_click(cx.listener(|this,_,_,cx|{let result=this.set_sidebar_tag(None,cx);this.report(result,"");cx.notify();}))));
        let selected_rows=div().id("tag-selected-chips").w_full().min_w_0().max_h(px(48.)).flex_shrink_0().overflow_y_scroll().flex().flex_wrap().gap_1().px_1()
            .children(selected.iter().enumerate().map(|(i,(_,tag))|{
                let tag=tag.clone();
                div().id(("tag-selected-chip",i)).tab_index(0).h(px(21.)).min_w_0().max_w(gpui::relative(1.)).flex().items_center().gap_1().bg(rgb(ds::ACCENT_HOVER)).rounded_sm().px_1().text_xs().cursor_pointer()
                    .child(div().min_w_0().truncate().child(display_untrusted(&tag,80)))
                    .child(ds::icon("close",ds::ACCENT,12.))
                    .when(available,|d|d.on_click(cx.listener(move|this,_,_,cx|{let result=this.set_sidebar_tag(Some(tag.clone()),cx);this.report(result,"");cx.notify();})))
            }));
        // The resizable section owns the available width and height. In
        // GPUI a nested flex/overflow column without an explicit relative
        // width can shrink to a single CJK glyph even in a 200px sidebar.
        // Fill the allocated width, not an assumed pixel width. The body
        // grows inside the section and keeps its lookup/footer reachable.
        div().w_full().min_h_0().min_w_0().flex_1().flex().flex_col().overflow_hidden()
            .child(header)
            .children(open.then(||div().w_full().flex_1().min_h_0().min_w_0().flex().flex_col().gap_1().px_1().overflow_hidden()
            .children((!selected.is_empty()).then_some(selected_rows))
            .child(div().id("scoped-tags-scroll").w_full().min_w_0().flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(1.))
                .children(page.into_iter().flat_map(|p|p.values.iter()).enumerate().map(|(i,t)|{
                    let tag=t.value.clone();let active=selected.contains_key(&folded(&tag));
                    div().id(("scoped-tag-row",i)).tab_index(0).w_full().min_w_0().h(px(23.)).px_1().flex_shrink_0().flex().items_center().gap_1().rounded_sm().cursor_pointer()
                        .bg(rgb(if active{ds::SELECTED}else{ds::SIDEBAR})).hover(|s|s.bg(rgb(ds::HOVER))).focus(|s|s.border_1().border_color(rgb(ds::ACCENT)))
                        .child(ds::icon(if active{"check"}else{"bookmark"},if active{ds::ACCENT}else{ds::MUTED},13.))
                        .child(div().flex_1().min_w_0().truncate().text_xs().child(display_untrusted(&tag,150)))
                        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(t.count.to_string()))
                        .when(available,|d|d.on_click(cx.listener(move|this,_,_,cx|{let result=this.set_sidebar_tag(Some(tag.clone()),cx);this.report(result,"");cx.notify();})))
                }))
                .children((current&&self.tag_facets.error).then(||div().w_full().min_w_0().flex_shrink_0().text_xs().px_1().text_color(rgb(ds::DANGER)).child(crate::i18n::text("tag.filter.unavailable"))))
                .children((available&&page.is_none()&&!self.tag_facets.error).then(||div().w_full().min_w_0().flex_shrink_0().text_xs().px_1().text_color(rgb(ds::MUTED)).child(crate::i18n::compact("tag.filter.loading"))))
                .children(page.filter(|p|p.values.is_empty()).map(|_|div().w_full().min_w_0().flex_shrink_0().text_xs().px_1().text_color(rgb(ds::MUTED)).child(crate::i18n::text("tag.filter.empty")))))
            .child(div().id("tag-facet-lookup-row").w_full().min_w_0().h(px(32.)).flex_shrink_0().flex().items_center().gap_1()
                .child(div().flex_1().min_w_0().child(Input::new(&self.tag_facets.lookup).appearance(true).w_full()))
                .children((current&&self.tag_facets.paged&&available&&!self.tag_facets.pending).then(||ds::action("tag-facet-first","chevron-left",crate::i18n::action("tag.filter.first"),false).on_click(cx.listener(|this,_,_,cx|{if let Some(binding)=this.tag_binding(cx){this.begin_tag_facet_page(binding,None,cx);}cx.notify();}))))
                .children(page.and_then(|p|p.next.clone()).filter(|_|available&&!self.tag_facets.pending).map(|cursor|ds::action("tag-facet-next","chevron-right",crate::i18n::action("tag.filter.next"),false).on_click(cx.listener(move|this,_,_,cx|{if let Some(binding)=this.tag_binding(cx){this.begin_tag_facet_page(binding,Some(cursor.clone()),cx);}cx.notify();}))))
                .children((current&&self.tag_facets.error&&available).then(||ds::action("tag-facet-retry","refresh",crate::i18n::action("tag.filter.retry"),false).on_click(cx.listener(|this,_,_,cx|{this.tag_facets.invalidate();cx.notify();})))))))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn inspector_exclusion_requires_exact_metadata_not_absence_from_displayed_page(){
        let m=litshop_core::Metadata{tags:vec!["Alpha".into(),"Beta".into(),"a;literal".into()],collections:vec!["collection-one".into()],..Default::default()};
        let full=SearchQuery{tags:vec!["ALPHA".into(),"BETA".into(),"a;literal".into()],collections:vec!["collection-one".into()],text:"unindexed text".into(),limit:1,..Default::default()};
        assert!(!metadata_excludes(&m,&full));
        assert!(metadata_excludes(&m,&SearchQuery{tags:vec!["alpha".into(),"Gamma".into()],..Default::default()}));
        assert!(metadata_excludes(&m,&SearchQuery{collections:vec!["collection-two".into()],..Default::default()}));
        assert!(metadata_excludes(&m,&SearchQuery{tags:vec!["a".into(),"literal".into()],..Default::default()}));
    }
    #[test]
    fn typed_query_preserved_and_sidebar_tags_are_exact(){
        let base=SearchQuery{text:"  exact phrase  ".into(),tags:vec!["A;B".into(),"ALPHA".into()],collections:vec!["stable".into()],creators:vec!["Creator".into()],limit:13,..Default::default()};
        let out=effective_query(base.clone(),&["alpha".into(),"Beta;Literal".into()]).unwrap();
        assert_eq!(out.tags,["A;B","ALPHA","Beta;Literal"]);
        assert_eq!(base.tags,["A;B","ALPHA"]);
        assert_eq!(out.text,base.text);assert_eq!(out.collections,base.collections);assert_eq!(out.creators,base.creators);assert_eq!(out.limit,13);
    }
}
