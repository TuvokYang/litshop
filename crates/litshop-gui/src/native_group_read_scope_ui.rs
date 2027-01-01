//! Native, owner-only scoped read draft for the existing group approval.
//! It selects exact capabilities and attached literature; no new grant or
//! provider process exists until the original reviewed group Apply succeeds.
use super::*;
use litshop_research::{
    delegated_run_policy::{DelegatedRoleReadSelection,ReviewedDelegatedReads},
    study_project::{LiteratureSnapshot,ReferenceEvent,ReferenceStatus,ReferenceVersion,StudyReference,StudySnapshot},
    MAX_RESEARCH_SCOPE_ITEMS,
};

pub(super) const READ_PAGE:usize=40;
#[derive(Clone,Default)]
pub(super) struct GroupReadDraft{
    allowed_project:BTreeSet<String>,allowed_literature:BTreeSet<String>,
    project_tools:BTreeSet<String>,literature_tools:BTreeSet<String>,literature_ids:BTreeSet<String>,
}
fn tool_label(name:&str)->Option<&'static str>{
    tool_presentation::TOOLS.iter().find(|t|t.name==name).map(|t|i18n::text(t.label))
}
impl GroupReadDraft{
    pub(super) fn new(mut allowed_project:BTreeSet<String>,mut allowed_literature:BTreeSet<String>)->Self{
        // An unknown/new capability must gain explicit semantic UI copy
        // before it can be selected. The canonical backend still enforces
        // the actual profile/role/transport ceiling.
        allowed_project.retain(|n|tool_label(n).is_some());
        allowed_literature.retain(|n|tool_label(n).is_some());
        Self{allowed_project,allowed_literature,..Default::default()}
    }
    pub(super) fn clear(&mut self){self.project_tools.clear();self.literature_tools.clear();self.literature_ids.clear();}
    fn supported(&self)->bool{!self.allowed_project.is_empty()||!self.allowed_literature.is_empty()}
    fn count(&self)->usize{self.project_tools.len()+self.literature_tools.len()}
    pub(super) fn valid(&self,attached:&BTreeSet<String>)->bool{
        self.project_tools.is_subset(&self.allowed_project)&&self.literature_tools.is_subset(&self.allowed_literature)
            &&self.literature_tools.is_empty()==self.literature_ids.is_empty()
            &&self.literature_ids.len()<=MAX_RESEARCH_SCOPE_ITEMS
            &&self.literature_ids.is_subset(attached)
    }
    pub(super) fn selection(&self,binding_id:&str)->Option<DelegatedRoleReadSelection>{
        (self.count()!=0).then(||DelegatedRoleReadSelection{binding_id:binding_id.into(),
            project_tools:self.project_tools.clone(),literature_tools:self.literature_tools.clone(),literature_ids:self.literature_ids.clone()})
    }
    fn toggle_tool(&mut self,name:&str,literature:bool,has_attached:bool){
        if literature{
            if !self.allowed_literature.contains(name)||!has_attached{return}
            if !self.literature_tools.remove(name){self.literature_tools.insert(name.into());}
            if self.literature_tools.is_empty(){self.literature_ids.clear();}
        }else if self.allowed_project.contains(name)&&!self.project_tools.remove(name){self.project_tools.insert(name.into());}
    }
    fn toggle_literature(&mut self,id:&str,attached:&BTreeSet<String>){
        if self.literature_tools.is_empty()||!attached.contains(id){return}
        if !self.literature_ids.remove(id)&&self.literature_ids.len()<MAX_RESEARCH_SCOPE_ITEMS{self.literature_ids.insert(id.into());}
    }
}

