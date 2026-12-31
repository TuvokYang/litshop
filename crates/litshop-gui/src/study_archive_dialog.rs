//! A separately owned .research dialog. The actual work runs on the
//! Workbench's sole Library writer; this view never creates a competing writer.
use super::*;
use crate::{owned_dialog::{self,DialogOwner,DialogSpec},file_picker,jobs};
use litshop_research::research_archive::{
    ArchiveProgress,ArchiveReview,export_research_with_result_guard,review_research_guarded_with_progress,restore_research_with_result_guard,
};
use gpui_component::button::{Button,ButtonVariants};
use std::sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}};

#[derive(Debug,Clone,Default)]
struct Progress{phase:String,files:u64,bytes:u64,total_files:Option<u64>,total_bytes:Option<u64>}
impl From<ArchiveProgress> for Progress{
    fn from(p:ArchiveProgress)->Self{Self{phase:p.phase.into(),files:p.files_done,bytes:p.bytes_done,total_files:p.files_total,total_bytes:p.bytes_total}}
}
#[derive(Clone)]
enum Operation {
    Export(project_review::ProjectBinding),
    Import,
}
enum Finished{Reviewed(ArchiveReview),Exported,Imported(PathBuf,ImportCompletion)}
/// Once restore has returned a project, every subsequent lookup is a
/// diagnostic. A failed warning/role metadata read cannot undo publication.
struct ImportCompletion{
    warnings:Option<Vec<String>>,
    roles:ImportedRoleReview,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum ImportedRoleReview{None,Review{unavailable:Option<usize>},Unknown}
fn imported_role_review(project:&StudyProject)->ImportedRoleReview{
    let Ok(snapshot)=project.snapshot()else{return ImportedRoleReview::Unknown};
    let routes=match project.role_routing(){Ok(r)=>r,Err(_)=>return ImportedRoleReview::Unknown};
    let bindings=routes.bindings(&snapshot);
    let active=bindings.iter().filter(|b|!b.retired&&b.role.profile_role().is_some()).collect::<Vec<_>>();
    if active.is_empty(){return ImportedRoleReview::None}
    let registry=litshop_plugins::agent_profiles::default_registry_path().and_then(|path|AgentRegistry::load(&path));
    let unavailable=registry.ok().map(|r|active.iter().filter(|b|{
        !r.profiles.iter().any(|p|p.id==b.profile_id&&b.role.allows_profile(p))
    }).count());
    // Matching IDs do not revive session/tool/graph authority on recovery.
    ImportedRoleReview::Review{unavailable}
}
fn import_completion_message(report:&ImportCompletion)->String{
    let mut lines=vec![i18n::text("study.archive.imported").to_owned()];
    match &report.warnings{
        Some(warnings) if !warnings.is_empty()=>{
            lines.push(i18n::format_text("study.archive.restore-warnings",&[("count",warnings.len().to_string())]));
        }
        None=>lines.push(i18n::text("study.archive.warnings-unavailable").into()),
        _=>{}
    }
    // Keep the actionable role notice before any optional detail; the
    // global notification inbox has a bounded display length.
    match report.roles{
        ImportedRoleReview::None=>{},
        ImportedRoleReview::Review{unavailable:Some(n)}=>{
            lines.push(i18n::text("study.archive.role-review").into());
            if n>0{
                lines.push(i18n::format_text("study.archive.roles-unavailable",&[("count",n.to_string())]));
            }
        }
        ImportedRoleReview::Review{unavailable:None}|ImportedRoleReview::Unknown=>{
            lines.push(i18n::text("study.archive.role-status-unavailable").into());
        }
    }
    if let Some(warnings)=report.warnings.as_ref(){
        lines.extend(warnings.iter().take(3).map(|w|crate::display_untrusted(w,160)));
        if warnings.len()>3{
            lines.push(i18n::format_text("study.archive.more-warnings",&[("count",(warnings.len()-3).to_string())]));
        }
    }
    lines.join("\n")
}
#[derive(Clone)]
struct Worker {
    cancel:Arc<AtomicBool>,
    progress:Arc<Mutex<Progress>>,
}
struct Dialog{
    owner:DialogOwner<AgentWindow>,
    writer:gpui::WeakEntity<crate::Workbench>,
    base:PathBuf,
    library:PathBuf,
    op:Operation,
    path:Entity<InputState>,
    picked:Option<(String,PathBuf)>,
    preview:Option<(PathBuf,ArchiveReview)>,
    worker:Option<Worker>,
    saving:std::rc::Rc<Cell<bool>>,
    error:Option<String>,
}
fn archive_path(raw:&str)->Result<PathBuf>{
    let p=PathBuf::from(raw);
    anyhow::ensure!(p.is_absolute()&&p.extension().is_some_and(|e|e=="research"),"{}",i18n::text("study.archive.require-path"));
    Ok(p)
}
pub(super) fn open(agent:&AgentWindow,export:bool,window:&mut Window,cx:&mut Context<AgentWindow>)->Result<()> {
    anyhow::ensure!(agent.conversation_navigation_enabled(),i18n::text("study.busy"));
    let writer=agent.project_ui.archive_owner.clone().ok_or_else(||anyhow!(i18n::text("study.archive.unavailable")))?;
    let library=agent.library_root.clone();
    let base=default_project_base()?;
    let op=if export{Operation::Export(agent.project_ui.current_binding().ok_or_else(||anyhow!(i18n::text("study.not-found")))?)}else{Operation::Import};
    let title=i18n::text(if export{"study.archive.export"}else{"study.archive.import"});
    owned_dialog::open(window,cx,DialogSpec::new(title,560.,340.).min_size(430.,290.).icon(if export{"export"}else{"import"}),move|owner,window,cx|{
        let path=cx.new(|cx|InputState::new(window,cx).placeholder("*.research"));
        let saving=std::rc::Rc::new(Cell::new(false));let veto=saving.clone();
        window.on_window_should_close(cx,move|window,cx|{
            if veto.get(){return false}
            file_picker::cancel(window);owned_dialog::prepare_child_close(window,cx)
        });
        cx.subscribe(&path,|d: &mut Dialog,_,event,cx|{
            if matches!(event,gpui_component::input::InputEvent::Change) {
                d.preview=None;d.error=None;cx.notify();
            }
        }).detach();
        Dialog{owner,writer,base,library,op,path,picked:None,preview:None,worker:None,saving,error:None}
    })?;
    Ok(())
}
/// Dedicated history repair for a committed research, not a second import.
pub(super) fn retry(agent:&mut AgentWindow,expected:&project_review::ProjectBinding,window:&mut Window,cx:&mut Context<AgentWindow>)->Result<()>{
    anyhow::ensure!(agent.conversation_navigation_enabled()&&agent.project_ui.current_binding().as_ref()==Some(expected),i18n::text("study.stale"));
    anyhow::ensure!(!agent.conversations.values().any(|c|c.sidebar_project().is_some_and(|p|p.id==expected.id&&p.root==expected.root)&&(c.busy||c.connected)),i18n::text("study.archive.history-stop-active"));
    anyhow::ensure!(litshop_research::research_archive::history_retry_pending_at(&expected.root),i18n::text("study.archive.history-unavailable"));
    agent.scheduler_ui.release_idle_for_archive(&expected.root)?;
    let writer=agent.project_ui.archive_owner.clone().ok_or_else(||anyhow!(i18n::text("study.archive.unavailable")))?;
    let expected=expected.clone();let library=agent.library_root.clone();
    let (tx,rx)=mpsc::sync_channel(1);
    writer.update(cx,move|wb,cx|{
        anyhow::ensure!(wb.root==library,i18n::text("study.stale"));
        wb.start_job(i18n::text("study.archive.history-retry"),true,move|lib,control|{
            let result=(||->Result<()>{
                let project=StudyProject::open(&expected.root,lib.root())?;
                let snapshot=project.snapshot()?;
                anyhow::ensure!(snapshot.id==expected.id&&snapshot.generation==expected.generation,i18n::text("study.stale"));
                litshop_research::research_archive::retry_history(&project,&||!control.cancelled())
            })();
            let _=tx.send(());
            // History is read-only. A generic actionable message avoids
            // exposing internal transcript/profile identifiers on errors.
            result.map(|_|jobs::Outcome{message:i18n::text("study.archive.history-done").into(),skip_refresh:true,..Default::default()})
                .map_err(|_|anyhow!(i18n::text("study.archive.history-retry-error")))
        },cx)
    })??;
    let executor=cx.background_executor().clone();
    cx.spawn_in(window,async move|weak,cx|loop{
        executor.timer(Duration::from_millis(150)).await;
        match rx.try_recv(){
            Err(mpsc::TryRecvError::Empty)=>continue,
            _=>{
                // Refresh the tree from committed state, including the
                // reconstructed read-only chat catalog. No selection change.
                let _=cx.update(|_,app|weak.update(app,|agent,cx|{
                    agent.refresh_project_tree();cx.notify();
                }));break
            }
        }
    }).detach();
    Ok(())
}
impl Dialog {
    fn path(&self,cx:&Context<Self>)->Result<PathBuf>{
        let raw=self.path.read(cx).value();
        match self.picked.as_ref().filter(|(shown,_)|shown==raw.as_ref()){
            Some((_,p))=>{archive_path(p.to_str().ok_or_else(||anyhow!(i18n::text("study.archive.require-path")))?)},
            None=>archive_path(raw.as_ref()),
        }
    }
    fn choose(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.worker.is_some()||file_picker::active(window){return}
        let request=match &self.op {
            Operation::Export(_)=>file_picker::Request::save().name("study.research"),
            Operation::Import=>file_picker::Request::file(),
        }.filter("Litshop research",&["research"]);
        let original=self.path.read(cx).value();
        let r=file_picker::request(request,window,cx,move|d,result,window,cx|{
            if d.worker.is_some()||!d.owner.is_current(cx)||d.path.read(cx).value()!=original{return}
            match result{
                Ok(Some(paths))=>if let Some(p)=paths.first(){
                    if let Some(s)=p.to_str(){
                        let shown=crate::path_display::visible_text(s);d.picked=Some((shown.clone(),p.clone()));
                        d.path.update(cx,|s,cx|s.set_value(shown,window,cx));d.preview=None;d.error=None;
                    }else{d.error=Some(i18n::text("study.archive.require-path").into());}
                },
                Ok(None)=>{},Err(e)=>d.error=Some(format!("{e:#}")),
            }
            cx.notify();
        });
        if let Err(e)=r{self.error=Some(format!("{e:#}"));cx.notify();}
    }
    fn finish_or_cancel(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if let Some(w)=&self.worker{w.cancel.store(true,Ordering::Release);cx.notify();return}
        self.close(window,cx);
    }
    fn close(&self,window:&mut Window,cx:&mut Context<Self>){
        if self.saving.get(){return}
        window.defer(cx,|window,cx|{file_picker::cancel(window);if owned_dialog::prepare_child_close(window,cx){window.remove_window();}});
    }
    fn start(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.worker.is_some()||file_picker::active(window){return}
        let path=match self.path(cx){Ok(v)=>v,Err(e)=>{self.fail(e,cx);return}};
        if let Operation::Export(binding)=&self.op{
            let ready=self.owner.update_entity(cx,|agent,_|{
                anyhow::ensure!(agent.conversation_navigation_enabled()&&agent.project_ui.current_binding().as_ref()==Some(binding),i18n::text("study.stale"));
                anyhow::ensure!(!agent.conversations.values().any(|c|c.sidebar_project().is_some_and(|p|p.id==binding.id&&p.root==binding.root)&&(c.busy||c.connected)),i18n::text("study.archive.stop-active"));
                agent.scheduler_ui.release_idle_for_archive(&binding.root)
            }).and_then(|r|r);
            if let Err(e)=ready{self.fail(e,cx);return}
        }
        let result_guard=match self.owner.update_entity(cx,|agent,_|agent.manager.result_guard()){Ok(v)=>v,Err(e)=>{self.fail(e,cx);return}};
        let op=self.op.clone();let library=self.library.clone();let base=self.base.clone();
        let digest=self.preview.as_ref().filter(|(p,_)|p==&path).map(|(_,r)|r.sha256.clone());
        let review_only=matches!(op,Operation::Import)&&digest.is_none();
        let progress=Arc::new(Mutex::new(Progress{phase:"starting".into(),..Default::default()}));
        let cancel=Arc::new(AtomicBool::new(false));
        let worker=Worker{cancel:cancel.clone(),progress:progress.clone()};
        let (tx,rx)=mpsc::sync_channel(1);
        let ui_path=path.clone();let result=if review_only {
            // Pure archive verification before owner confirmation; no writer.
            cx.background_executor().spawn(async move{
                let p=progress.clone();let mut report=move|v:ArchiveProgress|{if let Ok(mut x)=p.lock(){*x=v.into();}};
                let result=review_research_guarded_with_progress(&path,&||!cancel.load(Ordering::Acquire),&mut report).map(Finished::Reviewed);
                let result=if cancel.load(Ordering::Acquire){Err(anyhow!(i18n::text("study.archive.cancelled")))}else{result};
                let _=tx.send(result);
            }).detach();Ok(())
        }else{
            // Writing imports and read-consistent exports share the Workbench's
            // lifetime writer; no second library opener or async UI blocking.
            let result=self.writer.update(cx,move|wb,cx|{
                anyhow::ensure!(wb.root==library,"{}",i18n::text("study.stale"));
                let label=match op{Operation::Export(_)=>i18n::text("study.archive.export"),Operation::Import=>i18n::text("study.archive.import")};
                wb.start_job(label,true,move|lib,control|{
                    let guard=||!cancel.load(Ordering::Acquire)&&!control.cancelled();
                    let mut report=|p:ArchiveProgress|{
                        let view:Progress=p.into();
                        control.report(format!("{} · {} · {}",phase_text(&view.phase),view.files,byte_size(view.bytes)));
                        if let Ok(mut place)=progress.lock(){*place=view;}
                    };
                    let result=(||->Result<Finished>{
                        match op{
                            Operation::Export(binding)=>{
                                let p=StudyProject::open(&binding.root,lib.root())?;
                                let s=p.snapshot()?;
                                anyhow::ensure!(s.id.to_string()==binding.id&&s.generation==binding.generation,"{}",i18n::text("study.stale"));
                                export_research_with_result_guard(lib,&p,&path,&result_guard,&guard,&mut report)?;
                                Ok(Finished::Exported)
                            }
                            Operation::Import=>{
                                let digest=digest.ok_or_else(||anyhow!(i18n::text("study.archive.review-first")))?;
                                let p=restore_research_with_result_guard(lib,&path,&base,&digest,&result_guard,&guard,&mut report)?;
                                // Root and history are already committed. Do
                                // not convert non-authoritative diagnostic
                                // failures into a request to restore again.
                                let report=ImportCompletion{
                                    warnings:litshop_research::research_archive::restore_warnings(&p).ok(),
                                    roles:imported_role_review(&p),
                                };
                                Ok(Finished::Imported(p.root().to_path_buf(),report))
                            }
                        }
                    })();
                    // Send detailed local error to modal and the existing notify inbox.
                    let outcome=match &result{
                        Ok(Finished::Exported)=>Ok(jobs::Outcome{message:i18n::text("study.archive.exported").into(),skip_refresh:true,..Default::default()}),
                        Ok(Finished::Imported(_,report))=>Ok(jobs::Outcome::message(import_completion_message(report))),
                        Ok(Finished::Reviewed(_))=>Err(anyhow!("Unexpected archive state")),
                        Err(e)=>Err(anyhow!("{e:#}")),
                    };
                    let _=tx.send(result);outcome
                },cx)
            });
            result.and_then(|r|r)
        };
        if let Err(e)=result{self.fail(e,cx);return}
        self.worker=Some(worker);self.saving.set(true);self.error=None;
        let executor=cx.background_executor().clone();
        cx.spawn_in(window,async move|weak,cx| loop {
            executor.timer(Duration::from_millis(100)).await;
            let result=rx.try_recv();
            let finished=match result{
                Ok(r)=>Some(r),Err(mpsc::TryRecvError::Empty)=>None,Err(mpsc::TryRecvError::Disconnected)=>Some(Err(anyhow!("Archive worker stopped"))),
            };
            let done=finished.is_some();let path=ui_path.clone();
            let keep=cx.update(|window,app|weak.update(app,|d,cx|{
                if let Some(result)=finished{
                    d.worker=None;d.saving.set(false);
                    match result{
                        Ok(Finished::Reviewed(r))=>{d.preview=Some((path,r));}
                        Ok(Finished::Imported(_root,_warnings))=>{
                            let _=d.owner.update_entity(cx,|agent,cx|{
                                // Refresh only from committed project catalog, never
                                // alter the selection or move an extant project.
                                agent.refresh_project_tree();cx.notify();
                            });
                            d.close(window,cx);
                        }
                        Ok(Finished::Exported)=>d.close(window,cx),
                        Err(e)=>if review_only{d.fail(e,cx)}else{
                            if matches!(d.op,Operation::Import){
                                let _=d.owner.update_entity(cx,|agent,cx|{agent.refresh_project_tree();cx.notify();});
                            }
                            d.error=Some(format!("{e:#}"));
                        },
                    }
                }
                cx.notify();
            }));
            if done||!matches!(keep,Ok(Ok(()))){break}
        }).detach();cx.notify();
    }
    fn fail(&mut self,e:anyhow::Error,cx:&mut Context<Self>){
        let text=format!("{e:#}");self.error=Some(text.clone());
        let _=self.writer.update(cx,|wb,cx|{
            wb.notifications.record_from(crate::notify::Source::Research,&text,true,Instant::now());cx.notify();
        });
        cx.notify();
    }
}
fn byte_size(n:u64)->String{
    let (divisor,unit)=if n>=1<<30{(1<<30,"GiB")}else if n>=1<<20{(1<<20,"MiB")}else if n>=1<<10{(1<<10,"KiB")}else{return format!("{n} B")};
    format!("{:.2} {unit}",n as f64/divisor as f64)
}
impl Drop for Dialog{
    fn drop(&mut self){
        if let Some(w)=&self.worker{w.cancel.store(true,Ordering::Release);}
    }
}
fn phase_text(phase:&str)->&'static str{
    match phase{
        "export"=>i18n::text("study.archive.export"),
        "restore"=>i18n::text("study.archive.import"),
        "review"|"verify"|"inspect"=>i18n::text("study.archive.review"),
        _=>i18n::text("study.archive.processing"),
    }
}
impl Render for Dialog {
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let busy=self.worker.is_some();let export=matches!(self.op,Operation::Export(_));
        let path_valid=self.path(cx).is_ok();
        let preview=self.preview.as_ref().map(|(_,r)|r);
        let confirm=export||preview.is_some();
        let mut body=div().id("research-archive-content").flex_1().min_h_0().overflow_y_scroll().p_3().flex().flex_col().gap_2().text_sm()
            .child(div().flex().items_center().gap_2().child(div().flex_1().min_w_0().child(Input::new(&self.path).disabled(busy)))
                .child(ds::action("archive-browse","folder-open",i18n::action("agent.browse"),false).on_click(cx.listener(|d,_,w,cx|d.choose(w,cx)))));
        if let Operation::Export(binding)=&self.op{
            body=body.child(div().text_color(rgb(ds::MUTED)).child(approval_visible(&binding.name)));
        }
        if let Some(r)=preview{
            body=body.child(div().text_base().child(approval_visible(&r.name)))
                .child(format!("{} · {} · {} {}",r.files,byte_size(r.bytes),r.linked_literature.len(),i18n::text("study.archive.references")))
                .children(r.limitations.iter().chain(r.excluded.iter()).take(20).map(|s|div().text_xs().text_color(rgb(ds::MUTED)).child(approval_visible(s))))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("study.archive.no-overwrite")));
        }
        if let Some(w)=&self.worker{
            if let Ok(p)=w.progress.lock(){
                let done=if let Some(total)=p.total_bytes.filter(|v|*v>0){Some(p.bytes.min(total) as f32/total as f32)}else if let Some(total)=p.total_files.filter(|v|*v>0){Some(p.files.min(total) as f32/total as f32)}else{None};
                body=body.child(div().text_xs().child(phase_text(&p.phase)))
                    .child(format!("{} / {} · {}",p.files,p.total_files.map(|n|n.to_string()).unwrap_or_else(||"—".into()),byte_size(p.bytes)));
                if let Some(done)=done {body=body.child(div().h(px(4.)).w_full().bg(rgb(ds::LINE)).child(div().h_full().w(gpui::relative(done)).bg(rgb(ds::MUTED))));}
            }
        }
        body=body.children(self.error.as_ref().map(|s|div().text_xs().text_color(rgb(ds::DANGER)).child(approval_visible(s))));
        div().size_full().min_h_0().flex().flex_col().bg(rgb(ds::SURFACE)).child(body)
            .child(div().w_full().flex_shrink_0().flex().items_center().justify_end().gap_2().px_3().py_2()
                .child(Button::new("archive-cancel").small().outline().label(i18n::compact("study.cancel")).on_click(cx.listener(|d,_,w,cx|d.finish_or_cancel(w,cx))))
                .child(Button::new("archive-confirm").small().outline().disabled(busy||!path_valid||file_picker::active(window))
                    .label(i18n::compact(if confirm{"study.archive.apply"}else{"study.archive.review"})).on_click(cx.listener(|d,_,w,cx|d.start(w,cx)))))
    }
}

