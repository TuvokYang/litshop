//! Read-only dashboard layout. Dependency edges are derived from the verified
//! scheduler projection; no node or edge can authorize dispatch.
use super::*;
use litshop_research::study_scheduler::{StudyDashboard,StudyTask,TaskStatus,TodoStatus};
use litshop_research::effective_work::{EffectiveWorkSummary,WorkCoverage};
use super::work_cache::{WorkCache,WorkLookup,WorkOwner};

const CARD_W:f32=164.;
const BOARD_CANVAS_MIN_W:f32=1200.;
const X_STEP:f32=188.;
const LAYER_GAP:f32=38.;
const PAD:f32=12.;
const CARD_PAD:f32=8.;
const CARD_GAP:f32=4.;
const TITLE_H:f32=20.;
const STATUS_H:f32=26.;
const TODO_H:f32=18.;
const TIMING_LINE_H:f32=16.;
const TIMING_H:f32=3.*TIMING_LINE_H;
const METRIC_LINE_H:f32=16.;
const METRIC_ROW_GAP:f32=3.;
const METRIC_GRID_H:f32=4.*2.*METRIC_LINE_H+3.*METRIC_ROW_GAP;
fn card_height(has_todo:bool,has_metrics:bool)->f32{
    // Border and padding included. Every child has the same exact fixed
    // height used by this geometry; the last metrics cannot cross the border.
    2.+2.*CARD_PAD+TITLE_H+CARD_GAP+STATUS_H+CARD_GAP+TIMING_H
        +if has_todo{TODO_H+CARD_GAP}else{0.}
        +if has_metrics{METRIC_GRID_H+CARD_GAP}else{0.}
}