/// An exact retained unit may be referenced more than once. Ambiguous
/// revisions are intentionally not selectable: the owner first refreshes
/// the conflicting association; the backend independently does the same.
pub(super) fn attached_literature(snapshot:&StudySnapshot)->Vec<LiteratureSnapshot>{
    attached_from_refs(&snapshot.references)
}
fn attached_from_refs(references:&[StudyReference])->Vec<LiteratureSnapshot>{
    let mut rows:BTreeMap<String,LiteratureSnapshot>=BTreeMap::new();
    let mut conflicting=BTreeSet::new();
    for open in references.iter().filter_map(|r|r.current()).filter(|r|r.status==ReferenceStatus::Attached){
        let lit=&open.literature;
        if rows.get(&lit.unit_id).is_some_and(|old|old!=lit){conflicting.insert(lit.unit_id.clone());}
        rows.entry(lit.unit_id.clone()).or_insert_with(||lit.clone());
    }
    let mut rows=rows.into_values().filter(|a|!conflicting.contains(&a.unit_id)).collect::<Vec<_>>();
    rows.sort_by_cached_key(|a|(a.title.to_lowercase(),a.unit_id.clone()));
    rows
}
fn reference_status(status:ReferenceStatus)->&'static str{match status{
    ReferenceStatus::Attached=>"study.ref.attached",ReferenceStatus::Missing=>"study.ref.missing",ReferenceStatus::Detached=>"study.ref.detached",
}}
fn literature_title(lit:&LiteratureSnapshot)->String{
    let doi=lit.doi.as_ref().map(|v|format!(" · DOI {}",approval_visible(v))).unwrap_or_default();
    format!("{} · {} {}{}",approval_visible(&lit.title),i18n::text("study.graph.version"),lit.revision,doi)
}
fn literature_details(lit:&LiteratureSnapshot)->String{
    let mut rows=vec![literature_title(lit)];
    if !lit.creators.is_empty(){rows.push(lit.creators.iter().map(|v|approval_visible(v)).collect::<Vec<_>>().join(" · "));}
    let metadata=[lit.date.as_deref(),lit.publication.as_deref(),lit.item_type.as_deref(),lit.url.as_deref(),lit.result_seal_sha256.as_deref()]
        .into_iter().flatten().map(approval_visible).collect::<Vec<_>>();
    if !metadata.is_empty(){rows.push(metadata.join(" · "));}
    rows.join("\n")
}
fn reference_details(v:&ReferenceVersion)->String{
    let event=match v.event{ReferenceEvent::Link=>"study.event.link",ReferenceEvent::Refresh=>"study.event.refresh",ReferenceEvent::Replace=>"study.event.replace",
        ReferenceEvent::MarkMissing=>"study.event.missing",ReferenceEvent::Detach=>"study.event.detach"};
    format!("{} · {} · {} {}\n{}",i18n::text(reference_status(v.status)),i18n::text(event),i18n::text("study.native.group-read-ref-generation"),v.generation,literature_details(&v.literature))
}

/// Do not collapse distinct retained reference histories by unit id/title.
/// The visible ordinal distinguishes records without displaying UUIDs.
fn reference_disclosure(references:&[StudyReference],history:bool)->Vec<String>{
    let mut lines=Vec::new();
    for (i,r) in references.iter().enumerate(){
        lines.push(format!("{} {} · {} {}",i18n::text("study.native.group-read-reference"),i+1,i18n::text("study.history"),r.history.len()));
        if history{lines.extend(r.history.iter().map(reference_details));}
        else if let Some(v)=r.current(){lines.push(reference_details(v));}
    }
    lines
}

