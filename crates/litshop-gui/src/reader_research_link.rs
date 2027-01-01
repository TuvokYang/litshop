//! Link the clicked source to an explicitly chosen study. No session, tool grant,
//! draft, or attachment is sent/created by this operation.
use super::*;
use crate::owned_dialog::{self, DialogOwner, DialogSpec};
use crate::reader_tabs::Location;
use gpui_component::{Disableable,Sizable,button::Button};
use litshop_research::study_project::{default_project_base,list_project_paths,LiteratureSnapshot,ReferenceStatus,StudyProject};
use std::{cell::Cell,rc::Rc};

#[derive(Clone)]
struct Choice { root:PathBuf, id:String, name:String, generation:u64 }

// Selected/opened studies, not directory mtimes, alphabetical guesses or model recommendations.
// Bounded process-local cache; never enumerate the filesystem while building a menu.
#[derive(Default)]
struct Recent { entries:VecDeque<(PathBuf,Choice)> }
impl Recent {
    fn record(&mut self,lib:PathBuf,choice:Choice){
        self.entries.retain(|(k,c)|k!=&lib || c.id!=choice.id);
        self.entries.push_front((lib,choice));
        self.entries.truncate(128);
    }
    fn for_library<'a>(&'a self,lib:&'a Path)->impl Iterator<Item=&'a Choice>+'a{
        self.entries.iter().filter(move|(k,_)|k==lib).map(|(_,c)|c).take(5)
    }
}
fn recent()->&'static std::sync::Mutex<Recent>{
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Recent>>=std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}
pub(crate) fn note_open(library:&Path,root:&Path,s:&litshop_research::study_project::StudySnapshot){
    // Never record fixtures, custom import trees or unverified IDs as recent device studies.
    let Ok(base)=default_project_base().and_then(|p|Ok(std::fs::canonicalize(p)?)) else{return;};
    if root.parent()!=Some(&base) || root.file_name().and_then(|v|v.to_str())!=Some(s.id.as_str()){return;}
    let _=litshop_research::recent_studies::record(library,&s.id);
    if let Ok(mut cache)=recent().lock(){cache.record(library.to_owned(),Choice{root:root.to_owned(),id:s.id.clone(),name:s.name.clone(),generation:s.generation});}
}

// Called from the library-open background job. Resolve IDs against the actual
// catalogue, not stored paths/titles; missing/corrupt/deleted studies are skipped.
pub(super) fn restore(library:&Path)->Result<()> {
    let base=default_project_base()?;
    let ids=litshop_research::recent_studies::ids(library)?;
    let mut rows=Vec::new();
    for id in ids {
        let root=base.join(&id);
        if let Ok(store)=StudyProject::open(&root,library){if let Ok(s)=store.snapshot(){
            if s.id==id {rows.push(Choice{root:store.root().to_owned(),id,name:s.name,generation:s.generation});}
        }}
        if rows.len()==5{break;}
    }
    if let Ok(mut c)=recent().lock(){
        for r in rows{if !c.entries.iter().any(|(l,item)|l==library&&item.id==r.id){
            c.entries.push_back((library.to_owned(),r));
        }}
        c.entries.truncate(128);
    }
    Ok(())
}