pub(super) fn task_color(task:&StudyTask)->u32{
    if task.status==TaskStatus::Succeeded&&!task.result_usable{return 0x8A8A92;}
    match task.status{
        TaskStatus::Succeeded=>0x278757,
        TaskStatus::Failed=>0xC93C3C,
        TaskStatus::Cancelled|TaskStatus::Interrupted|TaskStatus::Invalidated=>0x8A8A92,
        TaskStatus::Running=>0x497FE7,
        TaskStatus::Pending|TaskStatus::Claimed=>0xC99524,
    }
}
pub(super) fn task_status_key(task:&StudyTask)->&'static str{
    if task.status==TaskStatus::Succeeded&&!task.result_usable{return "study.task.stale";}
    match task.status{
        TaskStatus::Pending=>"study.task.pending",
        TaskStatus::Claimed=>"study.task.claimed",
        TaskStatus::Running=>"study.task.running",
        TaskStatus::Succeeded=>"study.task.succeeded",
        TaskStatus::Failed=>"study.task.failed",
        TaskStatus::Cancelled=>"study.task.cancelled",
        TaskStatus::Interrupted=>"study.task.interrupted",
        TaskStatus::Invalidated=>"study.task.invalidated",
    }
}
fn now_ms()->u64{
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|d|u64::try_from(d.as_millis()).ok()).unwrap_or_default()
}
fn measured_tools(work:Option<&EffectiveWorkSummary>)->Option<u64>{
    let value=work?;
    (value.coverage==WorkCoverage::Partial&&value.agent_time_unknown&&value.observed_intervals>0).then_some(value.measured_ms).flatten()
}
fn work_text(work:Option<&EffectiveWorkSummary>)->String{
    if let Some(ms)=measured_tools(work){
        format!("{} {:.2}s / {} —",i18n::text("study.work.tools-measured"),ms as f64/1000.,i18n::text("study.work.model"))
    }else{format!("{} —",i18n::text("study.task.work-time"))}
}
fn timing_text(start:Option<u64>,end:Option<u64>,work:Option<&EffectiveWorkSummary>)->Vec<String>{
    vec![
        format!("{} {}",i18n::text("study.task.started-at"),start.map(stamp).unwrap_or_else(||"—".into())),
        format!("{} {}",i18n::text("study.task.ended-at"),end.map(stamp).unwrap_or_else(||"—".into())),
        work_text(work),
    ]
}
fn timeline(d:&StudyDashboard,t:&StudyTask,work:Option<&EffectiveWorkSummary>)->String{
    let time=d.timelines.get(&t.id);
    let mut items=timing_text(time.and_then(|t|t.started_ms),time.and_then(|t|t.ended_ms),work);
    // Journal elapsed is elapsed wall-clock time, not effective agent/tool
    // work. Never substitute it for an unavailable working-time metric.
    if let Some(time)=time{
        if let Some(ms)=time.elapsed_ms(now_ms()){items.push(format!("{} {:.2}s",i18n::text("study.task.wall-time"),ms as f64/1000.));}
        if let Some(at)=time.invalidated_ms{items.push(format!("{} {}",i18n::text("study.task.invalidated-at"),stamp(at)));}
        items.push(format!("{} {} · {} {}",i18n::text("study.task.attempts"),time.attempt_count,i18n::text("study.task.checkpoint"),time.checkpoints));
    }
    items.join(" · ")
}
fn stamp(ms:u64)->String{
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(i64::try_from(ms).unwrap_or(i64::MAX))
        .map(|d|d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(||ms.to_string())
}
fn compact_stamp(value:Option<u64>)->String{
    value.and_then(|ms|chrono::DateTime::<chrono::Utc>::from_timestamp_millis(i64::try_from(ms).ok()?))
        .map(|d|d.with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string())
        .unwrap_or_else(||"—".into())
}
fn card_timing(data:&StudyDashboard,task:&StudyTask,work:Option<&EffectiveWorkSummary>)->Div{
    let time=data.timelines.get(&task.id);
    let rows=[
        ("study.task.started-at",compact_stamp(time.and_then(|t|t.started_ms))),
        ("study.task.ended-at",compact_stamp(time.and_then(|t|t.ended_ms))),
        measured_tools(work).map(|ms|("study.work.tools-measured",format!("{:.2}s / {} —",ms as f64/1000.,i18n::compact("study.work.model"))))
            .unwrap_or(("study.task.work-time","—".into())),
    ];
    div().h(px(TIMING_H)).flex_shrink_0().flex().flex_col().children(rows.into_iter().map(|(key,value)|{
        div().h(px(TIMING_LINE_H)).line_height(px(TIMING_LINE_H)).flex().items_center().gap_1()
            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::compact(key)))
            .child(div().flex_1().min_w_0().text_xs().truncate().child(value))
    }))
}
/// Layered deterministic DAG coordinates, independent of parent hierarchy.
fn positions(tasks:&[StudyTask],heights:&BTreeMap<String,f32>)->BTreeMap<String,(f32,f32)>{
    let mut indegree:BTreeMap<&str,usize>=tasks.iter().map(|t|(t.id.as_str(),t.dependencies.len())).collect();
    let mut children=BTreeMap::<&str,Vec<&str>>::new();
    let mut levels=BTreeMap::<&str,usize>::new();
    for task in tasks{for dep in &task.dependencies{children.entry(dep).or_default().push(&task.id);}}
    let mut ready:BTreeSet<&str>=indegree.iter().filter_map(|(id,n)|(*n==0).then_some(*id)).collect();
    while let Some(id)=ready.pop_first(){
        let level=*levels.entry(id).or_default();
        for child in children.get(id).into_iter().flatten().copied(){
            let n=indegree.get_mut(child).expect("verified dependency");
            *n-=1;
            let child_level=levels.entry(child).or_default();
            *child_level=(*child_level).max(level+1);
            if *n==0{ready.insert(child);}
        }
    }
    let mut layer_heights=BTreeMap::<usize,f32>::new();
    for task in tasks{
        let level=levels.get(task.id.as_str()).copied().unwrap_or_default();
        let height=layer_heights.entry(level).or_default();*height=height.max(heights[&task.id]);
    }
    let mut layer_y=BTreeMap::new();let mut y=PAD;
    for (level,height) in layer_heights{layer_y.insert(level,y);y+=height+LAYER_GAP;}
    let mut rows=BTreeMap::<usize,usize>::new();
    tasks.iter().map(|task|{
        let level=levels.get(task.id.as_str()).copied().unwrap_or_default();
        let row=rows.entry(level).or_default();
        let pos=(PAD+*row as f32*X_STEP,layer_y[&level]);
        *row+=1;(task.id.clone(),pos)
    }).collect()
}
#[derive(Clone,Copy)]
struct ProgressRingStyle{extent:f32,radius:f32,stroke:f32,track:u32,complete:u32}
// Only the progress-table title row uses the compact typography-aligned
// ring. Board graph nodes and aggregate toolbar retain their prior geometry.
const BOARD_RING:ProgressRingStyle=ProgressRingStyle{extent:26.,radius:10.,stroke:2.8,track:0xE0E1E5,complete:0x278757};
const TODO_HEADER_RING:ProgressRingStyle=ProgressRingStyle{extent:14.,radius:5.8,stroke:1.8,track:ds::LINE,complete:0x278757};
fn ring_fraction(done:usize,total:usize)->f32{
    if total==0{0.}else{(done as f32/total as f32).clamp(0.,1.)}
}
fn styled_ring(done:usize,total:usize,style:ProgressRingStyle)->impl IntoElement{
    gpui::canvas(|_,_,_|(),move|bounds,_,window,_|{
        let cx=f32::from(bounds.origin.x)+style.extent/2.;
        let cy=f32::from(bounds.origin.y)+style.extent/2.;
        let draw=|window:&mut Window,fraction:f32,color:u32|{
            if fraction<=0.{return;}
            let mut path=gpui::PathBuilder::stroke(px(style.stroke));
            let n=(fraction*48.).ceil().max(1.) as usize;
            for i in 0..=n{
                let a=-std::f32::consts::FRAC_PI_2+std::f32::consts::TAU*fraction*i as f32/n as f32;
                let pt=gpui::point(px(cx+style.radius*a.cos()),px(cy+style.radius*a.sin()));
                if i==0{path.move_to(pt)}else{path.line_to(pt)}
            }
            if let Ok(path)=path.build(){window.paint_path(path,rgb(color));}
        };
        draw(window,1.,style.track);
        draw(window,ring_fraction(done,total),style.complete);
    }).size(px(style.extent)).flex_shrink_0()
}
fn ring(done:usize,total:usize)->impl IntoElement{styled_ring(done,total,BOARD_RING)}
fn todo_header_ring(done:usize,total:usize)->impl IntoElement{styled_ring(done,total,TODO_HEADER_RING)}
#[derive(Debug,PartialEq,Eq)]
pub(in crate::agent_ui) enum TodoHeaderSummary { Current(String), Complete }
fn todo_header_summary(data:&StudyDashboard,task:Option<&str>)->Option<TodoHeaderSummary>{
    let (done,total)=data.todo_progress(task);
    if total==0{return None;}
    if done==total{return Some(TodoHeaderSummary::Complete);}
    let current=data.schedule.tasks.iter().filter(|t|t.status!=TaskStatus::Invalidated).map(|t|t.id.as_str()).collect::<BTreeSet<_>>();
    let matches=|item:&&litshop_research::study_scheduler::StudyTodo|
        current.contains(item.task_id.as_str())&&task.is_none_or(|id|item.task_id==id);
    let items=data.todos.iter().filter(matches);
    items.clone().find(|item|item.status==TodoStatus::Running)
        .or_else(||items.clone().find(|item|item.status==TodoStatus::Pending))
        .map(|item|TodoHeaderSummary::Current(item.title.clone()))
}
// Popover supplies its actual open state through Selectable. Keep the
// one-line projection out of the open list, without resizing the header.
pub(in crate::agent_ui) struct TodoProgressTrigger{
    id:&'static str,done:usize,total:usize,summary:Option<TodoHeaderSummary>,width:f32,selected:bool,
}
pub(in crate::agent_ui) fn todo_disclosure_trigger(id:&'static str,done:usize,total:usize,summary:Option<TodoHeaderSummary>,width:f32)->TodoProgressTrigger{
    TodoProgressTrigger{id,done,total,summary,width:width.clamp(128.,super::super::CHAT_COLUMN_WIDTH),selected:false}
}
impl gpui_component::Selectable for TodoProgressTrigger{
    fn selected(mut self,selected:bool)->Self{self.selected=selected;self}
    fn is_selected(&self)->bool{self.selected}
}
impl IntoElement for TodoProgressTrigger{
    type Element=Div;
    fn into_element(self)->Div{
        let Self{id,done,total,summary,width,selected}=self;
        let complete=total>0&&done==total;
        let preview=(!selected).then_some(summary).flatten().map(|summary|{
            let (label,color)=match summary{
                TodoHeaderSummary::Current(title)=>(approval_visible(&title),ds::MUTED),
                TodoHeaderSummary::Complete=>(i18n::text("study.native.todos-complete").to_string(),0x278757),
            };
            div().flex_1().min_w_0().text_sm().truncate().text_color(rgb(color)).child(label)
        });
        // One actual whole-row disclosure target. The existing compact
        // progress ring is preserved, but the current title and trailing
        // triangle belong to that same row (never a separate hover target).
        let no_preview=preview.is_none();
        let button=gpui_component::Selectable::selected(Button::new(id).ghost().small().h(px(30.)).w(px(width)).tooltip(i18n::text("study.progress.table")),selected)
            .child(div().w_full().min_w_0().flex().items_center().gap_2()
                .child(todo_header_ring(done,total))
                .child(div().text_xs().text_color(rgb(if complete{0x278757}else{ds::MUTED})).child(format!("{done}/{total}")))
                .children(preview)
                .when(no_preview,|el|el.child(div().flex_1().min_w_0()))
                .child(ds::icon("chevron-down",ds::MUTED,15.)));
        div().w(px(width)).h(px(30.)).min_w_0().child(button)
    }
}
pub(in crate::agent_ui) fn render_task_todo(measured:research_column::ColumnMeasure,data:&StudyDashboard,task:Option<&str>,_collapsed:bool,editable:bool,history:Option<project_review::ProjectBinding>,cx:&mut Context<AgentWindow>,_toggle:impl Fn(&mut AgentWindow,&mut Context<AgentWindow>)+'static)->Div{
    let lookups=data.schedule.tasks.iter().filter_map(|t|WorkLookup::task(data,t).map(|lookup|(t.id.as_str(),lookup))).collect::<BTreeMap<_,_>>();
    let items=data.todos.iter().filter(|item|task.is_none_or(|id|item.task_id==id)).map(|item|
        (item.clone(),WorkLookup::item_for_task(lookups.get(item.task_id.as_str()),item))).collect::<Vec<_>>();
    let (done,total)=data.todo_progress(task);
    let task_id=task.map(str::to_owned);
    let weak=cx.weak_entity();
    let popup_id=SharedString::from(format!("study-progress-{}-{}",history.as_ref().map(|b|b.id.as_str()).unwrap_or(""),task.unwrap_or("all")));
    let popup_history=history.clone();
    let trigger=todo_disclosure_trigger("study-todo-collapse",done,total,todo_header_summary(data,task),
        measured.width()-if editable&&task_id.is_some(){38.}else{0.});
    // A real GPUI overlay, not a child in the column. Closing (Escape, click
    // outside or trigger) never changes the transcript/composer geometry.
    div().w_full().flex().items_center().gap_1().border_b_1().border_color(rgb(ds::LINE))
        .child(gpui_component::popover::Popover::new(popup_id).trigger(trigger)
            .anchor(gpui::Corner::TopLeft).appearance(false).overlay_closable(true)
            .content(move|_,window,pcx|{
                let width=measured.width();
                let height=(f32::from(window.viewport_size().height)-420.).clamp(48.,220.);
                weak.update(pcx,|this,owner_cx|render_progress_rows(items.clone(),editable,popup_history.clone(),width,height,this,owner_cx))
                    .unwrap_or_else(|_|div().id("study-progress-unavailable"))
            }))
        .child(div().flex_1())
        .children((editable&&task_id.is_some()).then(||ds::chat_action("study-todo-add","add",i18n::action("study.todo.add"),true)
            .on_click(cx.listener(move|this,_,window,cx|{
                if let Some(id)=task_id.as_ref(){let r=this.open_checklist_dialog(id,super::super::study_scheduler_ui::ChecklistOperation::Add,window,cx);this.report(r,cx);}
            }))))
}
fn render_progress_rows(items:Vec<(litshop_research::study_scheduler::StudyTodo,Option<WorkLookup>)>,editable:bool,history:Option<project_review::ProjectBinding>,width:f32,height:f32,this:&AgentWindow,cx:&mut Context<AgentWindow>)->gpui::Stateful<Div>{
    let weak=cx.weak_entity();
    div().id("study-current-todos").w(px(width)).max_h(px(height)).rounded_lg().border_1().border_color(rgb(ds::LINE)).bg(rgb(ds::SURFACE)).shadow_md().p_2().overflow_y_scroll().flex().flex_col().gap_1()
        .children(items.is_empty().then(||muted(i18n::text("study.todo.empty"))))
        .children(items.into_iter().map(|(item,lookup)|{
                let invalid=item.status==TodoStatus::Invalidated;
                let (color,key)=match item.status{
                    TodoStatus::Pending=>(0xC99524,"study.task.pending"),
                    TodoStatus::Running=>(0x497FE7,"study.task.running"),
                    TodoStatus::Done=>(0x278757,"study.task.succeeded"),
                    TodoStatus::Invalidated=>(0x8A8A92,"study.task.invalidated"),
                };
                let title=approval_visible(&item.title);
                let item_owned=item.clone();let view=weak.clone();
                let menu_history=history.clone();let direct_history=history.clone();let direct_item=item.clone();
                let item_id=item.id.clone();
                let work=history.as_ref().zip(lookup.as_ref()).and_then(|(binding,lookup)|{
                    lookup.item_matches(&item).then(||this.project_ui.current_effective_work(&this.library_root,binding,lookup)).flatten()
                });
                let mut details=timing_text(item.started_ms,item.ended_ms.or(item.invalidated_ms),work);
                if let Some(at)=item.invalidated_ms{details.push(format!("{} {}",i18n::text("study.task.invalidated-at"),stamp(at)));}
                let timing_tip={let mut full=details.clone();if let Some(ms)=item.elapsed_ms(now_ms()){
                    full.push(format!("{} {:.2}s",i18n::text("study.task.wall-time"),ms as f64/1000.));
                } full.join(" · ")};
                let reason=if invalid{item.invalidated_reason.as_deref().filter(|s|!s.trim().is_empty()).map(approval_visible)}else{None};
                div().flex().flex_col().gap_1().py_1()
                    .child(div().flex().items_center().gap_2().child(ds::state_icon("check",color,14.))
                        .child(div().flex_1().min_w_0().text_sm().when(invalid,|el|el.text_color(rgb(ds::MUTED)).line_through()).child(title))
                        .child(muted(i18n::compact(key)))
                        .children((!editable||invalid).then(||direct_history.map(|binding|ds::chat_action(SharedString::from(format!("todo-history-{}",direct_item.id)),"history",i18n::action("study.todo.history"),true)
                            .on_click(cx.listener(move|this,_,window,cx|{
                                let r=this.open_todo_history(binding.clone(),direct_item.clone(),window,cx);this.report(r,cx);
                            })))).flatten())
                        .children((editable&&!invalid).then(||Button::new(SharedString::from(format!("todo-more-{item_id}"))).ghost().small()
                            .child(ds::icon("more",ds::MUTED,16.)).tooltip(i18n::text("agent.more"))
                            .dropdown_menu(move|menu,owner_window,_|{
                                use super::super::study_scheduler_ui::{ChecklistOperation,todo_status_action};
                                let owner=owner_window.window_handle();
                                let item=item_owned.clone();
                                let mut out=menu;
                                if let Some(binding)=menu_history.clone(){
                                    let item=item.clone();let view=view.clone();
                                    out=out.item(PopupMenuItem::new(i18n::compact("study.todo.history")).on_click(move|_,_,cx|{
                                        let binding=binding.clone();let item=item.clone();let view=view.clone();
                                        cx.defer(move|cx|{
                                            let _=owner.update(cx,|_,window,cx|{
                                                window.activate_window();
                                                cx.defer(move|cx|{
                                                    let _=owner.update(cx,|_,window,cx|{let _=view.update(cx,|this,cx|{
                                                        let r=this.open_todo_history(binding,item,window,cx);this.report(r,cx);
                                                    });});
                                                });
                                            });
                                        });
                                    }));
                                }
                                let states=match item.status{TodoStatus::Pending=>vec![TodoStatus::Running,TodoStatus::Done],TodoStatus::Running=>vec![TodoStatus::Done,TodoStatus::Pending],TodoStatus::Done=>vec![TodoStatus::Pending],TodoStatus::Invalidated=>vec![]};
                                for op in states.into_iter().map(|s|ChecklistOperation::Status(item.clone(),s)).chain([ChecklistOperation::Rename(item.clone()),ChecklistOperation::Status(item.clone(),TodoStatus::Invalidated)]){
                                    let label=match &op{ChecklistOperation::Rename(_)=>"study.todo.rename",ChecklistOperation::Status(_,state)=>todo_status_action(*state),ChecklistOperation::Add=>"study.todo.add"};
                                    let w=view.clone();let task=item.task_id.clone();
                                    out=out.item(PopupMenuItem::new(i18n::text(label)).on_click(move|_,_,cx|{
                                        // The menu can still own transient keyboard focus;
                                        // open only after dismissal using the exact parent.
                                        let w=w.clone();let task=task.clone();let op=op.clone();
                                        cx.defer(move|cx|{
                                            let _=owner.update(cx,|_,window,cx|{
                                                window.activate_window();
                                                cx.defer(move|cx|{
                                                    let _=owner.update(cx,|_,window,cx|{let _=w.update(cx,|this,cx|{let r=this.open_checklist_dialog(&task,op,window,cx);this.report(r,cx);});});
                                                });
                                            });
                                        });
                                    }));
                                }
                                out
                            }))))
                     .child(div().id(SharedString::from(format!("study-progress-times-{}",item.id))).pl_5().flex().flex_wrap().items_center().gap_2()
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(timing_tip.clone()).build(window,cx))
                        .children(details.into_iter().map(|detail|div().text_xs().text_color(rgb(ds::MUTED)).child(detail))))
                    .children(reason.map(|reason|{
                        let full=format!("{}: {}",i18n::text("study.task.reason"),reason);
                        let tip=full.clone();
                        div().id(SharedString::from(format!("study-progress-reason-{}",item.id))).pl_5().min_w_0().text_xs().text_color(rgb(ds::MUTED)).truncate()
                            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)).child(full)
                    }))
            }))
}
#[path="task_prompt_popup.rs"] mod task_prompt_popup;
fn prompt_lines(text:&str)->Vec<Div>{
    text.split('\n').map(|line|
        div().w_full().min_w_0().flex_shrink_0().text_sm().line_height(px(18.)).whitespace_normal()
            .child(if line.is_empty(){" ".into()}else{approval_visible(line.strip_suffix('\r').unwrap_or(line))})
    ).collect()
}
/// The authored prompt is never rewritten or clipped in storage. The
/// title-row icon retains hover and click-to-open full text without
/// duplicating the same instruction above the conversation.
pub(in crate::agent_ui) fn render_task_prompt_header(task:&StudyTask,data:&StudyDashboard,metric:Option<&super::TaskRunStatistics>,work:Option<&EffectiveWorkSummary>,measured:research_column::ColumnMeasure)->impl IntoElement+use<>{
    let tip=format!("{} · {} · r{}\n{}\n{}\n{}",i18n::text("study.task.title"),task.id,task.revision,approval_visible(&task.prompt),timeline(data,task,work),metric.map(metric_details).unwrap_or_else(||i18n::text("agent.live.unreported").into()));
    task_prompt_popup::TaskPromptPopup{
        id:SharedString::from(format!("study-task-text-popover-{}",task.id)),
        title:approval_visible(&task.title),prompt:task.prompt.clone(),tip,column:measured,
    }
}