#[cfg(test)]
mod completion_tests{
    use super::*;

    #[test]
    fn durable_restore_with_unavailable_diagnostics_still_reports_imported(){
        let report=ImportCompletion{warnings:None,roles:ImportedRoleReview::Unknown};
        let message=import_completion_message(&report);
        assert!(message.starts_with(i18n::text("study.archive.imported")));
        assert!(message.contains(i18n::text("study.archive.warnings-unavailable")));
        assert!(message.contains(i18n::text("study.archive.role-status-unavailable")));
    }

    #[test]
    fn actual_mixed_warnings_and_rebind_requirement_remain_distinct(){
        let report=ImportCompletion{
            warnings:Some(vec!["Collection name conflict: Example".into(),"Dependency link unresolved".into(),"Another warning".into(),"Fourth warning".into()]),
            roles:ImportedRoleReview::Review{unavailable:Some(2)},
        };
        let message=import_completion_message(&report);
        assert!(message.starts_with(i18n::text("study.archive.imported")));
        assert!(message.contains(&i18n::format_text("study.archive.restore-warnings",&[("count","4".into())])));
        assert!(message.contains("Dependency link unresolved"));
        assert!(message.contains(&i18n::format_text("study.archive.roles-unavailable",&[("count","2".into())])));
        assert!(message.contains(&i18n::format_text("study.archive.more-warnings",&[("count","1".into())])));
        assert!(!message.contains("Fourth warning"));
        assert!(!message.contains(&i18n::format_text("study.archive.collection-conflicts",&[("count","4".into())])));
    }
}