/// Match the immutable backend review to the exact displayed scope and
/// render its typed semantic contents. No tool JSON, UUIDs, profile ids,
/// hidden paths or arbitrary authorization text are displayed.
pub(super) fn reviewed_read_text(review:&ReviewedDelegatedReads,snapshot:&StudySnapshot,requested:&DelegatedRoleReadSelection)->Result<String>{
    use serde_json::json;
    anyhow::ensure!(review.selection()==requested,"Group read scope changed");
    let names=review.tool_definitions().iter().filter_map(|d|d["name"].as_str().map(str::to_owned)).collect::<BTreeSet<_>>();
    let expected=requested.project_tools.union(&requested.literature_tools).cloned().collect::<BTreeSet<_>>();
    anyhow::ensure!(names==expected&&review.tool_definitions().len()==names.len(),"Group read definitions changed");
    let scoped=review.owner_scope();
    let expected_library=if requested.literature_ids.is_empty(){serde_json::Value::Null}else{
        json!({"kind":"selected_items","approved_ids":requested.literature_ids})
    };
    anyhow::ensure!(scoped["mode"]=="project_associated_read_only"&&scoped["library_scope"]==expected_library
        &&scoped["workspace_scope"].is_null()&&scoped["todo_scope"].is_null()
        &&scoped["tools"]==json!(review.tool_definitions().iter().map(|v|&v["name"]).collect::<Vec<_>>()),"Group read owner scope differs");
    let actual=review.owner_project();
    anyhow::ensure!(actual["project_id"]==json!(snapshot.id)&&actual["generation"]==json!(snapshot.generation),"Group read project changed");
    let retained=snapshot.references.iter().filter_map(|r|r.current())
        .filter(|r|r.status==ReferenceStatus::Attached&&requested.literature_ids.contains(&r.literature.unit_id)).map(|r|&r.literature).collect::<Vec<_>>();
    anyhow::ensure!(actual["approved_literature"]==json!(retained)
        &&retained.iter().map(|s|s.unit_id.clone()).collect::<BTreeSet<_>>()==requested.literature_ids,"Group literature metadata changed");
    let mut lines=vec![format!("{} · {} {} · {} {}",i18n::text("study.native.group-read"),i18n::text("study.native.group-read-tools"),names.len(),
        i18n::text("study.native.group-read-literature"),requested.literature_ids.len())];
    for name in &names{
        lines.push(tool_label(name).context("Unpresented read tool")?.into());
    }
    if !requested.literature_ids.is_empty(){
        lines.push(i18n::text("study.native.group-read-literature").into());
        let mut seen=BTreeSet::new();
        lines.extend(retained.into_iter().filter(|v|seen.insert(v.unit_id.clone())).map(literature_details));
    }
    if requested.project_tools.contains("get_study_project"){
        anyhow::ensure!(actual["project_metadata"]==json!({"name":snapshot.name,"description":snapshot.description,"reference_count":snapshot.references.len()}),"Group project metadata changed");
        lines.push(format!("{}\n{}\n{} {}",approval_visible(&snapshot.name),approval_visible(&snapshot.description),i18n::text("study.references"),snapshot.references.len()));
    }
    if requested.project_tools.contains("list_study_references"){
        let disclosure=snapshot.references.iter().map(|r|json!({"id":r.id,"current":r.current(),"history_count":r.history.len()})).collect::<Vec<_>>();
        anyhow::ensure!(actual["current_references"]==json!(disclosure),"Group reference metadata changed");
        lines.push(i18n::text("agent.tool.study-list").into());
        lines.extend(reference_disclosure(&snapshot.references,false));
    }
    if requested.project_tools.contains("get_study_reference"){
        anyhow::ensure!(actual["reference_history"]==json!(snapshot.references),"Group reference history changed");
        lines.push(i18n::text("agent.tool.study-reference").into());
        lines.extend(reference_disclosure(&snapshot.references,true));
    }
    Ok(lines.join("\n"))
}
impl GroupScopeDialog{
    pub(super) fn render_role_reads(&self,index:usize,row:&GroupRoleChoice,cx:&mut Context<Self>)->Div{
        let reads=&row.reads;let count=reads.count();let expanded=self.read_open==Some(index);
        let summary=if count==0{i18n::text("study.native.group-lifecycle-only").to_owned()}else{
            format!("{} {} · {} {}",i18n::text("study.native.group-read-tools"),count,i18n::text("study.native.group-read-literature"),reads.literature_ids.len())
        };
        let mut section=div().w_full().min_w_0().flex().flex_col().gap_1();
        if !reads.supported(){return section.child(muted(summary));}
        section=section.child(div().id(("group-read-scope",index)).w_full().min_w_0().flex().items_center().gap_2().py_1().cursor_pointer()
            .hover(|d|d.bg(rgb(ds::HOVER)))
            .child(ds::icon(if expanded{"chevron-down"}else{"chevron-right"},ds::MUTED,14.))
            .child(div().text_sm().child(i18n::text("study.native.group-read")))
            .child(div().flex_1()).child(muted(summary))
            .on_click(cx.listener(move|this,_,w,cx|{
                if this.review.is_none()&&this.active.is_none()&&this.rows.get(index).is_some_and(|r|r.selected){
                    this.read_open=if this.read_open==Some(index){None}else{Some(index)};
                    this.read_limit=READ_PAGE;
                    this.read_search.update(cx,|input,cx|input.set_value("",w,cx));cx.notify();
                }
            })));
        if !expanded{return section}
        // Semantic names correspond to exact tools, not global permission
        // toggles. All selected rows are included in one owner group review.
        for (literature,options,key) in [(false,&reads.allowed_project,"study.native.group-read-project"),(true,&reads.allowed_literature,"study.native.group-read-literature")].into_iter(){
            if options.is_empty(){continue}
            let enabled=!literature||!self.read_attached.is_empty();
            section=section.child(muted(i18n::text(key)));
            for (i,name) in options.iter().enumerate(){
                let picked=if literature{reads.literature_tools.contains(name)}else{reads.project_tools.contains(name)};
                let name=name.clone();let label=tool_label(&name).unwrap_or_default();
                section=section.child(div().w_full().min_w_0().flex().items_center().gap_2().pl_2().py_1()
                    .child(ds::neutral_checkbox(gpui::SharedString::from(format!("group-read-tool-{index}-{literature}-{i}")),picked,enabled,label.into(),cx)
                        .when(enabled,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                            if this.review.is_none()&&this.active.is_none(){
                                let has_attached=!this.read_attached.is_empty();
                                if let Some(r)=this.rows.get_mut(index).filter(|r|r.selected){r.reads.toggle_tool(&name,literature,has_attached);cx.notify();}
                            }
                        }))))
                    .child(div().flex_1().min_w_0().text_sm().child(label)));
            }
            if literature&&!enabled{section=section.child(muted(i18n::text("study.native.group-no-attached")));}
        }
        if !reads.literature_tools.is_empty(){
            let filter=self.read_search.read(cx).value().trim().to_lowercase();
            let matches=self.read_attached.iter().filter(|a|filter.is_empty()||a.title.to_lowercase().contains(&filter)||a.doi.as_ref().is_some_and(|v|v.to_lowercase().contains(&filter))).collect::<Vec<_>>();
            section=section.child(div().flex().items_center().gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&self.read_search).w_full()))
                .child(muted(format!("{} / {}",reads.literature_ids.len(),self.read_attached.len()))));
            for (i,item) in matches.iter().take(self.read_limit).enumerate(){
                let id=item.unit_id.clone();let picked=reads.literature_ids.contains(&id);
                let enabled=picked||reads.literature_ids.len()<MAX_RESEARCH_SCOPE_ITEMS;
                let title=literature_title(item);
                section=section.child(div().w_full().min_w_0().flex().items_center().gap_2().pl_2().py_1()
                    .child(ds::neutral_checkbox(gpui::SharedString::from(format!("group-read-lit-{index}-{i}")),picked,enabled,title.clone().into(),cx)
                        .when(enabled,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                            if this.review.is_none()&&this.active.is_none(){
                                if let Some(r)=this.rows.get_mut(index).filter(|r|r.selected){r.reads.toggle_literature(&id,&this.read_attached_ids);cx.notify();}
                            }
                        }))))
                    .child(div().flex_1().min_w_0().text_sm().child(title)));
            }
            if matches.is_empty(){section=section.child(muted(i18n::text("agent.settings.no-matches")));}
            if matches.len()>self.read_limit{
                section=section.child(button("group-read-more",i18n::action("study.native.group-read-more")).on_click(cx.listener(|this,_,_,cx|{this.read_limit=this.read_limit.saturating_add(READ_PAGE);cx.notify();})));
            }
            if reads.literature_ids.is_empty(){section=section.child(muted(i18n::text("study.native.group-read-pick")));}
        }
        section
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn lit(id:&str,title:&str,revision:u64)->LiteratureSnapshot{
        LiteratureSnapshot{unit_id:id.into(),revision,title:title.into(),doi:None,url:None,creators:vec![],date:None,publication:None,item_type:None,result_seal_sha256:None}
    }
    fn reference(literature:LiteratureSnapshot,status:ReferenceStatus)->StudyReference{
        StudyReference{id:"fixture".into(),history:vec![ReferenceVersion{generation:1,status,event:ReferenceEvent::Link,literature}]}
    }
    #[test]
    fn read_draft_is_inert_and_rejects_outside_docs_or_unknown_tools(){
        let attached=BTreeSet::from(["attached".to_owned()]);
        let mut draft=GroupReadDraft::new(BTreeSet::from(["get_study_project".into()]),BTreeSet::from(["get_item".into()]));
        assert!(draft.valid(&attached)&&draft.selection("role").is_none());
        draft.toggle_tool("run_program",false,true);
        draft.toggle_tool("get_item",true,false);
        assert!(draft.selection("role").is_none(),"no hidden read/execute grant");
        draft.toggle_tool("get_study_project",false,true);
        assert!(draft.valid(&attached));
        draft.toggle_tool("get_item",true,true);
        assert!(!draft.valid(&attached),"literature tools require an explicit attached item");
        draft.toggle_literature("outside",&attached);assert!(!draft.valid(&attached));
        draft.toggle_literature("attached",&attached);assert!(draft.valid(&attached));
        let selection=draft.selection("role").unwrap();
        assert_eq!(selection.binding_id,"role");
        assert_eq!(selection.project_tools,BTreeSet::from(["get_study_project".to_owned()]));
        assert_eq!(selection.literature_tools,BTreeSet::from(["get_item".to_owned()]));
        assert_eq!(selection.literature_ids,BTreeSet::from(["attached".to_owned()]));
        draft.toggle_tool("get_item",true,true);
        assert!(draft.valid(&attached)&&draft.literature_ids.is_empty());
        draft.clear();
        assert!(draft.valid(&attached)&&draft.selection("role").is_none());
    }
    #[test]
    fn reference_review_keeps_titles_doi_status_and_distinct_duplicate_histories(){
        let mut metadata=lit("hidden-unit-id","原始论文",1);
        metadata.doi=Some("10.1234/exact".into());
        let mut first=reference(metadata.clone(),ReferenceStatus::Missing);
        first.id="hidden-reference-one".into();
        let mut changed=metadata.clone();changed.title="更正论文".into();changed.revision=2;
        first.history.push(ReferenceVersion{generation:2,status:ReferenceStatus::Attached,event:ReferenceEvent::Replace,literature:changed});
        let mut second=reference(metadata,ReferenceStatus::Detached);
        second.id="hidden-reference-two".into();
        let refs=[first,second];
        let all=reference_disclosure(&refs,true).join("\n");
        assert!(all.contains("原始论文")&&all.contains("更正论文")&&all.contains("10.1234/exact"));
        assert!(all.contains(i18n::text("study.ref.missing"))&&all.contains(i18n::text("study.ref.attached"))&&all.contains(i18n::text("study.ref.detached")));
        assert!(all.contains(i18n::text("study.event.replace")));
        assert!(all.contains(&format!("{} 1 · {} 2",i18n::text("study.native.group-read-reference"),i18n::text("study.history"))));
        assert!(all.contains(&format!("{} 2 · {} 1",i18n::text("study.native.group-read-reference"),i18n::text("study.history"))));
        assert!(!all.contains("hidden-unit-id")&&!all.contains("hidden-reference"));
        let current=reference_disclosure(&refs,false).join("\n");
        assert!(current.contains("更正论文")&&current.contains(i18n::text("study.ref.detached")));
        assert!(!current.contains(i18n::text("study.ref.missing")));
    }
    #[test]
    fn attached_selector_deduplicates_and_excludes_missing_detached_ambiguous_revisions(){
        let v=vec![
            reference(lit("ok","Selected",1),ReferenceStatus::Attached),
            reference(lit("ok","Selected",1),ReferenceStatus::Attached),
            reference(lit("ambiguous","Before",1),ReferenceStatus::Attached),
            reference(lit("ambiguous","After",2),ReferenceStatus::Attached),
            reference(lit("missing","Missing",1),ReferenceStatus::Missing),
            reference(lit("detached","Detached",1),ReferenceStatus::Detached),
        ];
        let items=attached_from_refs(&v);
        assert_eq!(items.len(),1);
        assert_eq!(items[0].unit_id,"ok");
    }
}