fn candidates(base:&Path, library:&Path)->Result<Vec<Choice>> {
    let mut choices=Vec::new();
    for root in list_project_paths(base,library)? {
        // An unreadable project is not an eligible write target.
        if let Ok(snapshot)=StudyProject::open(&root,library).and_then(|p|p.snapshot()) {
            choices.push(Choice{root,id:snapshot.id,name:snapshot.name,generation:snapshot.generation});
        }
    }
    choices.sort_by(|a,b|a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok(choices)
}

fn citation(library:&Path,loc:&Location)->Result<LiteratureSnapshot> {
    let reader=litshop_core::LibraryReader::open(library)?;
    let first=reader.load(&loc.unit)?;
    let mut checked=reader.load_many_exact(&[(loc.unit.clone(),first.revision)],None,None)?;
    let m=checked.pop().context(i18n::text("study.source-unavailable"))?;
    anyhow::ensure!(m.id==loc.unit && !m.deleted && m.attachments.iter().any(|a|a.id==loc.attachment && a.version==loc.version),i18n::text("study.source-unavailable"));
    LiteratureSnapshot::from_manifest(&m)
}

fn publish(choice:&Choice,library:&Path,loc:&Location,reviewed:&LiteratureSnapshot)->Result<bool> {
    let doc=citation(library,loc)?;
    anyhow::ensure!(&doc==reviewed,i18n::text("study.stale"));
    let project=StudyProject::open(&choice.root,library)?;
    let s=project.snapshot()?;
    anyhow::ensure!(s.id==choice.id,i18n::text("study.stale"));
    let previous=s.references.iter().filter_map(|r|r.current().map(|v|(r,v))).find(|(_,v)|
        v.status!=ReferenceStatus::Detached && v.literature.unit_id==doc.unit_id);
    if previous.is_some_and(|(_,v)|v.status==ReferenceStatus::Attached && v.literature==doc){note_open(library,&choice.root,&s);return Ok(false);}
    anyhow::ensure!(s.generation==choice.generation,i18n::text("study.stale"));
    if let Some((reference,_))=previous {
        project.refresh(s.generation,&reference.id,doc)?;
    } else {project.link(s.generation,doc)?;}
    note_open(library,&choice.root,&s);
    Ok(true)
}

struct Picker {
    owner:DialogOwner<Workbench>,root:PathBuf,loc:Location,
    source:Option<LiteratureSnapshot>,rows:Vec<Choice>,selected:Option<usize>,
    search:Entity<InputState>,saving:Rc<Cell<bool>>, error:Option<&'static str>,
}

impl Workbench {
    pub(super) fn recent_reader_studies(&self)->Vec<(String,String)>{
        recent().try_lock().map(|c|c.for_library(&self.root).map(|r|(r.id.clone(),r.name.clone())).collect()).unwrap_or_default()
    }
    pub(super) fn link_reader_tab_to_study(&mut self,loc:&Location,id:&str,cx:&mut Context<Self>)->Result<()>{
        let root=self.root.clone();
        let mut choice=recent().lock().ok().and_then(|c|c.for_library(&root).find(|r|r.id==id).cloned()).context(i18n::text("study.stale"))?;
        let loc=loc.clone();let expected_root=root.clone();let project_id=choice.id.clone();
        let job=cx.background_executor().spawn(async move{
            let s=StudyProject::open(&choice.root,&root)?.snapshot()?;
            anyhow::ensure!(s.id==choice.id && s.name==choice.name,i18n::text("study.stale"));
            choice.generation=s.generation;
            let doc=citation(&root,&loc)?;publish(&choice,&root,&loc,&doc)
        });
        cx.spawn(async move|weak,cx|{
            let result=job.await;
            let _=weak.update(cx,|p,cx|{if p.root==expected_root{
                if matches!(result,Ok(true)){if let Some(a)=&p.embedded_agent{a.update(cx,|a,cx|a.reader_reference_changed(project_id,cx));}}
                p.report(result.map(|_|()),i18n::text("reader.research.linked"));cx.notify();
            }});
        }).detach();
        Ok(())
    }

    pub(super) fn add_reader_tab_to_research(&mut self,loc:&Location,w:&mut Window,cx:&mut Context<Self>)->Result<()> {
        let root=self.root.clone(); let loc=loc.clone(); let base=default_project_base()?;
        owned_dialog::open(w,cx,DialogSpec::new(i18n::text("reader.research.link"),420.,276.).under_titlebar().min_size(280.,180.).icon("research"),move|owner,w,cx:&mut Context<Picker>| {
            let save=Rc::new(Cell::new(false));let gate=save.clone();
            w.on_window_should_close(cx,move|w,cx|!gate.get() && owned_dialog::prepare_child_close(w,cx));
            let lib=root.clone(); let clicked=loc.clone();
            let job=cx.background_executor().spawn(async move {
                Ok::<_,anyhow::Error>((citation(&lib,&clicked)?,candidates(&base,&lib)?))
            });
            cx.spawn_in(w,async move|weak,cx|{
                let result=job.await;
                let _=cx.update(|_,app|{let _=weak.update(app,|p,cx|{
                    match result {Ok((doc,rows))=>{p.source=Some(doc);p.rows=rows;},Err(_)=>p.error=Some("study.source-unavailable")}
                    cx.notify();
                });});
            }).detach();
            let search=cx.new(|cx|InputState::new(w,cx).placeholder(i18n::text("reader.research.search")));
            cx.subscribe(&search, |p,_,event,cx|if matches!(event,gpui_component::input::InputEvent::Change){p.selected=None;cx.notify();}).detach();
            search.update(cx,|s,cx|s.focus(w,cx));
            Picker{owner,root,loc,search,source:None,rows:vec![],selected:None,saving:save,error:None}
        })?;
        Ok(())
    }
}

impl Picker {
    fn close(&self,w:&mut Window,cx:&mut Context<Self>){
        if !self.saving.get(){w.defer(cx,|w,cx|if owned_dialog::prepare_child_close(w,cx){w.remove_window()});}
    }
    fn apply(&mut self,w:&mut Window,cx:&mut Context<Self>){
        if self.saving.get(){return;}
        let Some(index)=self.selected else{return;};
        let Some(doc)=self.source.clone() else{return;};
        let Some(row)=self.rows.get(index) else{return;};
        let root=self.root.clone();
        if self.owner.update_entity(cx,|p,_|p.root==root && p.library.is_some()).ok()!=Some(true){self.error=Some("study.stale");cx.notify();return;}
        let choice=Choice{root:row.root.clone(),id:row.id.clone(),name:row.name.clone(),generation:row.generation};
        let location=self.loc.clone(); let project=choice.id.clone();
        self.saving.set(true);
        let job=cx.background_executor().spawn(async move {publish(&choice,&root,&location,&doc)});
        cx.spawn_in(w,async move|weak,cx|{let result=job.await;let _=cx.update(|w,app|{
            let _=weak.update(app,|p,cx|{
                p.saving.set(false);
                if let Ok(changed)=result{
                    let _=p.owner.update_entity(cx,|parent,cx|{
                        if changed {if let Some(agent)=&parent.embedded_agent{agent.update(cx,|a,cx|a.reader_reference_changed(project,cx));}}
                        cx.notify();
                    });
                    p.close(w,cx);
                } else {p.error=Some("study.stale");cx.notify();}
            });
        });}).detach();
        cx.notify();
    }
}
impl Render for Picker {
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement {
        let busy=self.saving.get();let query=self.search.read(cx).value().trim().to_lowercase();
        div().size_full().flex().flex_col().min_h_0().bg(rgb(design_system::SURFACE))
            .child(div().px_3().py_1().truncate().child(self.source.as_ref().map(|d|d.title.clone()).unwrap_or_default()))
            .child(div().px_3().pb_1().child(Input::new(&self.search).disabled(busy)))
            .child(div().id("reader-research-projects").min_h_0().flex_1().overflow_y_scroll().px_3()
                .children(self.rows.iter().enumerate().filter(|(_,r)|r.name.to_lowercase().contains(&query)).map(|(i,r)|{
                    let selected=self.selected==Some(i);
                    div().id(("reader-project",i)).px_2().h(px(28.)).flex().items_center().text_sm().rounded_sm()
                        .when(selected,|row|row.bg(rgb(design_system::ACCENT_HOVER)))
                        .hover(|row|row.bg(rgb(design_system::ACCENT_HOVER))).cursor_pointer()
                        .child(div().truncate().child(r.name.clone())).on_click(cx.listener(move|p,_,_,cx|{
                            if !p.saving.get(){p.selected=Some(i);cx.notify();}
                        }))
                })).children((self.source.is_some()&&self.rows.is_empty()).then(||muted(i18n::text("study.empty"))))
                .children(self.error.map(|k|muted(i18n::text(k)))))
            .child(div().w_full().flex().items_center().justify_end().gap_2().px_3().py_2()
                .child(Button::new("reader-link-apply").small().outline().disabled(busy||self.selected.is_none())
                    .label(i18n::compact("reader.research.apply")).on_click(cx.listener(|p,_,w,cx|p.apply(w,cx))))
                .child(Button::new("reader-link-cancel").small().outline().disabled(busy)
                    .label(i18n::compact("study.cancel")).on_click(cx.listener(|p,_,w,cx|p.close(w,cx)))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_clicked_attachment_is_idempotently_linked_to_only_selected_research()->Result<()>{
        let td=tempfile::tempdir()?; let libroot=td.path().join("library");
        let studies=td.path().join("studies");
        let mut lib=Library::open(&libroot)?;
        let unit=lib.create_with_metadata("Measured paper",litshop_core::Metadata{
            doi:Some("10.1234/ref".into()),url:Some("https://example.org/reference".into()),
            creators:vec!["A. Author".into()],..Default::default()
        })?;
        let file=td.path().join("paper.html");std::fs::write(&file,"<p>private body</p>")?;
        lib.add_attachment(&unit,&file)?;
        let m=lib.load(&unit)?;let a=&m.attachments[0];
        let loc=Location{unit:unit.clone(),attachment:a.id.clone(),version:a.version,
            title:"not the authoritative title".into(),cursor:crate::reader_tabs::Cursor::Publication{
                epub:false,streamed:false,chapter:1,offset:0,fragment:None}};
        let p=StudyProject::create(&studies,&libroot,"Selected","")?;
        let other=StudyProject::create(&studies,&libroot,"Not selected","")?;
        let row=candidates(&studies,&libroot)?.into_iter().find(|r|r.root==p.root()).unwrap();
        let doc=citation(&libroot,&loc)?;
        assert!(publish(&row,&libroot,&loc,&doc)?);
        assert!(!publish(&row,&libroot,&loc,&doc)?);
        let snapshot=StudyProject::open(p.root(),&libroot)?.snapshot()?;
        assert_eq!(snapshot.generation,row.generation+1);
        assert_eq!(snapshot.references.len(),1);assert!(other.snapshot()?.references.is_empty());
        let saved=&snapshot.references[0].current().unwrap().literature;
        assert_eq!(saved,&doc);assert_eq!(saved.title,"Measured paper");assert_eq!(saved.doi.as_deref(),Some("10.1234/ref"));
        let mut stale=loc;stale.version+=1;assert!(citation(&libroot,&stale).is_err());
        Ok(())
    }
    #[test]
    fn only_actual_visits_in_reverse_order_and_scoped_to_one_library(){
        let mut recent=Recent::default();let root=Path::new("A");
        for i in 0..8{recent.record(root.into(),Choice{root:PathBuf::new(),id:i.to_string(),name:i.to_string(),generation:1});}
        recent.record(root.into(),Choice{root:PathBuf::new(),id:"4".into(),name:"Again".into(),generation:2});
        assert_eq!(recent.for_library(root).map(|r|r.id.as_str()).collect::<Vec<_>>(),["4","7","6","5","3"]);
        assert!(recent.for_library(Path::new("B")).next().is_none());
    }
}
