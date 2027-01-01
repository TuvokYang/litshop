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
const SUMMARY_LINE_H:f32=15.;
const SUMMARY_H:f32=2.*SUMMARY_LINE_H;
const TIMING_LINE_H:f32=16.;
const TIMING_H:f32=3.*TIMING_LINE_H;
const METRIC_LINE_H:f32=16.;
const METRIC_ROW_GAP:f32=3.;
const METRIC_GRID_H:f32=4.*2.*METRIC_LINE_H+3.*METRIC_ROW_GAP;
fn card_height(has_todo:bool,has_metrics:bool,has_summary:bool)->f32{
    // Border and padding included. Every child has the same exact fixed
    // height used by this geometry; the last metrics cannot cross the border.
    2.+2.*CARD_PAD+TITLE_H+CARD_GAP+STATUS_H+CARD_GAP+TIMING_H
        +if has_todo{TODO_H+CARD_GAP}else{0.}
        +if has_metrics{METRIC_GRID_H+CARD_GAP}else{0.}
        +if has_summary{SUMMARY_H+CARD_GAP}else{0.}
}


/// Only the scheduler's current summary projection can supply a board
/// overview. A retained old title or task prompt is not a progress summary.
/// Bind the already replay-verified source to this exact board and attempt.
fn graph_task_summary<'a>(data:&'a StudyDashboard,task:&StudyTask,project_id:&str,generation:u64)->Option<&'a str>{
    let summary=data.task_summaries.get(&task.id)?;
    let source=&summary.source;
    let run=data.timelines.get(&task.id)?.last_run.as_ref()?;
    if generation==0||source.project_id!=project_id||source.project_generation!=generation
        ||source.task_id!=task.id||source.task_revision!=task.revision
        ||source.source_revision<source.task_revision||source.source_revision>data.schedule.revision
        ||source.attempt_id.as_ref()!=Some(run)||summary.committed_at_ms==0
        ||!matches!(task.status,TaskStatus::Running|TaskStatus::Succeeded|TaskStatus::Failed)
        ||(task.status==TaskStatus::Running&&task.active_run.as_ref()!=Some(run))
        ||(task.status!=TaskStatus::Running&&task.active_run.is_some())
        ||summary.overview.trim().is_empty(){return None;}
    Some(&summary.overview)
}
fn graph_summary_text(text:&str)->Div{
    let width=CARD_W-2.*CARD_PAD-2.;
    // The actual compact card allocation is known; a percentage width in a
    // nested canvas may shape at min-content. Clip only the two-line preview,
    // while the existing card hover retains the complete escaped overview.
    div().w(px(width)).min_w(px(width)).max_w(px(width))
        .h(px(SUMMARY_H)).flex_shrink_0().overflow_hidden().text_xs()
        .line_height(px(SUMMARY_LINE_H)).whitespace_normal().text_color(rgb(ds::MUTED))
        .child(approval_visible(text))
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

/// Native board routes use the exact scheduler dependency edges, not task
/// titles, inferred roles, or runtime communication. Preserve existing card
/// coordinates/size in a simple graph. A skip-layer dependency gets its own
/// smooth exterior lane and distinct departure/arrival bands rather than
/// a blind cubic through another task. Dense cases are explicitly partial;
/// never paint indistinguishable overlaid ports or unbounded paths.
const MAX_DRAWN_DEPENDENCIES:usize=1024;
const PORT_PITCH:f32=8.;
const PORT_COUNT:usize=18;
const LANE_PITCH:f32=12.;
const TRACK_EDGE:f32=6.;
const TRACK_SEPARATION:f32=4.;
type GraphPoint=(f32,f32);
#[derive(Clone,Copy,Debug,PartialEq)]
struct GraphCurve{a:GraphPoint,b:GraphPoint,c:GraphPoint,d:GraphPoint}
fn mix(a:GraphPoint,b:GraphPoint,t:f32)->GraphPoint{(a.0+(b.0-a.0)*t,a.1+(b.1-a.1)*t)}
fn distance(a:GraphPoint,b:GraphPoint)->f32{(a.0-b.0).hypot(a.1-b.1)}
impl GraphCurve{
    fn line(a:GraphPoint,d:GraphPoint)->Self{Self{a,b:mix(a,d,1./3.),c:mix(a,d,2./3.),d}}
    fn at(self,t:f32)->GraphPoint{
        let ab=mix(self.a,self.b,t);let bc=mix(self.b,self.c,t);let cd=mix(self.c,self.d,t);
        mix(mix(ab,bc,t),mix(bc,cd,t),t)
    }
    fn length_hint(self)->f32{distance(self.a,self.b)+distance(self.b,self.c)+distance(self.c,self.d)}
}
#[derive(Debug,PartialEq)]
struct GraphRoute{from:String,to:String,curves:Vec<GraphCurve>,active:bool}
impl GraphRoute{
    fn dot(&self,t:f32)->GraphPoint{
        let mut distance=self.curves.iter().map(|c|c.length_hint()).sum::<f32>()*t.clamp(0.,1.);
        for curve in &self.curves{
            let length=curve.length_hint();
            if distance<=length&&length>0.{return curve.at(distance/length);}
            distance-=length;
        }
        self.curves.last().expect("nonempty route").d
    }
}
fn append_line(curves:&mut Vec<GraphCurve>,a:GraphPoint,b:GraphPoint){
    if a!=b{curves.push(GraphCurve::line(a,b));}
}
/// An exterior transition sweeps toward its lane (or back to the target)
/// with vertical tangents at both ends. There is no right-angle corner or
/// horizontal straight run. Even when its two interior controls reverse y
/// order, the symmetric 0.8 tangent factor has a positive y derivative:
/// the minimum is 1.5*span*(1-0.8). Its hull remains inside its own band.
fn vertical_transition(a:GraphPoint,d:GraphPoint)->GraphCurve{
    let tangent=(d.1-a.1)*0.8;
    GraphCurve{a,b:(a.0,a.1+tangent),c:(d.0,d.1-tangent),d}
}
#[derive(Clone,Copy)]
struct TransitionBand{offset:f32,height:f32}
fn reserve_transition(used:&mut f32,horizontal_span:f32)->TransitionBand{
    // Endpoint radius is approximately 0.96*height²/horizontal_span.
    // Give long transitions actual usable curvature, bounded in dense
    // graphs, instead of relabelling a sharp 6px corner as a smooth curve.
    let height=(horizontal_span*10.).sqrt().ceil().clamp(36.,128.);
    let band=TransitionBand{offset:TRACK_EDGE+*used,height};
    *used+=height+TRACK_SEPARATION;
    band
}
struct DependencyLayout{
    points:BTreeMap<String,GraphPoint>,routes:Vec<GraphRoute>,width:f32,height:f32,unshown:usize,
}
fn dependency_layout(tasks:&[StudyTask],heights:&BTreeMap<String,f32>)->DependencyLayout{
    let original=positions(tasks,heights);
    // All original y values are integral logical pixels, so each distinct
    // row can be indexed deterministically without comparing floats as keys.
    let mut rows=BTreeMap::<u32,f32>::new();
    for (id,&(_,y)) in &original{let h=rows.entry(y as u32).or_default();*h=h.max(heights[id]);}
    let ranks=rows.keys().enumerate().map(|(i,y)|(*y,i)).collect::<BTreeMap<_,_>>();
    let card_right=original.values().map(|p|p.0+CARD_W).fold(0.,f32::max);
    let mut tracks=vec![0f32;rows.len()];let mut lane_count=0usize;let mut outgoing=BTreeMap::<&str,usize>::new();let mut incoming=BTreeMap::<&str,usize>::new();
    let mut edges=Vec::new();let mut unshown=0;let mut seen=BTreeSet::new();
    for task in tasks{
        for dep in &task.dependencies{
            let (Some(a),Some(z))=(original.get(dep),original.get(&task.id))else{unshown+=1;continue;};
            if dep==&task.id||!seen.insert((dep.as_str(),task.id.as_str())){unshown+=1;continue;}
            let from=ranks[&(a.1 as u32)];let to=ranks[&(z.1 as u32)];
            let src=outgoing.entry(dep.as_str()).or_default();let dst=incoming.entry(task.id.as_str()).or_default();
            // Distinct ports also bound arrowheads and line separation. The
            // complete task history remains present when geometry is partial.
            if from>=to||edges.len()>=MAX_DRAWN_DEPENDENCIES||*src>=PORT_COUNT||*dst>=PORT_COUNT{unshown+=1;continue;}
            let exterior=if to>from+1{
                lane_count+=1;
                let lane=card_right+LANE_PITCH*lane_count as f32;
                // Port x stays inside its card; the left edge gives a
                // conservative actual horizontal-span bound for its band.
                let departure=reserve_transition(&mut tracks[from],lane-a.0);
                let arrival=reserve_transition(&mut tracks[to-1],lane-z.0);
                Some((lane,departure,arrival))
            }else{None};
            edges.push((dep.as_str(),task,from,to,*src,*dst,exterior));*src+=1;*dst+=1;
        }
    }
    let mut ys=Vec::with_capacity(rows.len());let mut bottoms=Vec::with_capacity(rows.len());let mut y=PAD;
    for (i,height) in rows.values().enumerate(){
        ys.push(y);bottoms.push(y+height);
        // Keep the confirmed 38px minimum for ordinary rows. Only actual
        // skip routes reserve additional, disjoint transition bands here.
        let gap=LAYER_GAP.max(2.*TRACK_EDGE+tracks[i]-TRACK_SEPARATION);
        y+=height+gap;
    }
    let points=original.into_iter().map(|(id,(x,y))|(id,(x,ys[ranks[&(y as u32)]]))).collect::<BTreeMap<_,_>>();
    let height=points.iter().map(|(id,p)|p.1+heights[id]+PAD).fold(100.,f32::max);
    let mut routes=Vec::with_capacity(edges.len());
    let port=|x:f32,index:usize,count:usize|x+CARD_W/2.+(index as f32-(count-1) as f32/2.)*PORT_PITCH;
    for (dep,task,from,to,src,dst,exterior) in edges{
        let a=points[dep];let z=points[&task.id];
        let start=(port(a.0,src,outgoing[dep]),a.1+heights[dep]);
        let end=(port(z.0,dst,incoming[task.id.as_str()]),z.1-3.);
        let curves=match exterior{
            Some((lane,departure,arrival))=>{
                let exit=bottoms[from]+departure.offset;
                let entry=bottoms[to-1]+arrival.offset;
                let outward=vertical_transition((start.0,exit),(lane,exit+departure.height));
                let inward=vertical_transition((lane,entry),(end.0,entry+arrival.height));
                let mut curves=Vec::with_capacity(5);
                append_line(&mut curves,start,outward.a);
                curves.push(outward);
                append_line(&mut curves,outward.d,inward.a);
                curves.push(inward);
                append_line(&mut curves,inward.d,end);
                curves
            }
            None=>{
                // A short source card first leaves its entire layer along
                // its own column. The S curve lies wholly between rows.
                let stub=(start.0,bottoms[from]);let mid=(stub.1+end.1)/2.;
                let mut curves=Vec::new();append_line(&mut curves,start,stub);
                curves.push(GraphCurve{a:stub,b:(stub.0,mid),c:(end.0,mid),d:end});
                curves
            }
        };
        routes.push(GraphRoute{from:dep.to_owned(),to:task.id.clone(),curves,
            active:task.status==TaskStatus::Running&&!task.blocked_by.iter().any(|id|id==dep)});
    }
    let width=(card_right+LANE_PITCH*lane_count as f32+PAD).max(BOARD_CANVAS_MIN_W);
    DependencyLayout{points,routes,width,height,unshown}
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
enum TodoHeaderSummary { Current(String), Complete }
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
struct TodoProgressTrigger{
    done:usize,total:usize,summary:Option<TodoHeaderSummary>,preview_width:f32,selected:bool,
}
impl gpui_component::Selectable for TodoProgressTrigger{
    fn selected(mut self,selected:bool)->Self{self.selected=selected;self}
    fn is_selected(&self)->bool{self.selected}
}
impl IntoElement for TodoProgressTrigger{
    type Element=Div;
    fn into_element(self)->Div{
        let Self{done,total,summary,preview_width,selected}=self;
        let button=gpui_component::Selectable::selected(Button::new("study-todo-collapse").ghost().small().h(px(30.)),selected)
            .child(div().flex().items_center().gap_2()
                .child(ds::icon("chevron-down",ds::MUTED,15.))
                .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(i18n::text("study.progress.table")))
                .child(todo_header_ring(done,total)).child(muted(format!("{done}/{total}"))));
        let preview=summary.filter(|_|preview_width>0.).map(|summary|{
            let mut cell=div().w(px(preview_width)).h(px(30.)).flex().items_center().min_w_0();
            if !selected{
                let (label,color)=match summary{
                    TodoHeaderSummary::Current(title)=>(approval_visible(&title),ds::MUTED),
                    TodoHeaderSummary::Complete=>(i18n::text("study.native.todos-complete").to_string(),0x278757),
                };
                cell=cell.child(div().w_full().min_w_0().text_sm().truncate().text_color(rgb(color)).child(label));
            }
            cell
        });
        div().flex().items_center().gap_1().h(px(30.)).child(button).children(preview)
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
    let trigger=TodoProgressTrigger{done,total,summary:todo_header_summary(data,task),
        preview_width:(measured.width()-250.-if editable&&task_id.is_some(){38.}else{0.}).clamp(0.,340.),selected:false};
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
fn metric_details(metric:&super::TaskRunStatistics)->String{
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
pub(super) fn render_graph_body(data:Option<&StudyDashboard>,statistics:&BTreeMap<String,super::TaskRunStatistics>,root:&std::path::Path,project_id:&str,project_generation:u64,bindings:&[litshop_research::study_project::StudyAgentBinding],work_cache:&WorkCache,work_owner:&WorkOwner,selected:Option<&str>,enabled:bool,publish:Option<crate::research_results_ui::PublicationTarget>,cx:&mut Context<AgentWindow>)->Div{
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
    let summaries=data.schedule.tasks.iter().filter_map(|task|graph_task_summary(data,task,project_id,project_generation).map(|summary|(task.id.as_str(),summary))).collect::<BTreeMap<_,_>>();
    let card_heights=data.schedule.tasks.iter().map(|task|{
        let has_todo=data.todos.iter().any(|item|item.task_id==task.id&&matches!(item.status,TodoStatus::Running|TodoStatus::Pending));
        let height=card_height(has_todo,statistics.contains_key(&task.id),summaries.contains_key(task.id.as_str()));
        (task.id.clone(),height)
    }).collect::<BTreeMap<_,_>>();
    let DependencyLayout{points,routes,width,height,unshown}=dependency_layout(&data.schedule.tasks,&card_heights);
    if unshown>0{
        shell=shell.child(div().flex_shrink_0().px_2().text_xs().text_color(rgb(ds::MUTED))
            .child(i18n::format_text("study.graph.unshown-dependencies",&[("n",unshown.to_string())])));
    }
    let arrows=gpui::canvas(|_,_,_|(),move|b,_,window,_|{
        if routes.iter().any(|route|route.active){window.request_animation_frame();}
        let ox=f32::from(b.origin.x);let oy=f32::from(b.origin.y);
        let p=|(x,y):GraphPoint|gpui::point(px(ox+x),px(oy+y));
        for route in &routes{
            let color=if route.active{
                let t=(now_ms()%1200) as f32/1200.;
                let green=(128.+45.*(t*std::f32::consts::TAU).sin()) as u32;
                0x4500DA|(green<<8)
            }else{0xB2B7C1};
            let mut path=gpui::PathBuilder::stroke(px(if route.active{2.2}else{1.25}));
            if let Some(first)=route.curves.first(){path.move_to(p(first.a));}
            for curve in &route.curves{path.cubic_bezier_to(p(curve.d),p(curve.b),p(curve.c));}
            let (x,y)=route.curves.last().expect("route").d;
            path.move_to(p((x-3.,y-6.)));path.line_to(p((x,y+1.)));path.line_to(p((x+3.,y-6.)));
            if let Ok(path)=path.build(){window.paint_path(path,rgb(color));}
            if route.active{
                let (x,y)=route.dot((now_ms()%1600) as f32/1600.);
                let mut dot=gpui::PathBuilder::stroke(px(4.));
                dot.move_to(p((x-0.5,y)));dot.line_to(p((x+0.5,y)));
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
                let summary=summaries.get(task.id.as_str()).copied();
                let summary_hover=summary.map(|text|format!("\n{}",approval_visible(text))).unwrap_or_default();
                let tip:SharedString=format!("{} · {} · {}{}\n{}\n{}\n{}\n{}",task.id,approval_visible(data.display_task_title(task)),i18n::compact(task_status_key(task)),summary_hover,approval_visible(&task.prompt),timeline(data,task,work),stats.map(metric_details).unwrap_or_else(||i18n::text("agent.live.unreported").to_owned()),todos).into();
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
                    .children(summary.map(graph_summary_text))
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
    fn curve_hull_clears_card(curve:GraphCurve,card:GraphPoint,height:f32)->bool{
        let points=[curve.a,curve.b,curve.c,curve.d];
        let min_x=points.iter().map(|p|p.0).fold(f32::INFINITY,f32::min);
        let max_x=points.iter().map(|p|p.0).fold(f32::NEG_INFINITY,f32::max);
        let min_y=points.iter().map(|p|p.1).fold(f32::INFINITY,f32::min);
        let max_y=points.iter().map(|p|p.1).fold(f32::NEG_INFINITY,f32::max);
        // Convex hull of a cubic lies inside these control bounds. Checking
        // every segment (not merely its sampled points) proves it cannot
        // penetrate a third card or leave through the wrong card side.
        max_x<=card.0||min_x>=card.0+CARD_W||max_y<=card.1||min_y>=card.1+height
    }
    fn assert_routes_clear(layout:&DependencyLayout,heights:&BTreeMap<String,f32>){
        for route in &layout.routes{
            let start=route.curves.first().unwrap().a;let end=route.curves.last().unwrap().d;
            let a=layout.points[&route.from];let z=layout.points[&route.to];
            assert_eq!(start.1,a.1+heights[&route.from]);assert_eq!(end.1,z.1-3.);
            assert!(start.0>a.0&&start.0<a.0+CARD_W&&end.0>z.0&&end.0<z.0+CARD_W);
            assert_eq!(route.dot(0.),start);assert!(distance(route.dot(1.),end)<0.001);
            for pair in route.curves.windows(2){
                assert_eq!(pair[0].d,pair[1].a);
                // Consecutive cubic tangents are collinear and point forward.
                let a=(pair[0].d.0-pair[0].c.0,pair[0].d.1-pair[0].c.1);
                let b=(pair[1].b.0-pair[1].a.0,pair[1].b.1-pair[1].a.1);
                assert!((a.0*b.1-a.1*b.0).abs()<0.02);
                assert!(a.0*b.0+a.1*b.1>0.);
            }
            for curve in &route.curves{
                for (id,&card) in &layout.points{assert!(curve_hull_clears_card(*curve,card,heights[id]),"route {} -> {} penetrates {id}",route.from,route.to);}
                for point in [curve.a,curve.b,curve.c,curve.d]{assert!(point.0>=0.&&point.1>=0.&&point.0<layout.width&&point.1<layout.height);}
            }
        }
        // Structural edges can cross in a non-planar graph, but accepted
        // routes must not share a positive-length straight horizontal or
        // vertical run. This catches common fan-in ports and exterior lanes.
        let straights=|route:&GraphRoute|route.curves.iter().filter_map(|c|{
            if c.a.0==c.b.0&&c.b.0==c.c.0&&c.c.0==c.d.0{Some((true,c.a.0,c.a.1.min(c.d.1),c.a.1.max(c.d.1)))}
            else if c.a.1==c.b.1&&c.b.1==c.c.1&&c.c.1==c.d.1{Some((false,c.a.1,c.a.0.min(c.d.0),c.a.0.max(c.d.0)))}
            else{None}
        }).collect::<Vec<_>>();
        for (i,route) in layout.routes.iter().enumerate(){for other in &layout.routes[..i]{
            for (axis,fixed,lo,hi) in straights(route){for (axis2,fixed2,lo2,hi2) in straights(other){
                assert!(axis!=axis2||fixed!=fixed2||hi.min(hi2)<=lo.max(lo2),"shared line");
            }}
        }}
    }
    #[test]
    fn dependency_routes_clear_intermediate_cards_and_distinguish_fan_ports(){
        let tasks=vec![task("a",&[]),task("b",&[]),task("c",&["a","b"]),task("d",&["a","b"]),
            task("e",&["c","a","b"]),task("f",&["d","a","b"]),task("g",&["e","f","a"])];
        let heights=tasks.iter().enumerate().map(|(i,t)|(t.id.clone(),card_height(i%2==0,i%3==0,false))).collect::<BTreeMap<_,_>>();
        let graph=dependency_layout(&tasks,&heights);
        assert_eq!(graph.unshown,0);assert_eq!(graph.routes.len(),tasks.iter().map(|t|t.dependencies.len()).sum::<usize>());
        assert_eq!(graph.routes,dependency_layout(&tasks,&heights).routes);
        let skipped=graph.routes.iter().find(|r|r.from=="a"&&r.to=="g").unwrap();
        assert!(skipped.curves.len()>2);
        let transitions=skipped.curves.iter().filter(|c|c.a.0!=c.d.0).collect::<Vec<_>>();
        assert_eq!(transitions.len(),2);
        for c in transitions{
            assert_eq!(c.a.0,c.b.0);assert_eq!(c.c.0,c.d.0);
            assert!(c.b.1>c.a.1&&c.d.1>c.c.1&&c.d.1-c.a.1>=36.);
            let mut old=c.a;
            for i in 1..=64{
                let current=c.at(i as f32/64.);
                assert!(current.1>old.1,"transition must advance vertically without reversal");
                old=current;
            }
        }
        assert!(skipped.curves.iter().all(|c|c.d.1>c.a.1),"no horizontal run or backwards path");
        assert_routes_clear(&graph,&heights);
    }
    #[test]
    fn simple_dependency_board_retains_cards_and_baseline_dense_board_is_explicitly_partial(){
        let tasks=vec![task("a",&[]),task("b",&["a"])];
        let heights=tasks.iter().map(|task|(task.id.clone(),card_height(false,false,false))).collect::<BTreeMap<_,_>>();
        let graph=dependency_layout(&tasks,&heights);
        assert_eq!(graph.points,positions(&tasks,&heights));assert_eq!(graph.width,BOARD_CANVAS_MIN_W);
        assert_eq!(graph.routes.len(),1);assert_eq!(graph.unshown,0);assert_routes_clear(&graph,&heights);
        let mut busy=vec![task("root",&[])];
        for i in 0..PORT_COUNT+3{busy.push(task(&format!("child-{i}"),&["root"]));}
        let heights=busy.iter().map(|t|(t.id.clone(),card_height(false,false,false))).collect::<BTreeMap<_,_>>();
        let graph=dependency_layout(&busy,&heights);
        assert_eq!(graph.points.len(),busy.len());assert_eq!(graph.routes.len(),PORT_COUNT);assert_eq!(graph.unshown,3);
        assert_routes_clear(&graph,&heights);
    }
    /// Test-only real writer fixture, shared by automatic regression and
    /// the explicitly requested isolated native visual seeder.
    fn seed_graph_summary_fixture(root:&std::path::Path,base:&std::path::Path)->Result<(litshop_research::study_project::StudyProject,String)>{
        use litshop_plugins::agent_profiles::{AgentProfile,AgentRegistry};
        use litshop_research::study_project::StudyProject;
        use litshop_research::study_scheduler::{StudyStore,TaskSpec};
        use litshop_research::task_summary::{SummaryScheduler,TaskSummaryProfile};
        use std::time::{Duration,Instant};
        let library=litshop_core::Library::open(root.join("library"))?;
        let project=StudyProject::create(base,library.root(),"Summary fixture","Evidence")?;
        let snapshot=project.snapshot()?;
        let control=project.root().join("schedule");std::fs::create_dir(&control)?;
        let mut store=StudyStore::create(&control,"Summary fixture","Evidence")?;
        let id=store.add_task(TaskSpec{prompt_config:None,title:"Authored task".into(),prompt:"Unrelated prompt is not overview".into(),dependencies:vec![],parent_id:None})?;
        let revision=store.snapshot()?.tasks[0].revision;
        let claim=store.claim_ready(1,&BTreeMap::from([(id.clone(),revision)]))?.remove(0);
        store.mark_running(&id,&claim.run_id)?;
        store.finish(&id,&claim.run_id,TaskStatus::Failed,"Persisted attempt report")?;
        let input=store.summary_input(&project,&snapshot,&id)?.unwrap();
        let before=store.dashboard()?;
        assert_eq!(graph_task_summary(&before,&before.schedule.tasks[0],&snapshot.id,snapshot.generation),None);
        // Genuine reviewed summary scheduler candidate and SQLite commit.
        // A controlled response is supplied directly; no process, provider
        // credentials, production settings, or model call is used.
        let profile=AgentProfile::new("Fixture summary".into(),std::env::current_exe()?)?;
        let chosen=TaskSummaryProfile{profile_id:profile.id.clone(),profile_revision:profile.revision};
        let mut registry=AgentRegistry::default();registry.profiles.push(profile);
        let mut scheduler=SummaryScheduler::default();
        scheduler.configure(Duration::from_secs(180),Some(chosen))?;
        let now=Instant::now();
        let work=scheduler.prepare(input.clone(),None,&registry,now,Duration::from_secs(20),|_,_|true)?.unwrap();
        let overview=GRAPH_SUMMARY_FIXTURE_TEXT;
        let response=serde_json::to_vec(&serde_json::json!({"title":"Fixture result","overview":overview,"sourceRevision":input.source.source_revision}))?;
        let candidate=scheduler.finish(work,Ok(response),&input.source,&registry,now,|_,_|true)?.unwrap();
        store.commit_task_summary(&project,&snapshot,candidate,&||true)?;
        drop(store);
        Ok((project,id))
    }
    const GRAPH_SUMMARY_FIXTURE_TEXT:&str="真实进展：已检查第一次实验，下一步确认边界条件。";
    #[cfg(not(windows))]
    #[test]
    #[ignore="explicit isolated, empty owner-selected path only; native visual fixture"]
    fn seed_native_board_summary_visual_fixture()->Result<()>{
        let root=std::path::PathBuf::from(std::env::var_os("LITSHOP_TEST_BOARD_SUMMARY_FIXTURE_ROOT").context("Explicit fresh fixture path required")?);
        let meta=std::fs::symlink_metadata(&root)?;
        anyhow::ensure!(root.is_absolute()&&root.canonicalize()?==root&&meta.is_dir()&&!meta.file_type().is_symlink(),
            "Fixture root must be an exact absolute real directory");
        anyhow::ensure!(std::fs::read_dir(&root)?.next().is_none(),"Fixture root must be empty; will never overwrite data");
        let home=root.join("home");
        let base=home.join("Documents").join("litshop-studies");
        std::fs::create_dir_all(&base)?;
        let (project,id)=seed_graph_summary_fixture(&root,&base)?;
        let snapshot=project.snapshot()?;
        let dashboard=litshop_research::study_scheduler::read_study_dashboard(&project.root().join("schedule"))?;
        let task=dashboard.schedule.tasks.iter().find(|t|t.id==id).context("Missing fixture task")?;
        assert_eq!(graph_task_summary(&dashboard,task,&snapshot.id,snapshot.generation),Some(GRAPH_SUMMARY_FIXTURE_TEXT));
        println!("Native visual fixture ready: HOME={} LIT_LIBRARY={}",home.display(),root.join("library").display());
        Ok(())
    }
    #[test]
    fn actual_graph_summary_uses_saved_receipt_and_hides_retry()->Result<()>{
        use litshop_research::study_scheduler::{read_study_dashboard,StudyStore};
        let temp=tempfile::tempdir()?;
        let (project,id)=seed_graph_summary_fixture(temp.path(),&temp.path().join("studies"))?;
        let snapshot=project.snapshot()?;let control=project.root().join("schedule");
        let overview=GRAPH_SUMMARY_FIXTURE_TEXT;
        let data=read_study_dashboard(&control)?;
        let task=&data.schedule.tasks[0];
        assert_eq!(graph_task_summary(&data,task,&snapshot.id,snapshot.generation),Some(overview));
        assert_eq!(data.display_task_title(task),"Fixture result");
        assert_eq!(task.title,"Authored task");
        assert_eq!(graph_task_summary(&data,task,"foreign-project",snapshot.generation),None);
        assert_eq!(graph_task_summary(&data,task,&snapshot.id,snapshot.generation+1),None);
        // Adversarial cached projection checks at the board boundary; these
        // are private in-memory copies, not mutated durable event records.
        for case in 0..8{
            let mut stale=data.clone();
            let summary=stale.task_summaries.get_mut(&id).unwrap();
            match case{
                0=>summary.source.task_id="different-task".into(),
                1=>summary.source.task_revision+=1,
                2=>summary.source.attempt_id=Some("different-attempt".into()),
                3=>summary.source.source_revision=stale.schedule.revision+1,
                4=>summary.committed_at_ms=0,
                5=>summary.overview=" ".into(),
                6=>stale.timelines.get_mut(&id).unwrap().last_run=None,
                _=>stale.schedule.tasks[0].status=TaskStatus::Pending,
            }
            assert_eq!(graph_task_summary(&stale,&stale.schedule.tasks[0],&snapshot.id,snapshot.generation),None);
        }
        assert_eq!(card_height(false,false,true)-card_height(false,false,false),SUMMARY_H+CARD_GAP);
        assert_eq!(card_height(true,true,true)-card_height(true,true,false),SUMMARY_H+CARD_GAP);
        let mut preview=graph_summary_text(overview);
        assert_eq!(preview.style().size.height,Some(px(SUMMARY_H).into()));
        assert_eq!(preview.style().size.width,Some(px(CARD_W-2.*CARD_PAD-2.).into()));
        let mut store=StudyStore::open(&control)?;
        store.retry(&id,task.revision,"Explicit reviewed retry")?;
        drop(store);
        let current=read_study_dashboard(&control)?;
        assert_eq!(current.schedule.tasks[0].status,TaskStatus::Pending);
        assert_eq!(current.display_task_title(&current.schedule.tasks[0]),"Fixture result");
        assert_eq!(graph_task_summary(&current,&current.schedule.tasks[0],&snapshot.id,snapshot.generation),None);
        Ok(())
    }
    #[test]
    fn layered_graph_geometry_reserves_metrics_and_current_todo_without_overlap(){
        let tasks=vec![task("a",&[]),task("b",&[]),task("c",&["a","b"]),task("d",&["c"])];
        let heights=BTreeMap::from([("a".into(),card_height(true,true,false)),("b".into(),card_height(false,false,false)),("c".into(),card_height(false,true,false)),("d".into(),card_height(true,false,false))]);
        assert_eq!(card_height(false,true,false)-card_height(false,false,false),METRIC_GRID_H+CARD_GAP);
        assert_eq!(card_height(true,true,false)-card_height(false,true,false),TODO_H+CARD_GAP);
        assert_eq!(METRIC_GRID_H,4.*2.*METRIC_LINE_H+3.*METRIC_ROW_GAP);
        let p=positions(&tasks,&heights);
        assert_eq!(p["a"].1,p["b"].1);assert!(p["b"].0>=p["a"].0+CARD_W);
        assert_eq!(p["c"].1,p["a"].1+heights["a"]+LAYER_GAP);
        assert_eq!(p["d"].1,p["c"].1+heights["c"]+LAYER_GAP);
    }
}