fn metric_lines(metric:&super::TaskRunStatistics)->Vec<(String,String)>{
    let stats=&metric.statistics;
    let token=|n:Option<u64>|n.map(litshop_plugins::agent_telemetry::format_token_count).unwrap_or_else(||"—".into());
    let number=|n:Option<f64>|n.map(|n|format!("{n:.2}")).unwrap_or_else(||"—".into());
    let tokens=&stats.tokens;
    let cache=stats.cache_hit_percent.map(|n|format!("{n:.2}%")).unwrap_or_else(||"—".into());
    vec![
        (i18n::compact("agent.live.input").into(),token(tokens.input_total)),(i18n::compact("agent.live.output").into(),token(tokens.write)),
        (i18n::compact("agent.metrics.cache-hit").into(),cache),(i18n::compact("study.task.wall-time").into(),format!("{:.2}s",metric.live_elapsed_ms.unwrap_or(stats.elapsed_ms) as f64/1000.)),
        ("TPS".into(),number(stats.average_tps)),("RPM".into(),number(stats.rpm)),
        (i18n::compact("study.graph.tools-order").into(),format!("{}{}/{}{}",if stats.tools.truncated{"≥"}else{""},stats.tools.native.started,if stats.tools.truncated{"≥"}else{""},stats.tools.provider.started)),
        (i18n::compact("study.task.rounds").into(),stats.tools.rounds.map(|n|n.to_string()).unwrap_or_else(||"—".into()))
    ]
}
fn metric_grid(rows:Vec<(String,String)>)->Div{
    div().h(px(METRIC_GRID_H)).flex().flex_col().flex_shrink_0().gap(px(METRIC_ROW_GAP)).children(rows.chunks(2).map(|pair|{
        div().h(px(2.*METRIC_LINE_H)).flex().items_center().flex_shrink_0().gap_1().children(pair.iter().map(|(label,value)|{
            div().flex_1().min_w_0().flex().flex_col()
                .child(div().h(px(METRIC_LINE_H)).flex_shrink_0().text_xs().line_height(px(METRIC_LINE_H)).truncate().text_color(rgb(ds::MUTED)).child(label.clone()))
                .child(div().h(px(METRIC_LINE_H)).flex_shrink_0().text_xs().line_height(px(METRIC_LINE_H)).truncate().text_color(rgb(ds::INK)).child(value.clone()))
        }))
    }))
}
pub(in crate::agent_ui) fn metric_details(metric:&super::TaskRunStatistics)->String{
    let stats=&metric.statistics;
    use litshop_plugins::turn_telemetry::TokenBasis;
    let basis=match stats.token_basis{
        TokenBasis::ProviderTurn=>"agent.archive.basis.provider",
        TokenBasis::ObservedModelCalls=>"agent.archive.basis.observed",
        TokenBasis::LegacyResponseUnknownScope=>"agent.metrics.reported-response",
        TokenBasis::Unreported=>"agent.live.unreported",
    };
    let unknown=||i18n::text("agent.live.unreported").to_owned();
    let token=|n:Option<u64>|n.map(|n|n.to_string()).unwrap_or_else(unknown);
    let decimal=|n:Option<f64>|n.map(|n|format!("{n:.2}")).unwrap_or_else(unknown);
    let t=&stats.tokens;
    let mut rows=vec![format!("{}: {}",i18n::text("agent.archive.token-basis"),i18n::text(basis))];
    for (key,n) in [("agent.metrics.input-total",t.input_total),("agent.metrics.read",t.read),("agent.metrics.write",t.write),("agent.metrics.read-cache",t.read_cache),("agent.metrics.write-cache",t.write_cache)]{rows.push(format!("{}: {}",i18n::text(key),token(n)));}
    for (key,n) in [("agent.metrics.avg-tps",stats.average_tps),("agent.metrics.max-tps",stats.max_tps),("agent.metrics.rpm",stats.rpm)]{rows.push(format!("{}: {}",i18n::text(key),decimal(n)));}
        if let Some(elapsed)=metric.live_elapsed_ms{
        rows.push(format!("{}: {} ms",i18n::text("agent.archive.elapsed"),elapsed));
    }
    rows.push(format!("{}: {} ms · {}: {}",i18n::text(if metric.live_elapsed_ms.is_some(){"study.graph.observed-interval"}else{"agent.archive.elapsed"}),stats.elapsed_ms,i18n::text("agent.metrics.model-calls"),stats.observed_model_calls));
    rows.push(format!("{}: {}",i18n::text("agent.metrics.cache-hit"),stats.cache_hit_percent.map(|v|format!("{v:.2}%")).unwrap_or_else(unknown)));
    rows.push(format!("{}: {}",i18n::text("agent.metrics.rounds"),token(stats.tools.rounds)));
    rows.push(i18n::text("agent.archive.tool-count-order").into());
    for (key,c) in [("agent.metrics.provider-tools",&stats.tools.provider),("agent.metrics.native-tools",&stats.tools.native)]{
        rows.push(format!("{}: {} / {} / {} / {} / {}",i18n::compact(key),c.started,c.completed,c.failed,c.denied,c.unresolved));
    }
    if stats.tools.truncated{rows.push(i18n::text("study.graph.tools-truncated").into());}
    rows.join("\n")
}
fn todo_status_key(status:TodoStatus)->&'static str{
    match status{TodoStatus::Pending=>"study.task.pending",TodoStatus::Running=>"study.task.running",TodoStatus::Done=>"study.todo.history.completed",TodoStatus::Invalidated=>"study.task.invalidated"}
}
fn speed_color(tps:Option<f64>)->u32{
    // Color is merely a visualization of actual measured wall-turn TPS.
    match tps{Some(v) if v>=60.=>0x8655CF,Some(v) if v>=20.=>0x1596B9,_=>0x497FE7}
}
/// Presentation-only readiness. The real ArchiveProject inspection repeats
/// the same durable completion proof before creating a reviewed stage.
pub(super) fn publication_ready(d:&StudyDashboard)->bool{
    let(tasks,total)=d.task_progress();let(todos,todo_total)=d.todo_progress(None);
    total>0&&tasks==total&&todos==todo_total&&d.schedule.tasks.iter().all(|t|t.active_run.is_none()&&
        (t.status==TaskStatus::Invalidated||t.status==TaskStatus::Succeeded&&t.result_usable&&t.blocked_by.is_empty()))
}
/// Timeline rows are kept independent of the graph topology. Every stored
/// task remains selectable through the exact same project/task navigation,
/// including stopped/invalidated tasks. Selection is never an execution grant.
fn history_order(data:&StudyDashboard)->Vec<&StudyTask>{
    let mut rows=data.schedule.tasks.iter().enumerate().collect::<Vec<_>>();
    rows.sort_by_key(|(i,t)|(std::cmp::Reverse(data.timelines.get(&t.id).map(|v|v.created_ms).filter(|v|*v>0)),*i));
    rows.into_iter().map(|(_,t)|t).collect()
}
fn render_graph_task_history(data:&StudyDashboard,root:&std::path::Path,project_id:&str,bindings:&[litshop_research::study_project::StudyAgentBinding],selected:Option<&str>,enabled:bool,cx:&mut Context<AgentWindow>)->Div{
    let rows=history_order(data);
    div().w(px(204.)).flex_shrink_0().min_h_0().flex().flex_col().gap_1().px_2().py_1()
        .child(div().h(px(26.)).flex_shrink_0().flex().items_center().px_1().text_sm().text_color(rgb(ds::MUTED)).child(format!("{} {}",i18n::compact("study.graph.task-history"),rows.len())))
        .child(div().id("study-graph-task-history").min_h_0().flex_1().overflow_y_scroll().flex().flex_col().gap_1()
            .children(rows.into_iter().map(|task|{
                let created=data.timelines.get(&task.id).map(|t|t.created_ms).filter(|v|*v>0);
                let ended=data.timelines.get(&task.id).and_then(|t|t.ended_ms.or(t.invalidated_ms));
                let title=approval_visible(data.display_task_title(task));
                let status=i18n::compact(task_status_key(task));
                let tip:SharedString=format!("{} · {}\n{} {}\n{} {}",title,status,i18n::text("study.todo.history.created"),created.map(stamp).unwrap_or_else(||"—".into()),i18n::text("study.task.ended-at"),ended.map(stamp).unwrap_or_else(||"—".into())).into();
                let target=super::TreeTaskTarget{root:root.to_path_buf(),project_id:project_id.to_owned(),task_id:task.id.clone(),from_graph:true};
                let keyboard_target=target.clone();
                div().id(SharedString::from(format!("study-graph-history-{}",task.id))).w_full().h(px(43.)).flex_shrink_0().flex().flex_col().gap(px(2.)).rounded_md().px_1().py_1()
                    .when(enabled,|d|d.cursor_pointer().tab_index(0).hover(|s|s.bg(rgb(ds::HOVER))))
                    .when(selected==Some(task.id.as_str()),|d|d.bg(rgb(ds::SELECTED)))
                    .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                    .child(div().w_full().min_w_0().h(px(18.)).flex().items_center().gap_1()
                        .children(super::super::study_agent_roles_ui::task_role_icon(task,Some(data),bindings).map(|glyph|ds::icon(glyph,ds::MUTED,15.)))
                        .child(div().min_w_0().flex_1().truncate().text_sm().font_weight(gpui::FontWeight::NORMAL).child(title)))
                    .child(div().w_full().h(px(15.)).flex().items_center().justify_between().gap_1().text_xs().text_color(rgb(ds::MUTED))
                        .child(compact_stamp(created)).child(div().min_w_0().truncate().text_color(rgb(task_color(task))).child(status)))
                    .on_click(cx.listener(move|this,_,_,cx|{if enabled{let result=this.select_tree_target(target.clone());this.project_ui.report(result);cx.notify();}}))
                    .on_key_down(cx.listener(move|this,event:&gpui::KeyDownEvent,_,cx|{if enabled&&matches!(event.keystroke.key.as_str(),"enter"|"space"){let result=this.select_tree_target(keyboard_target.clone());this.project_ui.report(result);cx.notify();cx.stop_propagation();}}))
            })))
}
pub(super) fn render_graph_body(data:Option<&StudyDashboard>,statistics:&BTreeMap<String,super::TaskRunStatistics>,root:&std::path::Path,project_id:&str,bindings:&[litshop_research::study_project::StudyAgentBinding],work_cache:&WorkCache,work_owner:&WorkOwner,selected:Option<&str>,enabled:bool,publish:Option<crate::research_results_ui::PublicationTarget>,cx:&mut Context<AgentWindow>)->Div{
    let mut shell=div().flex_1().min_w_0().min_h_0().h_full().flex().flex_col()
        .child({
            let root=root.to_owned();let id=project_id.to_owned();
            div().flex().flex_shrink_0().justify_end().items_center().gap_1().p_2()
                .children(publish.map(|target|Button::new("board-publish-results").small().ghost().label(i18n::compact("result.publish-action")).disabled(!enabled).on_click(cx.listener(move|this,_,window,cx|{
                    if enabled{let result=this.publish_board_result(&target,window,cx);this.report(result,cx);}
                }))))
                .child(ds::chat_action("board-role-settings","settings",i18n::action("study.agent.routing"),enabled)
                    .on_click(cx.listener(move|this,_,window,cx|{
                        if enabled {let result=this.open_board_role_routing(&root,&id,window,cx);this.report(result,cx);}
                    })))
        });
    let Some(data)=data else{return shell.child(div().id("study-graph-scroll").flex_1().min_h_0().min_w_0().overflow_scroll()
        .child(div().w(px(BOARD_CANVAS_MIN_W)).min_h(px(100.)).p_3().text_sm().text_color(rgb(ds::MUTED)).child(i18n::text("study.task.init-hint"))));};
    let card_heights=data.schedule.tasks.iter().map(|task|{
        let has_todo=data.todos.iter().any(|item|item.task_id==task.id&&matches!(item.status,TodoStatus::Running|TodoStatus::Pending));
        let height=card_height(has_todo,statistics.contains_key(&task.id));
        (task.id.clone(),height)
    }).collect::<BTreeMap<_,_>>();
    let points=positions(&data.schedule.tasks,&card_heights);
    let width=points.values().map(|p|p.0+CARD_W+PAD).fold(BOARD_CANVAS_MIN_W,f32::max);
    let height=points.iter().map(|(id,p)|p.1+card_heights[id]+PAD).fold(100.,f32::max);
    let mut edges=Vec::new();
    for task in &data.schedule.tasks{
        for dep in &task.dependencies{
            if let (Some(a),Some(z))=(points.get(dep),points.get(&task.id)){
                edges.push((*a,*z,card_heights[dep],task.status==TaskStatus::Running&&!task.blocked_by.contains(dep)));
            }
        }
    }
    let arrows=gpui::canvas(|_,_,_|(),move|b,_,window,_|{
        if edges.iter().any(|edge|edge.3){window.request_animation_frame();}
        let ox=f32::from(b.origin.x);let oy=f32::from(b.origin.y);
        let p=|x:f32,y:f32|gpui::point(px(ox+x),px(oy+y));
        for &(a,z,source_height,active) in &edges{
            let x1=a.0+CARD_W/2.;let y1=a.1+source_height;let x2=z.0+CARD_W/2.;let y2=z.1;
            let middle=(y1+y2)/2.;
            let color=if active{
                let t=(now_ms()%1200) as f32/1200.;
                let green=(128.+45.*(t*std::f32::consts::TAU).sin()) as u32;
                0x4500DA|(green<<8)
            }else{0xB2B7C1};
            let mut path=gpui::PathBuilder::stroke(px(if active{2.2}else{1.25}));
            path.move_to(p(x1,y1));path.cubic_bezier_to(p(x2,y2-3.),p(x1,middle),p(x2,middle));
            path.move_to(p(x2-4.,y2-9.));path.line_to(p(x2,y2-2.));path.line_to(p(x2+4.,y2-9.));
            if let Ok(path)=path.build(){window.paint_path(path,rgb(color));}
            if active{
                let t=(now_ms()%1600) as f32/1600.;let u=1.-t;
                let x=u*u*u*x1+3.*u*u*t*x1+3.*u*t*t*x2+t*t*t*x2;
                let y=u*u*u*y1+3.*u*u*t*middle+3.*u*t*t*middle+t*t*t*(y2-3.);
                let mut dot=gpui::PathBuilder::stroke(px(4.));
                dot.move_to(p(x-0.5,y));dot.line_to(p(x+0.5,y));
                if let Ok(dot)=dot.build(){window.paint_path(dot,rgb(0x4689E0));}
            }
        }
    }).absolute().top(px(0.)).left(px(0.)).w(px(width)).h(px(height));
    shell=shell.child(div().flex().flex_1().min_h_0().min_w_0().child(render_graph_task_history(data,root,project_id,bindings,selected,enabled,cx)).child(div().id("study-graph-scroll").min_h_0().min_w_0().flex_1().overflow_scroll()
        .child(div().relative().w(px(width)).h(px(height)).child(arrows)
            .children(data.schedule.tasks.is_empty().then(||div().p_3().text_sm().text_color(rgb(ds::MUTED)).child(i18n::text("study.task.none"))))
            .children(data.schedule.tasks.iter().map(|task|{
                let (x,y)=points[&task.id];
                let stats=statistics.get(&task.id);
                let color=if task.status==TaskStatus::Running{speed_color(stats.and_then(|s|s.statistics.average_tps))}else{task_color(task)};
                let metrics=stats.map(metric_lines);
                let work_lookup=WorkLookup::task(data,task);
                let work=work_lookup.as_ref().and_then(|lookup|work_cache.get(work_owner,lookup));
                let todos=data.todos.iter().filter(|t|t.task_id==task.id).map(|t|{
                    let mut detail=format!("{}: {} · {} {}",approval_visible(&t.title),i18n::compact(todo_status_key(t.status)),i18n::text("study.todo.history.created"),stamp(t.created_ms));
                    let item_lookup=WorkLookup::item_for_task(work_lookup.as_ref(),t);
                    let item_work=item_lookup.as_ref().and_then(|lookup|work_cache.get(work_owner,lookup));
                    detail.push_str(&format!(" · {}",timing_text(t.started_ms,t.ended_ms.or(t.invalidated_ms),item_work).join(" · ")));
                    if let Some(ms)=t.invalidated_ms{detail.push_str(&format!(" · {} {}",i18n::text("study.task.invalidated-at"),stamp(ms)));}
                    if let Some(ms)=t.elapsed_ms(now_ms()){detail.push_str(&format!(" · {} {:.2}s",i18n::text("study.task.wall-time"),ms as f64/1000.));}
                    if t.status==TodoStatus::Invalidated{if let Some(reason)=t.invalidated_reason.as_deref().filter(|s|!s.trim().is_empty()){
                        detail.push_str(&format!(" · {}: {}",i18n::text("study.task.reason"),approval_visible(reason)));
                    }}
                    detail
                }).collect::<Vec<_>>().join("\n");
                let tip:SharedString=format!("{} · {} · {}\n{}\n{}\n{}\n{}",task.id,approval_visible(data.display_task_title(task)),i18n::compact(task_status_key(task)),approval_visible(&task.prompt),timeline(data,task,work),stats.map(metric_details).unwrap_or_else(||i18n::text("agent.live.unreported").to_owned()),todos).into();
                let (done,total)=data.todo_progress(Some(&task.id));
                let current=data.todos.iter().find(|item|item.task_id==task.id&&item.status==TodoStatus::Running)
                    .or_else(||data.todos.iter().find(|item|item.task_id==task.id&&item.status==TodoStatus::Pending))
                    .map(|item|approval_visible(&item.title));
                let target=super::TreeTaskTarget{root:root.to_path_buf(),project_id:project_id.to_owned(),task_id:task.id.clone(),from_graph:true};
                let keyboard_target=target.clone();
                div().id(SharedString::from(format!("study-graph-node-{}",task.id))).absolute().top(px(y)).left(px(x)).w(px(CARD_W)).h(px(card_heights[&task.id]))
                    .flex().flex_col().gap(px(CARD_GAP)).p(px(CARD_PAD)).rounded_md().bg(rgb(ds::SURFACE)).border_1().border_color(rgb(color))
                    .when(selected==Some(task.id.as_str()),|d|d.bg(rgb(0xEAF0F8)))
                    .when(enabled,|d|d.cursor_pointer().tab_index(0).hover(|s|s.bg(rgb(0xEFF4FA))).focus(|s|s.bg(rgb(0xEAF0F8))))
                    .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                    .on_click(cx.listener(move|this,_,_,cx|{
                        if enabled{
                            let result=this.select_tree_target(target.clone());
                            this.project_ui.report(result);cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(move|this,event:&gpui::KeyDownEvent,_,cx|{
                        if enabled&&matches!(event.keystroke.key.as_str(),"enter"|"space"){
                            let result=this.select_tree_target(keyboard_target.clone());
                            this.project_ui.report(result);cx.notify();cx.stop_propagation();
                        }
                    }))
                    .child(div().h(px(TITLE_H)).line_height(px(TITLE_H)).flex_shrink_0().flex().items_center().gap_1()
                        .children(super::super::study_agent_roles_ui::task_role_icon(task,Some(data),bindings).map(|glyph|ds::icon(glyph,ds::MUTED,18.)))
                        .child(div().flex_1().min_w_0().text_sm().truncate().font_weight(gpui::FontWeight::SEMIBOLD).child(approval_visible(data.display_task_title(task)))))
                    .child(div().h(px(STATUS_H)).flex_shrink_0().flex().items_center().gap_1().child(ring(done,total)).child(muted(format!("{done}/{total}"))).child(div().text_xs().text_color(rgb(color)).child(i18n::compact(task_status_key(task)))))
                    .child(card_timing(data,task,work))
                    .children(current.map(|todo|div().h(px(TODO_H)).line_height(px(TODO_H)).flex_shrink_0().text_xs().truncate().text_color(rgb(ds::MUTED)).child(todo)))
                    .children(metrics.map(metric_grid))
            }))
        )));
    shell
}

#[cfg(test)]
mod tests{
    #[test]
    fn central_board_canvas_keeps_full_requested_baseline(){assert_eq!(BOARD_CANVAS_MIN_W,1200.);}

    #[test]
    fn todo_header_summary_uses_current_scoped_checklist_only(){
        use litshop_research::study_scheduler::{StudySnapshot,StudyTodo};
        let mut invalid=task("invalid",&[]);invalid.status=TaskStatus::Invalidated;
        let mut data=StudyDashboard{schedule:StudySnapshot{title:String::new(),goal:String::new(),revision:1,tasks:vec![task("a",&[]),task("b",&[]),invalid]},
            timelines:Default::default(),todos:vec![],task_summaries:Default::default(),permanent_task_titles:Default::default()};
        let todo=|name:&str,task_id:&str,status|StudyTodo{id:name.into(),task_id:task_id.into(),title:name.into(),status,revision:1,created_ms:1,updated_ms:1,
            started_ms:None,ended_ms:None,invalidated_ms:None,invalidated_reason:None};
        assert_eq!(todo_header_summary(&data,Some("a")),None);
        data.todos=vec![todo("other running","b",TodoStatus::Running),todo("invalid task","invalid",TodoStatus::Running),
            todo("next","a",TodoStatus::Pending),todo("running","a",TodoStatus::Running),todo("prior","a",TodoStatus::Done),todo("removed","a",TodoStatus::Invalidated)];
        assert_eq!(todo_header_summary(&data,Some("a")),Some(TodoHeaderSummary::Current("running".into())));
        assert_eq!(todo_header_summary(&data,Some("invalid")),None);
        data.todos[3].status=TodoStatus::Done;
        assert_eq!(todo_header_summary(&data,Some("a")),Some(TodoHeaderSummary::Current("next".into())));
        data.todos[2].status=TodoStatus::Done;
        assert_eq!(todo_header_summary(&data,Some("a")),Some(TodoHeaderSummary::Complete));
        assert_eq!(todo_header_summary(&data,None),Some(TodoHeaderSummary::Current("other running".into())));
        data.todos.retain(|item|item.status==TodoStatus::Invalidated);
        assert_eq!(todo_header_summary(&data,Some("a")),None);
    }

    #[test]
    fn todo_progress_title_ring_is_compact_and_empty_has_no_completion_arc(){
        let r=TODO_HEADER_RING;
        assert!((13. ..=14.).contains(&(2.*r.radius+r.stroke)));
        assert!((1.5..=2.).contains(&r.stroke));
        assert_eq!(r.extent,14.);
        assert_eq!(r.track,ds::LINE);assert_eq!(r.complete,0x278757);
        assert_eq!(ring_fraction(0,0),0.);assert_eq!(ring_fraction(0,3),0.);
        assert_eq!(ring_fraction(1,2),0.5);assert_eq!(ring_fraction(3,3),1.);
        assert_eq!(BOARD_RING.extent,26.);assert_eq!(BOARD_RING.stroke,2.8);
    }
    use super::*;
    fn task(id:&str,deps:&[&str])->StudyTask{
        StudyTask{prompt_config:None, id:id.into(),title:id.into(),prompt:String::new(),dependencies:deps.iter().map(|d|d.to_string()).collect(),parent_id:None,
            status:TaskStatus::Pending,revision:1,last_output:None,active_run:None,blocked_by:vec![],result_usable:false,assigned_agent:None}
    }
    #[test]
    fn history_order_uses_committed_creation_and_includes_terminal_tasks() {
        use litshop_research::study_scheduler::{StudySnapshot,TaskTimeline};
        let mut old=task("old",&[]);old.status=TaskStatus::Succeeded;
        let mut stopped=task("stopped",&[]);stopped.status=TaskStatus::Invalidated;
        let data=StudyDashboard{schedule:StudySnapshot{title:String::new(),goal:String::new(),revision:3,tasks:vec![old,task("unknown",&[]),stopped]},timelines:BTreeMap::from([("old".to_owned(),TaskTimeline{created_ms:5,..Default::default()}),("stopped".to_owned(),TaskTimeline{created_ms:10,..Default::default()})]),todos:vec![],task_summaries:Default::default(),permanent_task_titles:Default::default()};
        assert_eq!(history_order(&data).iter().map(|t|t.id.as_str()).collect::<Vec<_>>(),vec!["stopped","old","unknown"]);
    }
    #[test]
    fn stale_historical_success_is_never_a_green_current_result(){
        let mut t=task("a",&[]);
        assert_eq!(task_status_key(&t),"study.task.pending");
        t.status=TaskStatus::Succeeded;
        assert_eq!(task_status_key(&t),"study.task.stale");
        assert_eq!(task_color(&t),0x8A8A92);
        t.result_usable=true;
        assert_eq!(task_status_key(&t),"study.task.succeeded");
        assert_eq!(task_color(&t),0x278757);
    }
    #[test]
    fn publication_action_requires_current_completed_tasks_and_checklist(){
        use litshop_research::study_scheduler::{StudySnapshot,StudyTodo};
        let mut accepted=task("coordinator",&[]);
        accepted.status=TaskStatus::Succeeded;
        accepted.result_usable=true;
        let mut d=StudyDashboard{schedule:StudySnapshot{title:"Study".into(),goal:"Research".into(),revision:1,tasks:vec![accepted]},
            timelines:Default::default(),todos:vec![],task_summaries:Default::default(),permanent_task_titles:Default::default()};
        assert!(publication_ready(&d));
        d.schedule.tasks[0].result_usable=false;
        assert!(!publication_ready(&d));
        d.schedule.tasks[0].result_usable=true;
        d.schedule.tasks.push(task("executor",&["coordinator"]));
        assert!(!publication_ready(&d));
        d.schedule.tasks[1].status=TaskStatus::Succeeded;
        d.schedule.tasks[1].result_usable=true;
        d.todos.push(StudyTodo{id:"todo".into(),task_id:"executor".into(),title:"Verify evidence".into(),status:TodoStatus::Pending,
            revision:1,created_ms:1,updated_ms:1,started_ms:None,ended_ms:None,invalidated_ms:None,invalidated_reason:None});
        assert!(!publication_ready(&d));
        d.todos[0].status=TodoStatus::Done;
        assert!(publication_ready(&d));
        d.schedule.tasks[1].blocked_by.push("coordinator".into());
        assert!(!publication_ready(&d));
        d.schedule.tasks[1].blocked_by.clear();
        d.schedule.tasks[1].active_run=Some("run".into());
        assert!(!publication_ready(&d));
    }
    #[test]
    fn layered_graph_geometry_reserves_metrics_and_current_todo_without_overlap(){
        let tasks=vec![task("a",&[]),task("b",&[]),task("c",&["a","b"]),task("d",&["c"])];
        let heights=BTreeMap::from([("a".into(),card_height(true,true)),("b".into(),card_height(false,false)),("c".into(),card_height(false,true)),("d".into(),card_height(true,false))]);
        assert_eq!(card_height(false,true)-card_height(false,false),METRIC_GRID_H+CARD_GAP);
        assert_eq!(card_height(true,true)-card_height(false,true),TODO_H+CARD_GAP);
        assert_eq!(METRIC_GRID_H,4.*2.*METRIC_LINE_H+3.*METRIC_ROW_GAP);
        let p=positions(&tasks,&heights);
        assert_eq!(p["a"].1,p["b"].1);assert!(p["b"].0>=p["a"].0+CARD_W);
        assert_eq!(p["c"].1,p["a"].1+heights["a"]+LAYER_GAP);
        assert_eq!(p["d"].1,p["c"].1+heights["c"]+LAYER_GAP);
    }
}
